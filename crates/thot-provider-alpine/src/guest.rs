use super::*;
use std::os::{fd::AsRawFd, unix::fs::PermissionsExt};
use std::path::PathBuf;
use thot_core::{sandbox_contracts::PlatformCapability, sandbox_protocol::*};

struct Environment {
    config: AlpineConfiguration,
    resource: OwnedResource,
    stream: Option<File>,
    capabilities: Vec<PlatformCapability>,
    _lease: File,
    lease_record: PathBuf,
    closed: bool,
}
impl Environment {
    fn verify_domain(&self) -> Result<bool, String> {
        let uuids = run(
            &self.config,
            "virsh",
            &["-c", "qemu:///session", "list", "--all", "--uuid"],
        )?;
        if !uuids.lines().any(|id| id.trim() == self.resource.uuid) {
            return Ok(false);
        }
        let xml = run(
            &self.config,
            "virsh",
            &["-c", "qemu:///session", "dumpxml", &self.resource.uuid],
        )?;
        let document = roxmltree::Document::parse(&xml).map_err(|error| error.to_string())?;
        let named = document
            .descendants()
            .find(|node| node.has_tag_name("name"))
            .and_then(|node| node.text())
            == Some(&self.resource.domain);
        let disk = document.descendants().any(|node| {
            node.has_tag_name("source") && node.attribute("file") == self.resource.overlay.to_str()
        });
        if !named || !disk {
            return Err("owned guest identity or overlay changed; resources preserved".into());
        }
        Ok(true)
    }
}
impl Guest for Environment {
    fn channel(&mut self) -> &mut File {
        self.stream.as_mut().expect("authenticated guest")
    }
    fn capabilities(&self) -> &[PlatformCapability] {
        &self.capabilities
    }
    fn negotiate_modules(
        &mut self,
        offer: ModuleOffer,
        blobs: &std::collections::BTreeMap<String, Vec<u8>>,
        deadline: std::time::Instant,
    ) -> Result<(), String> {
        if offer.run_id != self.resource.run_id || offer.unit_id != self.resource.student_id {
            return Err("module offer is outside the authenticated student session".into());
        }
        for operation in &offer.operations {
            for required in &operation.capabilities {
                if !self.capabilities.contains(required) {
                    return Err(format!(
                        "guest lacks module capability {}@{}",
                        required.id, required.version
                    ));
                }
            }
        }
        crate::transfer::negotiate_modules(self.channel(), offer, blobs, deadline)
    }
    fn close(&mut self, ownership: &mut dyn Ownership) -> Result<(), String> {
        if self.closed {
            return Ok(());
        }
        if self.resource.state != "removed" {
            self.resource.state = "destroying".into();
            ownership.commit(&self.resource)?;
            if self.verify_domain()? {
                run(
                    &self.config,
                    "virsh",
                    &["-c", "qemu:///session", "destroy", &self.resource.uuid],
                )?;
            }
            if self.verify_domain()? {
                return Err("owned domain remains after destruction".into());
            }
            let uuids = run(
                &self.config,
                "virsh",
                &["-c", "qemu:///session", "list", "--all", "--uuid"],
            )?;
            for uuid in uuids.lines().filter(|line| !line.trim().is_empty()) {
                let xml = run(
                    &self.config,
                    "virsh",
                    &["-c", "qemu:///session", "dumpxml", uuid.trim()],
                )?;
                let document =
                    roxmltree::Document::parse(&xml).map_err(|error| error.to_string())?;
                if document
                    .descendants()
                    .any(|node| node.attribute("file") == self.resource.overlay.to_str())
                {
                    return Err("overlay is referenced by another guest; files preserved".into());
                }
            }
            self.stream.take();
            let directory = self
                .resource
                .overlay
                .parent()
                .ok_or("missing owned directory")?;
            if directory.file_name().and_then(|name| name.to_str()) != Some(&self.resource.uuid) {
                return Err("invalid owned guest directory".into());
            }
            match fs::remove_dir_all(directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
            }
            sync(directory.parent().unwrap())?;
            self.resource.state = "removed".into();
        }
        ownership.commit(&self.resource)?;
        match fs::remove_file(&self.lease_record) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        sync(self.lease_record.parent().unwrap())?;
        self.closed = true;
        Ok(())
    }
}
impl Drop for Environment {
    fn drop(&mut self) {
        if !self.closed && self.verify_domain().unwrap_or(false) {
            let _ = run(
                &self.config,
                "virsh",
                &["-c", "qemu:///session", "destroy", &self.resource.uuid],
            );
        }
        // Uncommitted cleanup is reconciled from the engine's ownership record.
    }
}

pub(super) fn create(
    config: &AlpineConfiguration,
    baseline: &Baseline,
    request: &StudentEnvironment,
    ownership: &mut dyn Ownership,
) -> Result<Box<dyn Guest>, String> {
    config.validate()?;
    if config.student_network {
        return Err("Alpine provider currently supports student network denial only".into());
    }
    verify_agent(config)?;
    cache::verify(
        baseline.disk.parent().ok_or("invalid baseline path")?,
        &baseline.key,
    )?;
    let runtime = request
        .runtime
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if runtime.file_name().and_then(|name| name.to_str()) != Some("runtime")
        || runtime
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())
            != Some(&request.run_id)
    {
        return Err("guest runtime does not belong to this run".into());
    }
    check_space(&runtime, u64::from(config.disk_gib) * 1024 * 1024 * 1024)?;
    let uuid = uuid::Uuid::new_v4().to_string();
    let directory = runtime.join("overlays").join(&uuid);
    let domain = format!("thot-{}", uuid);
    let leases = baseline
        .disk
        .parent()
        .and_then(Path::parent)
        .ok_or("invalid baseline cache path")?
        .join("leases")
        .join(&baseline.key);
    fs::create_dir_all(&leases).map_err(|error| error.to_string())?;
    sync(
        leases
            .parent()
            .and_then(Path::parent)
            .ok_or("invalid cache lease root")?,
    )?;
    sync(leases.parent().unwrap())?;
    let lease_record = leases.join(format!("{uuid}.json"));
    let resource = OwnedResource {
        run_id: request.run_id.clone(),
        student_id: request.student_id.clone(),
        domain: domain.clone(),
        uuid: uuid.clone(),
        overlay: directory.join("disk.qcow2"),
        baseline: baseline.disk.clone(),
        cache_key: baseline.key.clone(),
        cache_lease: lease_record.clone(),
        seed: directory.join("seed.iso"),
        state: "intent".into(),
    };
    ownership.commit(&resource)?;
    write(
        &lease_record,
        &serde_json::to_vec(&resource).map_err(|error| error.to_string())?,
    )?;
    let mut guest = Environment {
        config: config.clone(),
        resource,
        stream: None,
        capabilities: vec![],
        _lease: baseline
            .lease
            .try_clone()
            .map_err(|error| error.to_string())?,
        lease_record,
        closed: false,
    };
    let result = (|| {
        fs::create_dir_all(runtime.join("overlays")).map_err(|error| error.to_string())?;
        sync(&runtime)?;
        fs::create_dir(&directory).map_err(|error| error.to_string())?;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .map_err(|error| error.to_string())?;
        sync(directory.parent().unwrap())?;
        run(
            config,
            "qemu-img",
            &[
                "create",
                "-f",
                "qcow2",
                "-F",
                "qcow2",
                "-b",
                text(&baseline.disk)?,
                text(&guest.resource.overlay)?,
            ],
        )?;
        let listener = vsock::vsock_listener(0)?;
        let mut address: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
        let mut length = std::mem::size_of_val(&address) as libc::socklen_t;
        if unsafe {
            libc::getsockname(
                listener.as_raw_fd(),
                (&mut address as *mut libc::sockaddr_vm).cast(),
                &mut length,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let mut random = [0u8; 32];
        File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut random))
            .map_err(|error| error.to_string())?;
        let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        use base64::Engine;
        let agent = fs::read(&config.agent).map_err(|error| error.to_string())?;
        if format!("{:x}", Sha256::digest(&agent)) != config.agent_sha256 {
            return Err("guest agent changed before injection".into());
        }
        let user = serde_json::json!({
            "users":[{"name":"thot-student","uid":1001,"primary_group":"thot-student","shell":"/bin/bash","lock_passwd":true,"sudo":[]}],
            "write_files":[
                {"path":"/usr/local/bin/thot-alpine-agent","permissions":"0755","encoding":"b64","content":base64::engine::general_purpose::STANDARD.encode(agent)},
                {"path":"/etc/thot-agent-token","permissions":"0400","content":token}
            ],
            "runcmd":[["mkdir","-p","/work/student"],["chown","1001:1001","/work/student"],["chmod","0700","/work/student"],
                ["/usr/local/bin/thot-alpine-agent","2",&address.svm_port.to_string(),"/etc/thot-agent-token",&request.run_id,&request.student_id]]
        });
        let user_path = directory.join("user-data");
        let meta_path = directory.join("meta-data");
        write(
            &user_path,
            format!(
                "#cloud-config\n{}",
                serde_json::to_string(&user).map_err(|error| error.to_string())?
            )
            .as_bytes(),
        )?;
        write(
            &meta_path,
            serde_json::json!({"instance-id":uuid,"local-hostname":domain})
                .to_string()
                .as_bytes(),
        )?;
        run(
            config,
            "cloud-localds",
            &[
                text(&guest.resource.seed)?,
                text(&user_path)?,
                text(&meta_path)?,
            ],
        )?;
        fs::set_permissions(&guest.resource.seed, fs::Permissions::from_mode(0o600))
            .map_err(|error| error.to_string())?;
        fs::remove_file(user_path)
            .and_then(|_| fs::remove_file(meta_path))
            .map_err(|error| error.to_string())?;
        sync(&directory)?;
        let disk = format!("{},format=qcow2", guest.resource.overlay.display());
        let seed = format!("{},device=cdrom", guest.resource.seed.display());
        run(
            config,
            "virt-install",
            &[
                "--connect",
                "qemu:///session",
                "--name",
                &domain,
                "--uuid",
                &uuid,
                "--import",
                "--osinfo",
                "generic",
                "--memory",
                &config.memory_mib.to_string(),
                "--vcpus",
                &config.cpus.to_string(),
                "--cpu",
                "host-passthrough",
                "--disk",
                &disk,
                "--disk",
                &seed,
                "--network",
                "none",
                "--vsock",
                "cid.auto=yes",
                "--graphics",
                "none",
                "--noautoconsole",
                "--transient",
                "--wait=0",
            ],
        )?;
        if !guest.verify_domain()? {
            return Err("guest domain did not appear".into());
        }
        guest.resource.state = "active".into();
        ownership.commit(&guest.resource)?;
        let xml = run(
            config,
            "virsh",
            &["-c", "qemu:///session", "dumpxml", &uuid],
        )?;
        let document = roxmltree::Document::parse(&xml).map_err(|error| error.to_string())?;
        if document
            .descendants()
            .any(|node| node.has_tag_name("interface"))
        {
            return Err("student guest unexpectedly has a NIC".into());
        }
        let cid = document
            .descendants()
            .find(|node| node.has_tag_name("cid"))
            .and_then(|node| node.attribute("address"))
            .and_then(|cid| cid.parse::<u32>().ok())
            .ok_or("guest has no assigned VSOCK CID")?;
        let (mut stream, peer) = vsock::accept_vsock(
            &listener,
            config.guest_boot_timeout_seconds,
            &request.cancel,
        )?;
        if peer != cid {
            return Err("guest VSOCK peer does not match the owned domain".into());
        }
        vsock::socket_deadline(&stream, config.guest_boot_timeout_seconds)?;
        let nonce = uuid::Uuid::new_v4().to_string();
        write_frame(
            &mut stream,
            &AgentRequest::Handshake(HandshakeRequest {
                protocol_version: ALPINE_PROTOCOL_VERSION,
                run_id: request.run_id.clone(),
                student_unit_id: request.student_id.clone(),
                expected_peer_cid: "2".into(),
                nonce: nonce.clone(),
                secret: token,
            }),
        )
        .map_err(|error| error.to_string())?;
        match read_frame::<_, AgentResponse>(&mut stream).map_err(|error| error.to_string())? {
            AgentResponse::Handshake(response)
                if response.protocol_version == ALPINE_PROTOCOL_VERSION
                    && response.nonce == nonce
                    && response
                        .supported_versions
                        .contains(&ALPINE_PROTOCOL_VERSION)
                    && response.native_target.as_deref() == Some(ALPINE_NATIVE_TARGET) =>
            {
                for required in [
                    "observation.raw-files",
                    "delivery.request",
                    "task.progress",
                    "files.stage",
                    "files.sha256",
                    "module.native-args-context",
                    "module.linux-x86_64-elf",
                ] {
                    if !response
                        .capabilities
                        .iter()
                        .any(|capability| capability.id == required && capability.version == 1)
                    {
                        return Err(format!("guest lacks required capability {required}@1"));
                    }
                }
                guest.capabilities = response.capabilities;
            }
            _ => return Err("guest authentication or ABI negotiation failed".into()),
        }
        guest.stream = Some(stream);
        guest.resource.state = "authenticated".into();
        ownership.commit(&guest.resource)?;
        Ok(())
    })();
    match result {
        Ok(()) => Ok(Box::new(guest)),
        Err(error) => {
            if let Err(cleanup) = guest.close(ownership) {
                return Err(format!(
                    "{error}; cleanup requires reconciliation: {cleanup}"
                ));
            }
            Err(error)
        }
    }
}
