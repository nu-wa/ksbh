use ::std::collections::HashSet;

use ksbh_core::{
    certs::{CertificateDefinition, CertificateId, CertificateMaterial},
    configuration::ConfigSecretVariable,
    routing::HostMatch,
};

pub mod ingress;
pub mod modules;

pub use ksbh_core::error::ConfigError;

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    #[serde(default)]
    pub modules: Vec<modules::FileConfigModule>,
    #[serde(default)]
    pub ingresses: Vec<ingress::FileConfigIngress>,
    #[serde(default)]
    pub certificates: Vec<FileCertificate>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct FileCertificate {
    pub name: String,
    pub hosts: Vec<String>,
    pub certificate_chain: ksbh_core::configuration::ConfigSecretVariable,
    pub private_key: ksbh_core::configuration::ConfigSecretVariable,
}

impl FileConfig {
    pub fn load(config_path: &::std::path::Path) -> Result<Self, ConfigError> {
        let text = ::std::fs::read_to_string(config_path).map_err(|error| {
            ConfigError::Config(format!("cannot read '{}': {error}", config_path.display()))
        })?;

        if text.trim().is_empty() {
            return Err(ConfigError::Validation(
                "configuration file is blank; keeping the last valid configuration".to_string(),
            ));
        }

        let cfg = config::Config::builder()
            .add_source(config::File::from(config_path).required(true))
            .build()?;

        let cfg: Self = cfg.try_deserialize()?;

        cfg.validate()?;

        Ok(cfg)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        let mut module_names = HashSet::new();

        for module in &self.modules {
            if module.name.trim().is_empty() {
                return Err(ConfigError::Validation(
                    "module name cannot be empty".to_string(),
                ));
            }

            if !module_names.insert(module.name.as_str()) {
                return Err(ConfigError::Validation(format!(
                    "duplicate module name '{}'",
                    module.name
                )));
            }

            if module.mod_type.trim().is_empty() {
                return Err(ConfigError::Validation(format!(
                    "module '{}' has an empty type",
                    module.name
                )));
            }

            for (key, value) in &module.config {
                if key.trim().is_empty() {
                    return Err(ConfigError::Validation(format!(
                        "module '{}' has an empty configuration key",
                        module.name
                    )));
                }

                match value {
                    modules::FileConfigValue::Environment(variable)
                        if variable.trim().is_empty() =>
                    {
                        return Err(ConfigError::Validation(format!(
                            "module '{}' configuration '{}' has an empty environment variable",
                            module.name, key
                        )));
                    }
                    modules::FileConfigValue::File(path) if path.as_os_str().is_empty() => {
                        return Err(ConfigError::Validation(format!(
                            "module '{}' configuration '{}' has an empty file path",
                            module.name, key
                        )));
                    }
                    _ => {}
                }
            }
        }

        let mut certificate_names = HashSet::new();

        for cert in &self.certificates {
            if cert.name.trim().is_empty() {
                return Err(ConfigError::Validation(
                    "certificate name cannot be empty".to_string(),
                ));
            }

            if !certificate_names.insert(cert.name.as_str()) {
                return Err(ConfigError::Validation(format!(
                    "duplicate certificate name '{}'",
                    cert.name
                )));
            }
        }

        let mut ingress_names = HashSet::new();

        for ingress in &self.ingresses {
            if ingress.name.trim().is_empty() {
                return Err(ConfigError::Validation(
                    "ingress name cannot be empty".to_string(),
                ));
            }

            if !ingress_names.insert(ingress.name.as_str()) {
                return Err(ConfigError::Validation(format!(
                    "duplicate ingress name '{}'",
                    ingress.name
                )));
            }

            if ingress.host.as_deref().is_some_and(str::is_empty) {
                return Err(ConfigError::Validation(format!(
                    "ingress '{}' has an empty host",
                    ingress.name
                )));
            }

            let mut routes = HashSet::new();

            for path in &ingress.paths {
                if !routes.insert((path.path.as_str(), &path.path_type)) {
                    return Err(ConfigError::Validation(format!(
                        "ingress '{}' has duplicate route '{}'",
                        ingress.name, path.path
                    )));
                }
            }
        }

        Ok(())
    }
}

impl FileCertificate {
    pub fn into_definition(
        self,
        source: ksbh_core::runtime::SourceId,
        source_order: u64,
        config_directory: &::std::path::Path,
    ) -> CertificateDefinition {
        let Self {
            name,
            hosts,
            certificate_chain,
            private_key,
        } = self;

        let resolve = |field: &'static str, value: ConfigSecretVariable| -> Result<Vec<u8>, ()> {
            match value {
                ConfigSecretVariable::Literal(v) => Ok(v.into_bytes()),
                ConfigSecretVariable::File { file } => {
                    let path = if file.is_absolute() {
                        file
                    } else {
                        config_directory.join(file)
                    };

                    ::std::fs::read(&path).map_err(|error| {
                        tracing::warn!(certificate = %name, field, path = %path.display(), ?error, "failed to read cert material");
                    })
                }
            }
        };

        let material = match (
            resolve("certificate-chain", certificate_chain),
            resolve("private-key", private_key),
        ) {
            (Ok(cert_chain_pem), Ok(private_key_pem)) => CertificateMaterial::Available {
                certificate_chain_pem: cert_chain_pem,
                private_key_pem,
            },
            _ => CertificateMaterial::TemporarilyUnavailable,
        };

        let hosts = hosts
            .into_iter()
            .map(|host| {
                if host.starts_with("*.") {
                    HostMatch::Wildcard(host)
                } else {
                    HostMatch::Exact(host)
                }
            })
            .collect();

        CertificateDefinition {
            id: CertificateId::new(source, name),
            source_order,
            hosts,
            material,
        }
    }
}
