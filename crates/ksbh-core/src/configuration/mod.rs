use crate::constants;

mod listeners_config;
mod module_runtime_config;
mod observability_config;
mod provider_config;
mod proxy_config;
mod public_endpoints_config;
mod server_config;
mod session_config;
mod static_files_config;
mod storage_config;
mod tls_config;
mod validation;
mod wasm_configuration;

pub use session_config::ResolvedCookieConfig as CookieConfig;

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
    pub public_endpoints: public_endpoints_config::PublicEndpointsConfig,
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
    pub public_endpoints: public_endpoints_config::PublicEndpointsConfig,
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
                    .try_parsing(true),
            )
            .build()?
            .try_deserialize()
            .map_err(ConfigurationError::from)
    }
}

impl TryFrom<RawConfiguration> for Configuration {
    type Error = ConfigurationError;

    fn try_from(value: RawConfiguration) -> Result<Self, Self::Error> {
        use validation::*;

        require_non_empty("sessions.cookie.name", &value.sessions.cookie.name)?;

        let parsed_cookie = cookie::Cookie::parse(format!("{}=value", value.sessions.cookie.name))
            .map_err(|_| ConfigurationError::InvalidValue {
                key: "sessions.cookie.name",
                message: "must be a valid cookie name".to_string(),
            })?;

        if parsed_cookie.name() != value.sessions.cookie.name {
            return Err(ConfigurationError::InvalidValue {
                key: "sessions.cookie.name",
                message: "must be a valid cookie name".to_string(),
            });
        }

        if matches!(
            value.sessions.cookie.same_site,
            session_config::SameSiteConfig::None
        ) && !value.sessions.cookie.secure
        {
            return Err(ConfigurationError::InvalidValue {
                key: "sessions.cookie.same_site",
                message: "SameSite=None requires sessions.cookie.secure=true".to_string(),
            });
        }

        require_non_empty("modules.internal_url", &value.modules.internal_url)?;
        value
            .modules
            .internal_url
            .parse::<http::Uri>()
            .map_err(|error| ConfigurationError::InvalidValue {
                key: "modules.internal_url",
                message: format!("invalid url {error}"),
            })?;
        require_readable_directory(
            "modules.modules_directory",
            &value.modules.modules_directory,
        )?;
        require_readable_directory("static_files.path", &value.static_files.path)?;
        require_non_empty("proxy.header.name", &value.proxy.header.name)?;
        require_non_empty("proxy.header.value", &value.proxy.header.value)?;

        if let Some(pyroscope) = &value.observability.pyroscope {
            require_non_empty("observability.pyroscope.endpoint", &pyroscope.endpoint)?;
        }

        match &value.provider {
            provider_config::ProviderConfig::File { path } => {
                require_readable_file("provider.path", path)?;
            }

            provider_config::ProviderConfig::Kubernetes {
                watch_namespace,
                ingress_class,
                ..
            } => {
                require_non_empty("provider.ingress_class", &ingress_class)?;
                if let Some(namespace) = watch_namespace {
                    require_non_empty("provider.watch_namespace", namespace)?;
                }
            }
        };

        if let Some(duration) = &value.sessions.cookie.expiration {
            require_duration_non_zero("sessions.cookie.expiration", duration)?;
        }
        require_duration_non_zero("storage.hot_ttl", &value.storage.hot_ttl)?;
        require_duration_non_zero("storage.redis_ttl", &value.storage.redis_ttl)?;
        require_duration_non_zero("storage.expiry_interval", &value.storage.expiry_interval)?;
        if let Some(duration) = &value.storage.max_ttl {
            require_duration_non_zero("storage.max_ttl", duration)?
        };

        let mut listeners: Vec<(&str, &::std::net::SocketAddr)> = vec![
            ("http", &value.listeners.http),
            ("https", &value.listeners.https),
            ("metrics", &value.listeners.metrics),
        ];

        if let Some(profiling) = &value.listeners.profiling {
            listeners.push(("profiling", profiling));
        }

        require_distinct_listeners(listeners.as_slice())?;

        let cookie_key = match &value.sessions.cookie.key {
            Some(value) => {
                let bytes = resolve_value("sessions.cookie.key", value)?;
                cookie::Key::try_from(bytes.as_slice()).map_err(|_| {
                    ConfigurationError::InvalidValue {
                        key: "sessions.cookie.key",
                        message: "must contain at least 64 bytes".to_string(),
                    }
                })?
            }
            None => {
                tracing::warn!(
                    "cookie key was generated for you, please provide your own, otherwise sessions won't survive on restarts."
                );
                cookie::Key::generate()
            }
        };

        let sessions = session_config::ResolvedSessionConfig {
            ttl_seconds: value.sessions.ttl_seconds,
            cookie: session_config::ResolvedCookieConfig {
                name: value.sessions.cookie.name,
                secure: value.sessions.cookie.secure,
                same_site: value.sessions.cookie.same_site,
                key: cookie_key,
                expiration: value
                    .sessions
                    .cookie
                    .expiration
                    .unwrap_or(tokio::time::Duration::from_hours(4)),
            },
        };

        let tls = match value.tls.fallback {
            Some(fallback) => {
                let certificate_pem = resolve_value(
                    "tls.fallback.certificate_chain",
                    &fallback.certificate_chain,
                )?;
                let private_key_pem =
                    resolve_value("tls.fallback.private_key", &fallback.private_key)?;

                let certificate_chain = pingora_core::tls::x509::X509::stack_from_pem(
                    &certificate_pem,
                )
                .map_err(|error| ConfigurationError::InvalidValue {
                    key: "tls.fallback.certificate_chain",
                    message: error.to_string(),
                })?;

                let Some(leaf_certificate) = certificate_chain.first() else {
                    return Err(ConfigurationError::InvalidValue {
                        key: "tls.fallback.certificate_chain",
                        message: "must contain at least one certificate".to_string(),
                    });
                };

                let private_key = pingora_core::tls::pkey::PKey::private_key_from_pem(
                    &private_key_pem,
                )
                .map_err(|error| ConfigurationError::InvalidValue {
                    key: "tls.fallback.private_key",
                    message: error.to_string(),
                })?;

                let public_key = leaf_certificate.public_key().map_err(|error| {
                    ConfigurationError::InvalidValue {
                        key: "tls.fallback.certificate_chain",
                        message: error.to_string(),
                    }
                })?;

                if !public_key.public_eq(&private_key) {
                    return Err(ConfigurationError::InvalidValue {
                        key: "tls.fallback",
                        message: "private key does not match the leaf certificate".to_string(),
                    });
                }

                tls_config::ResolvedTLSConfig {
                    fallback: (
                        ::std::sync::Arc::new(private_key),
                        ::std::sync::Arc::new(Vec::from(certificate_chain)),
                    ),
                }
            }
            None => {
                tracing::warn!("tls not set generating default");
                tls_config::ResolvedTLSConfig::generate_default_cert()?
            }
        };

        let header_name = http::HeaderName::from_bytes(value.proxy.header.name.as_bytes())
            .map_err(|error| ConfigurationError::InvalidValue {
                key: "proxy.header.name",
                message: error.to_string(),
            })?;

        let header_value =
            http::HeaderValue::try_from(value.proxy.header.value.as_str()).map_err(|error| {
                ConfigurationError::InvalidValue {
                    key: "proxy.header.value",
                    message: error.to_string(),
                }
            })?;

        let mut header = http::HeaderMap::new();
        header.insert(header_name, header_value);

        let resolved_proxy_config = proxy_config::ResolvedProxyConfig {
            trusted_proxies: value.proxy.trusted_proxies,
            header,
        };

        let resolved_storage_config = storage_config::ResolvedStorageConfig {
            redis_url: match value.storage.redis_url {
                Some(redis_url) => {
                    let parsed_url =
                        String::from_utf8(resolve_value("storage.redis_url", &redis_url)?)
                            .map_err(|error| ConfigurationError::InvalidValue {
                                key: "storage.redis_url",
                                message: format!(
                                    "'{redis_url:?}' has invalid utf8 data ('{error}')"
                                ),
                            })?;

                    if !(parsed_url.starts_with("redis://") || parsed_url.starts_with("rediss://"))
                    {
                        return Err(ConfigurationError::InvalidValue {
                            key: "storage.redis_url",
                            message: format!(
                                "invalid redis_url '{parsed_url}', it must begin with redis:// or rediss://"
                            ),
                        });
                    }

                    Some(parsed_url.trim_end_matches(['\r', '\n']).to_string())
                }
                None => None,
            },
            hot_ttl: value.storage.hot_ttl,
            redis_ttl: value.storage.redis_ttl,
            expiry_interval: value.storage.expiry_interval,
            max_ttl: value.storage.max_ttl.unwrap_or(value.storage.redis_ttl),
            max_key_size: value.storage.max_key_size.into(),
            max_value_size: value.storage.max_value_size.into(),
        };

        Ok(Configuration {
            server: value.server,
            static_files: value.static_files,
            listeners: value.listeners,
            public_endpoints: value.public_endpoints,
            provider: value.provider,
            storage: resolved_storage_config,
            sessions,
            modules: value.modules,
            proxy: resolved_proxy_config,
            tls,
            observability: value.observability,
            wasm: wasm_configuration::ResolvedWasmConfig {
                memory_size: value.wasm.memory_size.into(),
                table_size: value.wasm.table_size.into(),
            },
        })
    }
}

impl Configuration {
    pub fn load() -> Result<Self, ConfigurationError> {
        RawConfiguration::load()?.try_into()
    }
}
