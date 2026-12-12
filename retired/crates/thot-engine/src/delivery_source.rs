//! Adapts delivery agents to the legacy OVA inventory and execution contract.
use crate::vm_activity::DeliveryInput;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use thot_core::{
    VMActivityProject,
    sandbox_project::{DeliveryAgentConfig, DeliveryLimits},
};
use thot_delivery::{DeliveryAgent, DeliveryInfo, RetrievedDelivery, build_agent_with_interaction};

pub(crate) fn local_path(config: &VMActivityProject) -> Option<&str> {
    match &config.delivery_agent {
        Some(DeliveryAgentConfig::Local { path }) => {
            Some(path.as_deref().unwrap_or(&config.delivery_folder))
        }
        None => Some(&config.delivery_folder),
        _ => None,
    }
}

#[derive(Clone)]
pub struct DeliverySource {
    root: PathBuf,
    config: Option<DeliveryAgentConfig>,
    label: String,
    limits: DeliveryLimits,
}

#[derive(Clone)]
pub(crate) struct Candidate {
    pub input: DeliveryInput,
    pub info: DeliveryInfo,
}

impl DeliverySource {
    pub fn new(
        config: &VMActivityProject,
        root: &Path,
        override_path: Option<&Path>,
        max_bytes: u64,
    ) -> Result<Self, String> {
        let (root, config, label) =
            if let Some(path) = override_path.or_else(|| local_path(config).map(Path::new)) {
                let path = crate::delivery_run_service::resolve_directory(
                    path,
                    if override_path.is_some() {
                        None
                    } else {
                        Some(root)
                    },
                )?;
                let label = path.display().to_string();
                (path, None, label)
            } else {
                let config = config.delivery_agent.clone();
                let label = serde_json::to_string(&config).map_err(|error| error.to_string())?;
                (root.to_path_buf(), config, label)
            };
        let limits = DeliveryLimits {
            max_bytes: max_bytes.min(64 * 1024 * 1024 * 1024),
            ..DeliveryLimits::default()
        };
        Ok(Self {
            root,
            config,
            label,
            limits,
        })
    }

    pub fn agent(
        &self,
        interactive: bool,
    ) -> Result<Box<dyn DeliveryAgent>, thot_delivery::DeliveryError> {
        build_agent_with_interaction(
            self.config.as_ref(),
            &self.root,
            Some("."),
            None,
            &self.limits,
            interactive,
        )
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) async fn inventory(&self) -> Result<Vec<Candidate>, String> {
        self.inventory_filtered(true).await
    }

    /// Inventory every provider item for assignment review, including non-OVA
    /// resources. Run creation continues to use the OVA-only inventory above.
    pub(crate) async fn inventory_all(&self) -> Result<Vec<Candidate>, String> {
        self.inventory_filtered(false).await
    }

    async fn inventory_filtered(&self, ova_only: bool) -> Result<Vec<Candidate>, String> {
        let source = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut agent = source.agent(false).map_err(|error| error.to_string())?;
            let deliveries = agent.list().map_err(|error| error.to_string())?;
            deliveries
                .into_iter()
                .filter(|info| {
                    !ova_only
                        || Path::new(&info.name)
                            .extension()
                            .is_some_and(|extension| extension == "ova")
                })
                .map(|info| {
                    let identity = serde_json::to_vec(&(
                        &source.label,
                        info.provider_id.as_deref().unwrap_or(&info.name),
                    ))
                    .map_err(|error| error.to_string())?;
                    let digest = format!("{:x}", Sha256::digest(identity));
                    let delivery_id = format!("delivery-{}", &digest[..32]);
                    let original_source = if source.config.is_none() {
                        source.root.join(&info.name)
                    } else {
                        PathBuf::from("agent").join(&delivery_id)
                    };
                    Ok(Candidate {
                        input: DeliveryInput {
                            delivery_id,
                            source: original_source.clone(),
                            original_source,
                            filename: info.name.clone(),
                            size: info.size_bytes,
                            estimated_import_bytes: 0,
                            sha256: None,
                            validation_error: None,
                        },
                        info,
                    })
                })
                .collect()
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub(crate) async fn acquire(
        &self,
        info: DeliveryInfo,
        run_root: &Path,
    ) -> Result<Acquired, String> {
        let source = self.clone();
        let directory = run_root.join(format!(".delivery-{}", uuid::Uuid::new_v4()));
        tokio::task::spawn_blocking(move || {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&directory)
                .map_err(|error| error.to_string())?;
            let staging = Staging(directory);
            let mut agent = source.agent(false).map_err(|error| error.to_string())?;
            let destination = staging.0.join("submission");
            let delivery = match &info.provider_id {
                Some(id) => agent.get_by_id_for_execution(id, &destination),
                None => agent.get_for_execution(&info.name, &destination),
            }
            .map_err(|error| error.to_string())?;
            let acquired = Acquired {
                agent,
                delivery,
                _staging: staging,
            };
            if acquired.delivery.info != info {
                return Err(
                    "delivery metadata changed after the run inventory was selected".into(),
                );
            }
            let size = fs::metadata(&acquired.delivery.path)
                .map_err(|error| error.to_string())?
                .len();
            if size != info.size_bytes {
                return Err("acquired delivery size differs from the inventory".into());
            }
            Ok(acquired)
        })
        .await
        .map_err(|error| error.to_string())?
    }
}

struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) struct Acquired {
    agent: Box<dyn DeliveryAgent>,
    pub delivery: RetrievedDelivery,
    _staging: Staging,
}

impl Drop for Acquired {
    fn drop(&mut self) {
        if let Err(error) = self.agent.release(&self.delivery) {
            tracing::warn!(%error, "could not release acquired delivery");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn daemon_inventory_uses_configured_agent_and_rejects_changed_delivery() {
        let staging =
            Staging(std::env::temp_dir().join(format!("thot-source-{}", uuid::Uuid::new_v4())));
        let submissions = staging.0.join("submissions");
        fs::create_dir_all(&submissions).unwrap();
        let file = submissions.join("student.ova");
        fs::write(&file, b"original").unwrap();
        fs::write(submissions.join("notes.pdf"), b"not an OVA").unwrap();
        let config: VMActivityProject = serde_yaml::from_str(
            "activity_name: test\ndelivery_folder: missing\ndelivery_agent: {kind: local, path: submissions}\nconcurrency: 1\ntimeout: 1\ntests: []\n",
        ).unwrap();
        let source = DeliverySource::new(&config, &staging.0, None, 1024).unwrap();
        let [candidate]: [Candidate; 1] =
            source.inventory().await.unwrap().try_into().ok().unwrap();
        assert_eq!(candidate.input.filename, "student.ova");
        assert!(candidate.input.sha256.is_none());
        {
            let retrieved = source
                .acquire(candidate.info.clone(), &staging.0)
                .await
                .unwrap();
            assert_ne!(retrieved.delivery.path, file);
            assert_eq!(fs::read(&retrieved.delivery.path).unwrap(), b"original");
        }
        assert!(file.exists());
        fs::write(&file, b"changed size").unwrap();
        let error = source
            .acquire(candidate.info, &staging.0)
            .await
            .err()
            .unwrap();
        assert!(error.contains("metadata changed"));
    }
}
