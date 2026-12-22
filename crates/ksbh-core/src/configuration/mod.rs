use crate::constants;

mod listeners_config;
mod module_runtime_config;
mod observability_config;
mod provider_config;
mod proxy_config;
mod resolve;
mod server_config;
mod session_config;
mod static_files_config;
mod storage_config;
mod tls_config;
mod validation;
mod wasm_configuration;

pub use module_runtime_config::{ModuleDatabaseConfig, ModuleFilesConfig};
pub use provider_config::ProviderConfig;
pub use proxy_config::BuiltinMode;
pub use session_config::ResolvedCookieConfig as CookieConfig;
pub use wasm_configuration::ModuleFailurePolicy;

#[derive(Debug, thiserror::Error)]
pub enum ConfigurationError {
    #[error("'{0}' value cannot be empty")]
    EmptyValue(String),

    #[error("failed to parse configuration ('{0}')")]
    ConfigError(#[from] config::ConfigError),

    #[error("invalid path for `{key}` (`{path}`): {source}")]
    InvalidPath {
        key: &'static str,
        path: ::std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid value for `{key}` (`{message}`)")]
    InvalidValue { key: &'static str, message: String },
    #[error("failed to generate a random configuration secret: {0}")]
    RandomError(#[from] rand::Error),
}

#[derive(Clone, serde::Deserialize)]
#[serde(untagged)]
pub enum ConfigSecretVariable {
    Literal(String),
    File { file: ::std::path::PathBuf },
}

#[derive(Clone, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RawConfiguration {
    pub server: server_config::ServerConfig,
    pub listeners: listeners_config::ListenersConfig,
    pub provider: provider_config::ProviderConfig,
    pub storage: storage_config::StorageConfig,
    pub sessions: session_config::SessionConfig,
    pub modules: module_runtime_config::ModuleRuntimeConfig,
    pub static_files: static_files_config::StaticFileConfig,
    pub proxy: proxy_config::ProxyConfig,
    pub tls: tls_config::TLSConfig,
    pub observability: observability_config::ObservabilityConfig,
    pub wasm: wasm_configuration::WasmConfig,
}

#[derive(Clone)]
pub struct Configuration {
    pub server: server_config::ServerConfig,
    pub listeners: listeners_config::ListenersConfig,
    pub provider: provider_config::ProviderConfig,
    pub storage: storage_config::ResolvedStorageConfig,
    pub sessions: session_config::ResolvedSessionConfig,
    pub modules: module_runtime_config::ModuleRuntimeConfig,
    pub static_files: static_files_config::StaticFileConfig,
    pub proxy: proxy_config::ResolvedProxyConfig,
    pub tls: tls_config::ResolvedTLSConfig,
    pub observability: observability_config::ObservabilityConfig,
    pub wasm: wasm_configuration::ResolvedWasmConfig,
}

impl ::std::fmt::Debug for ConfigSecretVariable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Literal(_) => f.write_str("Literal([REDACTED])"),
            Self::File { file } => f.debug_struct("File").field("file", file).finish(),
        }
    }
}

impl RawConfiguration {
    pub fn load() -> Result<Self, ConfigurationError> {
        let configuration_path_env_value = ::std::env::var_os(constants::KSBH_DEFAULT_CONFIG_KEY);
        let configuration_path = configuration_path_env_value
            .as_ref()
            .map(::std::path::PathBuf::from)
            .unwrap_or_else(|| ::std::path::PathBuf::from(constants::KSBH_DEFAULT_CONFIG_PATH));

        let file_required = configuration_path_env_value.is_some();

        config::Config::builder()
            .add_source(config::File::from(configuration_path).required(file_required))
            .add_source(
                config::Environment::with_prefix("KSBH")
                    .prefix_separator("__")
                    .separator("__")
                    .ignore_empty(true)
                    .try_parsing(true)
                    // The settings that are lists, written as `a,b` in the environment.
                    .list_separator(",")
                    .with_list_parse_key("proxy.trusted_proxies")
                    .with_list_parse_key("wasm.allowed_capabilities"),
            )
            .build()?
            .try_deserialize()
            .map_err(ConfigurationError::from)
    }
}

impl Configuration {
    pub fn load() -> Result<Self, ConfigurationError> {
        RawConfiguration::load()?.try_into()
    }
}
