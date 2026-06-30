use ksbh_core::KsbhArc;
use ksbh_core::KsbhVec;

#[allow(clippy::too_many_arguments)]
pub fn create_service(
    config: KsbhArc<ksbh_core::Config>,
    tls_settings: pingora::listeners::tls::TlsSettings,
    hosts: KsbhArc<dyn ksbh_core::traits::RouterRead>,
    metrics_sender: tokio::sync::mpsc::Sender<ksbh_core::metrics::RequestMetrics>,
    sessions: KsbhArc<
        ksbh_core::storage::redis_hashmap::RedisHashMap<
            ksbh_core::storage::module_session_key::ModuleSessionKey,
            KsbhVec<u8>,
        >,
    >,
    modules: KsbhArc<ksbh_core::modules::runtime::module_host::ModuleHost>,
    cookie_settings: KsbhArc<ksbh_core::cookies::CookieSettings>,
    signals: KsbhArc<dyn ksbh_core::metrics::runtime_signals::RuntimeSignalReader>,
) -> pingora::services::listening::Service<pingora::proxy::HttpProxy<ksbh_core::ProxyService>> {
    let pingora_server_conf = KsbhArc::new(
        config
            .to_server_conf()
            .validate()
            .expect("Invalid server configuration"),
    );

    let error_renderer: KsbhArc<dyn ksbh_core::proxy::stages::ErrorRenderer> = {
        let raw: std::sync::Arc<dyn ksbh_core::proxy::stages::ErrorRenderer> =
            std::sync::Arc::new(super::error_renderer::BinErrorRenderer::new());
        KsbhArc::from(raw)
    };

    let proxy_service = ksbh_core::proxy::ProxyService::new(
        config.clone(),
        hosts,
        metrics_sender,
        sessions,
        modules,
        cookie_settings,
        signals,
        error_renderer,
    );

    let proxy_inner = pingora::proxy::http_proxy(&pingora_server_conf.inner, proxy_service);

    let mut proxy =
        pingora::services::listening::Service::new("HttpProxy".to_string(), proxy_inner);

    let perf = &config.performance;
    let tcp_fastopen = perf
        .tcp_fastopen
        .unwrap_or(config.constants.tcp_fastopen_queue_size);
    let so_reuseport = perf.so_reuseport.unwrap_or(false);

    let mut sock_opts = pingora::listeners::TcpSocketOptions::default();
    sock_opts.tcp_fastopen = Some(tcp_fastopen);
    sock_opts.so_reuseport = Some(so_reuseport);

    proxy.add_tcp_with_settings(&config.listen_addresses.http.to_string(), sock_opts.clone());
    proxy.add_tls_with_settings(
        &config.listen_addresses.https.to_string(),
        None,
        tls_settings,
    );

    proxy
}
