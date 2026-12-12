//! Verified module negotiation and digest-checked streaming reused by delivery transfer.
use crate::sandbox_protocol::*;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    time::Instant,
};

pub fn negotiate_modules(
    stream: &mut File,
    offer: ModuleOffer,
    blobs: &BTreeMap<String, Vec<u8>>,
    deadline: Instant,
) -> Result<(), String> {
    if Instant::now() >= deadline {
        return Err("module negotiation deadline exceeded".into());
    }
    socket_deadline(
        stream,
        deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .div_ceil(1000)
            .max(1)
            .min(u128::from(u32::MAX)) as u32,
    )?;
    for operation in &offer.operations {
        crate::sandbox_contracts::validate_sha256(&operation.executable_sha256)
            .map_err(|error| error.to_string())?;
        let bytes = blobs
            .get(&operation.executable_sha256)
            .ok_or("module blob missing")?;
        if bytes.len() as u64 != operation.length
            || format!("{:x}", Sha256::digest(bytes)) != operation.executable_sha256
        {
            return Err("native module length or SHA-256 mismatch".into());
        }
    }
    let digest = offer.digest().map_err(|error| error.to_string())?;
    write_frame(stream, &AgentRequest::OfferModules(offer.clone()))
        .map_err(|error| error.to_string())?;
    let missing = match read_frame(stream).map_err(|error| error.to_string())? {
        AgentResponse::ModuleNeed {
            plan_sha256,
            missing,
        } if plan_sha256 == digest => missing,
        _ => return Err("guest rejected the native module offer".into()),
    };
    let mut seen = BTreeSet::new();
    for requested in missing {
        let operation = offer
            .operations
            .iter()
            .find(|operation| operation.executable_sha256 == requested)
            .filter(|_| seen.insert(requested.clone()))
            .ok_or("guest requested an unoffered or duplicate native module")?;
        let bytes = blobs.get(&requested).ok_or("native module blob missing")?;
        stage_stream(
            stream,
            bytes.as_slice(),
            operation
                .guest_path()
                .to_str()
                .ok_or("invalid module path")?,
            operation.length,
            &requested,
            deadline,
        )?;
    }
    write_frame(
        stream,
        &AgentRequest::SealModules {
            plan_sha256: digest.clone(),
        },
    )
    .map_err(|error| error.to_string())?;
    match read_frame::<_, AgentResponse>(stream).map_err(|error| error.to_string())? {
        AgentResponse::ModulesReady { plan_sha256 } if plan_sha256 == digest => Ok(()),
        _ => Err("guest did not seal the native module plan".into()),
    }
}
pub fn stage_stream(
    stream: &mut std::fs::File,
    mut input: impl Read,
    destination: &str,
    file_size: u64,
    digest: &str,
    deadline: Instant,
) -> Result<(), String> {
    let mut buffer = vec![0u8; 64 * 1024];
    let transfer_id = uuid::Uuid::new_v4().to_string();
    let mut chunk_index = 0u64;
    let mut sent = 0u64;
    loop {
        if Instant::now() >= deadline {
            return Err(format!(
                "input transfer deadline exceeded while staging {destination}"
            ));
        }
        socket_deadline(
            stream,
            deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .div_ceil(1000)
                .max(1)
                .min(u128::from(u32::MAX)) as u32,
        )?;
        let count = input.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 && (file_size != 0 || chunk_index > 0) {
            break;
        }
        sent = sent.saturating_add(count as u64);
        let final_chunk = sent == file_size;
        let request = StageFileChunkRequest {
            task_id: transfer_id.clone(),
            file_path: destination.to_string(),
            total_size: file_size,
            expected_sha256: digest.to_owned(),
            chunk_index,
            final_chunk,
            bytes: buffer[..count].to_vec(),
        };
        let task_id = request.task_id.clone();
        write_frame(stream, &AgentRequest::StageFileChunk(request)).map_err(|e| e.to_string())?;
        let response: AgentResponse = read_frame(stream).map_err(|e| e.to_string())?;
        match response {
            AgentResponse::StageFileChunkResult(r)
                if r.task_id == task_id
                    && r.complete == final_chunk
                    && (!final_chunk || r.sha256.as_deref() == Some(digest)) => {}
            _ => return Err("unexpected staging response".into()),
        }
        chunk_index += 1;
        if final_chunk {
            break;
        }
    }
    if sent != file_size {
        return Err(format!(
            "staged input `{destination}` changed size during transfer"
        ));
    }
    Ok(())
}

fn socket_deadline(file: &File, seconds: u32) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let timeout = libc::timeval {
        tv_sec: seconds.into(),
        tv_usec: 0,
    };
    for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
        if unsafe {
            libc::setsockopt(
                file.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                (&timeout as *const libc::timeval).cast(),
                std::mem::size_of_val(&timeout) as _,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}
