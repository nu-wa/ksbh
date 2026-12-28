mod keys;
mod validate;

use super::{
    Configuration, ConfigurationError, RawConfiguration, proxy_config, storage_config, tls_config,
    validation::*, wasm_configuration,
};

impl TryFrom<RawConfiguration> for Configuration {
    type Error = ConfigurationError;

    fn try_from(value: RawConfiguration) -> Result<Self, Self::Error> {
        validate::validate(&value)?;

        let sessions = keys::sessions(value.sessions)?;
        let reputation_key = keys::reputation_key(value.proxy.reputation_key.as_ref())?;

        let fallback = match value.tls.fallback.as_ref() {
            Some(fallback) => {
                let certificate_pem = resolve_value(
                    "tls.fallback.certificate_chain",
                    &fallback.certificate_chain,
                )?;
                let private_key_pem =
                    resolve_value("tls.fallback.private_key", &fallback.private_key)?;

                crate::certs::Certificate::new(&private_key_pem, &certificate_pem).map_err(
                    |error| ConfigurationError::InvalidValue {
                        key: "tls.fallback",
                        message: error.to_string(),
                    },
                )?
            }
            None => {
                tracing::warn!("tls not set generating default");
                tls_config::ResolvedTLSConfig::generate_default_cert()?
            }
        };

        let tls = value.tls.resolve(fallback)?;

        if !(1..=9).contains(&value.proxy.compression_level) {
            return Err(ConfigurationError::InvalidValue {
                key: "proxy.compression_level",
                message: "must be from 1 to 9".to_string(),
            });
        }

        let not_found = match &value.proxy.not_found {
            None => None,
            Some(page) => {
                let authority = page
                    .host
                    .trim()
                    .to_ascii_lowercase()
                    .parse::<http::uri::Authority>()
                    .ok()
                    .filter(|authority| authority.port().is_none() && !authority.host().is_empty())
                    .ok_or_else(|| ConfigurationError::InvalidValue {
                        key: "proxy.not_found.host",
                        message: format!("'{}' is not a host name", page.host),
                    })?;
                let path = crate::proxy::request::path::normalize(&page.path)
                    .filter(|path| path.starts_with('/'))
                    .and_then(|path| path.parse::<http::uri::PathAndQuery>().ok())
                    .ok_or_else(|| ConfigurationError::InvalidValue {
                        key: "proxy.not_found.path",
                        message: format!("'{}' is not a path starting with /", page.path),
                    })?;
                Some(proxy_config::ResolvedNotFound { authority, path })
            }
        };

        let resolved_proxy_config = proxy_config::ResolvedProxyConfig {
            https_redirect: value.proxy.https_redirect,
            https_redirect_port: value.proxy.https_redirect_port,
            compression: value.proxy.compression,
            compression_level: value.proxy.compression_level,
            trusted_proxies: value.proxy.trusted_proxies,
            reputation_key,
            upstream_retries: value.proxy.upstream_retries,
            upstream_connect_timeout: value.proxy.upstream_connect_timeout,
            upstream_read_timeout: value.proxy.upstream_read_timeout,
            upstream_idle_connections: value.proxy.upstream_idle_connections,
            client_write_timeout: value.proxy.client_write_timeout,
            client_keys: value.proxy.client_keys,
            ja4: value.proxy.ja4,
            asn_database: value.proxy.asn_database,
            max_request_head_bytes: value.proxy.max_request_head_bytes.get(),
            not_found,
        };

        let resolved_storage_config = storage_config::ResolvedStorageConfig {
            postgres_url: match value.storage.postgres_url {
                Some(postgres_url) => {
                    let parsed_url =
                        String::from_utf8(resolve_value("storage.postgres_url", &postgres_url)?)
                            .map_err(|error| ConfigurationError::InvalidValue {
                                key: "storage.postgres_url",
                                message: format!(
                                    "'{postgres_url:?}' has invalid utf8 data ('{error}')"
                                ),
                            })?;

                    // The value is not repeated in the error: it may hold a password.
                    if !(parsed_url.starts_with("postgres://")
                        || parsed_url.starts_with("postgresql://"))
                    {
                        return Err(ConfigurationError::InvalidValue {
                            key: "storage.postgres_url",
                            message: "it must begin with postgres:// or postgresql://".into(),
                        });
                    }

                    Some(parsed_url.trim_end_matches(['\r', '\n']).to_string())
                }
                None => None,
            },
            hot_ttl: value.storage.hot_ttl,
            default_ttl: value.storage.default_ttl,
            expiry_interval: value.storage.expiry_interval,
            max_ttl: value.storage.max_ttl.unwrap_or(value.storage.default_ttl),
            max_key_size: value.storage.max_key_size.into(),
            max_value_size: value.storage.max_value_size.into(),
            command_timeout: value.storage.command_timeout,
            revalidate_after: value.storage.revalidate_after,
            max_connections: value.storage.max_connections.get(),
            memory_max_entries: value.storage.memory_max_entries.get(),
            memory_max_bytes: value.storage.memory_max_bytes.get(),
        };

        Ok(Configuration {
            server: value.server,
            static_files: value.static_files,
            listeners: value.listeners,
            provider: value.provider,
            storage: resolved_storage_config,
            sessions,
            modules: value.modules,
            proxy: resolved_proxy_config,
            tls,
            observability: value.observability,
            wasm: wasm_configuration::ResolvedWasmConfig {
                memory_size: value.wasm.memory_size.get().saturating_mul(1024 * 1024),
                table_size: value.wasm.table_size.into(),
                timeout: value.wasm.timeout,
                failure_policy: value.wasm.failure_policy,
                request_body_timeout: value.wasm.request_body_timeout,
                max_request_body_size: value.wasm.max_request_body_size.into(),
                outbound_http_timeout: value.wasm.outbound_http_timeout,
                outbound_http_max_response_size: value.wasm.outbound_http_max_response_size.into(),
                pooling: value.wasm.pooling.clone(),
                reuse: value.wasm.reuse.clone(),
                cache_directory: value.wasm.cache_directory.clone(),
                allowed_capabilities: crate::routing::modules::parse_capabilities(
                    &value.wasm.allowed_capabilities,
                )
                .map_err(|failed_cap| ConfigurationError::InvalidValue {
                    key: "wasm.allowed_capabilities",
                    message: format!("unknown capability '{failed_cap}'"),
                })?,
            },
        })
    }
}
