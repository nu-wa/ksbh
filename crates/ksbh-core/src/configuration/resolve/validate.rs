use super::super::{
    ConfigurationError, RawConfiguration, provider_config, session_config, validation::*,
    wasm_configuration,
};

pub(super) fn validate(value: &RawConfiguration) -> Result<(), ConfigurationError> {
    require_non_empty("sessions.cookie.name", &value.sessions.cookie.name)?;

    let parsed_cookie = cookie::Cookie::parse(format!("{}=value", value.sessions.cookie.name))
        .map_err(|_error| ConfigurationError::InvalidValue {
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

    let callback_path = &value.modules.callback_path;
    if !callback_path.starts_with('/') || !callback_path.ends_with('/') {
        return Err(ConfigurationError::InvalidValue {
            key: "modules.callback_path",
            message: "must start and end with '/'".to_string(),
        });
    }
    require_readable_directory(
        "modules.modules_directory",
        &value.modules.modules_directory,
    )?;
    // A missing static directory is created at startup, as under a freshly mounted volume.
    if value.static_files.path.exists() {
        require_readable_directory("static_files.path", &value.static_files.path)?;
    }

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
            gateway_service,
            retry_interval,
        } => {
            require_non_empty("provider.ingress_class", ingress_class)?;

            if let Some(service) = gateway_service
                && !service.split_once('/').is_some_and(|(namespace, name)| {
                    !namespace.is_empty() && !name.is_empty() && !name.contains('/')
                })
            {
                return Err(ConfigurationError::InvalidValue {
                    key: "provider.gateway_service",
                    message: "must be namespace/name".to_string(),
                });
            }

            if let Some(namespace) = watch_namespace {
                require_non_empty("provider.watch_namespace", namespace)?;
            }

            require_duration_non_zero("provider.retry_interval", retry_interval)?;
        }
    };

    require_duration_non_zero("storage.hot_ttl", &value.storage.hot_ttl)?;
    require_duration_non_zero("storage.default_ttl", &value.storage.default_ttl)?;
    require_duration_non_zero("storage.expiry_interval", &value.storage.expiry_interval)?;
    require_duration_non_zero("storage.command_timeout", &value.storage.command_timeout)?;
    require_duration_non_zero("wasm.timeout", &value.wasm.timeout)?;
    require_duration_non_zero(
        "proxy.upstream_connect_timeout",
        &value.proxy.upstream_connect_timeout,
    )?;
    require_duration_non_zero(
        "proxy.client_write_timeout",
        &value.proxy.client_write_timeout,
    )?;
    require_duration_non_zero(
        "wasm.request_body_timeout",
        &value.wasm.request_body_timeout,
    )?;
    require_duration_non_zero(
        "wasm.outbound_http_timeout",
        &value.wasm.outbound_http_timeout,
    )?;

    if value.wasm.max_request_body_size.get() > wasm_configuration::MAX_REQUEST_BODY_SIZE {
        return Err(ConfigurationError::InvalidValue {
            key: "wasm.max_request_body_size",
            message: format!(
                "must not exceed {} bytes",
                wasm_configuration::MAX_REQUEST_BODY_SIZE
            ),
        });
    }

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

    Ok(())
}
