use ksbh_core::KsbhArc;
use ksbh_core::KsbhVec;

pub fn start_pingora(
    config: ksbh_core::Config,
    storage: KsbhArc<ksbh_core::Storage>,
    _guard: tracing_appender::non_blocking::WorkerGuard,
) -> anyhow::Result<()> {
    let (tx, rx) = tokio::sync::mpsc::channel(1024);

    // Sessions for both proxy and modules (key = ModuleSessionKey)
    let sessions: ksbh_core::storage::redis_hashmap::RedisHashMap<
        ksbh_core::storage::module_session_key::ModuleSessionKey,
        KsbhVec<u8>,
    > = ksbh_core::storage::redis_hashmap::RedisHashMap::new(
        Some(::std::time::Duration::from_hours(24)),
        Some(::std::time::Duration::from_hours(48)),
        Some(storage.clone()),
    );

    let sessions: KsbhArc<
        ksbh_core::storage::redis_hashmap::RedisHashMap<
            ksbh_core::storage::module_session_key::ModuleSessionKey,
            KsbhVec<u8>,
        >,
    > = KsbhArc::new(sessions);
    let metrics_w = ksbh_core::metrics::Metrics::create();
    let cookie_settings = KsbhArc::new(ksbh_core::cookies::CookieSettings::from_config(&config)?);
    // Single signals instance shared by ModuleHost (FFI path) and ProxyService
    // (request_started/finished + observe_completion). A fresh `RuntimeSignals`
    // is fine — Prometheus metrics in `metrics::prom` are the source of truth
    // for scraped telemetry; this is the in-process counter that modules
    // observe via host_fn_signal_get.
    let signals: KsbhArc<dyn ksbh_core::metrics::runtime_signals::RuntimeSignalReader> = {
        let raw: std::sync::Arc<dyn ksbh_core::metrics::runtime_signals::RuntimeSignalReader> =
            std::sync::Arc::new(ksbh_core::metrics::runtime_signals::RuntimeSignals::new());
        KsbhArc::from(raw)
    };
    let modules = KsbhArc::new(ksbh_core::modules::runtime::module_host::ModuleHost::new(
        sessions.clone(),
        signals.clone(),
    ));
    let (router_r, router_w) = ksbh_core::routing::Router::create();
    let (certs_r, certs_w) = ksbh_core::certs::CertsRegistry::create();

    // Determine which config provider to use based on KSBH__CONFIG_PATHS__CONFIG env var
    let config_provider: Box<dyn ksbh_core::config_provider::ConfigProvider> =
        match ksbh_core::utils::get_env_prefer_file("KSBH__CONFIG_PATHS__CONFIG") {
            Ok(config_path) => {
                tracing::info!(
                    "Using file-based config provider with path: {}",
                    config_path
                );
                Box::new(ksbh_config_providers_file::FileProvider::new(&config_path))
            }
            Err(_) => {
                tracing::info!("Using kubernetes config provider");
                Box::new(ksbh_config_providers_kubernetes::KubeConfigProvider::new(
                    config.kubernetes.namespace.clone(),
                    config.kubernetes.cross_namespace_secrets,
                ))
            }
        };

    let mut config_service = pingora::services::background::background_service(
        "config_service",
        ksbh_core::config_provider::ConfigService::new(config_provider, router_w, certs_w),
    );

    config_service.threads = Some(1);

    let mut pingora_server = pingora::server::Server::new_with_opt_and_conf(
        pingora::server::configuration::Opt {
            daemon: false,
            ..Default::default()
        },
        config
            .to_server_conf()
            .validate()
            .map_err(|e| ::std::io::Error::new(::std::io::ErrorKind::InvalidData, e))?,
    );

    let dynamic_cert = Box::new(crate::tls::DynamicTLS::new(certs_r));
    let mut tls_settings = pingora::listeners::tls::TlsSettings::with_callbacks(dynamic_cert)
        .expect("Could not create TLS settings");
    tls_settings
        .set_ciphersuites(
            "TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256",
        )
        .expect("Could not set ciphersuites");
    tls_settings.enable_h2();

    let config = KsbhArc::new(config);

    let mut prom_service = pingora::services::listening::Service::prometheus_http_service();
    prom_service.threads = Some(1);

    prom_service.add_tcp(&config.listen_addresses.prometheus.to_string());

    let mut static_internal = crate::apps::static_http_service(config.clone());
    static_internal.add_tcp(&config.listen_addresses.internal.to_string());
    static_internal.threads = Some(2);

    let services: Vec<Box<dyn pingora::services::ServiceWithDependents>> = vec![
        Box::new(static_internal),
        Box::new(config_service),
        Box::new({
            let mut bg_service = pingora::services::background::background_service(
                "background service (web server)",
                crate::services::BackgroundService::new(
                    modules.clone(),
                    config.clone(),
                    sessions.clone(),
                ),
            );
            bg_service.threads = Some(1);
            bg_service
        }),
        Box::new({
            let mut metrics_service = pingora::services::background::background_service(
                "metrics service",
                crate::services::metrics::MetricsService::new(rx, metrics_w),
            );
            metrics_service.threads = Some(1);
            metrics_service
        }),
        Box::new(prom_service),
        Box::new({
            let mut proxy_service = crate::proxy::proxy_service::create_service(
                config.clone(),
                tls_settings,
                router_r,
                tx,
                sessions,
                modules,
                cookie_settings,
                signals,
            );
            proxy_service.threads = Some(config.threads);
            proxy_service
        }),
    ];

    #[cfg(feature = "profiling-heap")]
    {
        let mut profiling_service = crate::profiling::profiling_service();
        profiling_service.add_tcp(&config.listen_addresses.profiling.to_string());
        profiling_service.threads = Some(1);
        services.push(Box::new(profiling_service));
    }

    pingora_server.add_services(services);
    pingora_server.bootstrap();
    pingora_server.run(pingora::server::RunArgs::default());
    Ok(())
}
