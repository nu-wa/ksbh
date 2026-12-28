use ksbh_core::{
    routing::{
        HostMatch, ModuleSelection, RouteConditions, RouteDefinition, RouteFilters, RouteScheme,
    },
    runtime::{FallbackDefinition, SourceDefinition},
};

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfigIngress {
    pub name: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default)]
    pub excluded_modules: Vec<String>,
    pub paths: Vec<FileConfigPath>,
    pub fallback: Option<FileConfigTarget>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfigPath {
    pub path: String,
    #[serde(rename = "type")]
    pub path_type: FileConfigPathType,
    pub target: FileConfigTarget,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileConfigServiceProtocol {
    #[default]
    Http1,
    /// Plaintext HTTP/2, or HTTP/2 over TLS when the service has `tls`.
    H2c,
    /// HTTP/2 over TLS. Without `tls` the service is unavailable.
    H2,
}

#[derive(Debug, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileConfigPathType {
    Exact,
    Prefix,
    ImplementationSpecific,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum FileConfigTarget {
    Service(FileConfigService),
    Static {
        #[serde(rename = "list-directory")]
        list_directory: Option<bool>,
    },
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfigService {
    pub host: String,
    pub port: u16,
    pub tls: Option<FileConfigServiceTls>,
    #[serde(default)]
    pub protocol: FileConfigServiceProtocol,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct FileConfigServiceTls {
    pub sni: Option<String>,
    #[serde(default = "default_true")]
    pub verify_certificate: bool,
    pub alternative_name: Option<String>,
}

fn default_true() -> bool {
    true
}

impl FileConfigIngress {
    pub fn into_definition(
        self,
        id: ksbh_core::runtime::SourceId,
        order: u64,
    ) -> ksbh_core::runtime::SourceDefinition {
        let host = match self.host {
            None => HostMatch::Any,
            Some(host) if host.starts_with("*.") => HostMatch::Wildcard(host),
            Some(host) => HostMatch::Exact(host),
        };

        let modules = ModuleSelection {
            enabled: self.modules,
            disabled: self.excluded_modules,
        };

        let routes = self
            .paths
            .into_iter()
            .map(|path| RouteDefinition {
                host: host.clone(),
                path: path.path,
                path_type: path.path_type.into(),
                scheme: RouteScheme::Any,
                conditions: RouteConditions::default(),
                filters: RouteFilters::default(),
                target: path.target.into(),
                modules: modules.clone(),
            })
            .collect();

        let fallback = self.fallback.map(|t| FallbackDefinition {
            target: t.into(),
            modules,
        });

        SourceDefinition {
            id,
            order,
            routes,
            fallback,
        }
    }
}

impl From<FileConfigPathType> for ksbh_core::routing::PathType {
    fn from(value: FileConfigPathType) -> Self {
        match value {
            FileConfigPathType::Exact => Self::Exact,
            FileConfigPathType::Prefix => Self::Prefix,
            FileConfigPathType::ImplementationSpecific => Self::ImplementationSpecific,
        }
    }
}

impl From<FileConfigServiceTls> for ksbh_core::routing::UpstreamTls {
    fn from(value: FileConfigServiceTls) -> Self {
        Self {
            sni: value.sni,
            verify_certificate: value.verify_certificate,
            alternative_name: value.alternative_name,
            ca: None,
            subject_alt_names: Vec::new(),
        }
    }
}

impl From<FileConfigTarget> for ksbh_core::routing::RouteTargetDefinition {
    fn from(value: FileConfigTarget) -> Self {
        use ksbh_core::routing::{RouteTargetDefinition, ServiceDefinition, ServiceEndpoint};

        match value {
            FileConfigTarget::Static { list_directory } => {
                RouteTargetDefinition::Static { list_directory }
            }

            FileConfigTarget::Service(service) => {
                let missing_tls = matches!(service.protocol, FileConfigServiceProtocol::H2)
                    && service.tls.is_none();
                if missing_tls {
                    tracing::warn!(
                        host = service.host,
                        port = service.port,
                        "`protocol: h2` needs `tls`; the service is unavailable. Use `h2c` for plaintext"
                    );
                }

                RouteTargetDefinition::Service(ServiceDefinition {
                    endpoint: (!missing_tls).then_some(ServiceEndpoint {
                        host: service.host,
                        port: service.port,
                    }),
                    tls: service.tls.map(Into::into),
                    http2: !matches!(service.protocol, FileConfigServiceProtocol::Http1),
                    invalid: false,
                    filters: Default::default(),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_misspelled_key_on_a_static_target_is_an_error() {
        let parse = |text: &str| {
            config::Config::builder()
                .add_source(config::File::from_str(text, config::FileFormat::Yaml))
                .build()
                .and_then(|built| built.try_deserialize::<FileConfigPath>())
        };
        let path =
            |key: &str| format!("path: /\ntype: prefix\ntarget:\n  static:\n    {key}: true\n");
        let accepted = parse(&path("list-directory")).map(drop);
        assert_eq!(accepted.map_err(|error| error.to_string()), Ok(()));
        assert!(parse(&path("list_directory")).err().is_some());
    }
}
