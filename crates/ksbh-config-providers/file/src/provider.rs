use ::std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::Arc,
};

use tokio::time::{Duration, Instant};

use ksbh_core::{
    certs::{CertificateDefinition, CertificateId},
    configuration::ConfigSecretVariable,
    runtime::{RuntimeState, RuntimeUpdate, SourceId},
};

use crate::config::{ConfigError, FileConfig, modules::FileConfigValue};

#[derive(Default)]
struct AppliedFileState {
    sources: HashSet<SourceId>,
    certificates: HashSet<CertificateId>,
    modules: HashSet<String>,
    /// Files the config reads certificates, keys and module values from.
    files: Vec<PathBuf>,
}

pub struct FileProvider {
    config_path: PathBuf,
    applied: AppliedFileState,
}

impl FileProvider {
    pub fn new(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        // Not canonicalized: a mounted ConfigMap is a symlink whose target changes on update.
        let config_path = ::std::path::absolute(path.as_ref()).map_err(|error| {
            ConfigError::Config(format!(
                "cannot resolve configuration file '{}': {}",
                path.as_ref().display(),
                error
            ))
        })?;

        Ok(Self {
            config_path,
            applied: AppliedFileState::default(),
        })
    }

    pub async fn reload(&mut self, runtime: &RuntimeState) -> Result<(), ConfigError> {
        let config = FileConfig::load(&self.config_path)?;
        let config_directory = self.config_path.parent().unwrap_or_else(|| Path::new("."));

        let id = format!("file:{}", self.config_path.display());
        let mut updates = Vec::new();
        let mut next = AppliedFileState::default();

        for module in config.modules {
            next.modules.insert(module.name.clone());
            for value in module.config.values() {
                if let FileConfigValue::File(path) = value {
                    next.files.push(config_directory.join(path));
                }
            }

            updates.push(RuntimeUpdate::ReplaceModule(
                module.into_definition(config_directory)?,
            ));
        }

        for (order, ingress) in config.ingresses.into_iter().enumerate() {
            let source = SourceId::new(format!("{id}#ingress/{}", ingress.name));

            next.sources.insert(source.clone());

            updates.push(RuntimeUpdate::ReplaceSource(
                ingress.into_definition(source, order as u64),
            ));
        }

        for (order, cert) in config.certificates.into_iter().enumerate() {
            let cert_source = SourceId::new(format!("{id}#certificate/{}", cert.name));
            let cert_id = CertificateId::new(cert_source.clone(), cert.name.clone());

            next.certificates.insert(cert_id);
            for value in [&cert.certificate_chain, &cert.private_key] {
                if let ConfigSecretVariable::File { file } = value {
                    next.files.push(config_directory.join(file));
                }
            }

            let def: CertificateDefinition =
                cert.into_definition(cert_source, order as u64, config_directory);

            updates.push(RuntimeUpdate::ReplaceCertificate(def));
        }

        for source in self.applied.sources.difference(&next.sources) {
            updates.push(RuntimeUpdate::RemoveSource(source.clone()));
        }

        for certificate in self.applied.certificates.difference(&next.certificates) {
            updates.push(RuntimeUpdate::RemoveCertificate(certificate.clone()));
        }

        for module in self.applied.modules.difference(&next.modules) {
            updates.push(RuntimeUpdate::RemoveModule {
                name: module.clone(),
            });
        }

        runtime
            .apply(updates)
            .await
            .map_err(|error| ConfigError::Config(error.to_string()))?;

        self.applied = next;

        Ok(())
    }

    /// Polls the content of the config file and of every file it references. Polling sees what a
    /// watcher on the config path does not: rotated certificates and secrets, and the symlink swap
    /// Kubernetes uses to update a mounted ConfigMap.
    pub async fn run(
        &mut self,
        runtime: Arc<RuntimeState>,
        mut shutdown: pingora_core::server::ShutdownWatch,
    ) {
        let mut last_seen = None;
        let mut applied = None;
        let mut failed_at: Option<Instant> = None;

        loop {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return;
                    }
                    continue;
                }
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }

            let mut hasher = DefaultHasher::new();
            for path in ::std::iter::once(&self.config_path).chain(&self.applied.files) {
                path.hash(&mut hasher);
                tokio::fs::read(path).await.ok().hash(&mut hasher);
            }
            let seen = Some(hasher.finish());

            // Reload once two polls agree, so a file that is still being written is left alone.
            if seen != last_seen {
                last_seen = seen;
                failed_at = None;
                continue;
            }
            if seen == applied || failed_at.is_some_and(|at| at.elapsed() < Duration::from_secs(5))
            {
                continue;
            }

            match self.reload(&runtime).await {
                Ok(()) => {
                    applied = seen;
                    failed_at = None;
                    tracing::info!(path = %self.config_path.display(), "reloaded file configuration");
                }
                Err(error) => {
                    failed_at = Some(Instant::now());
                    tracing::error!(path = %self.config_path.display(), ?error, "failed to reload file configuration");
                }
            }
        }
    }
}
