use ::std::sync::Arc;

use async_trait::async_trait;
use pingora::{
    listeners::ListenerConfig,
    protocols::l4::stream::L4BufferSettings,
    server::{ListenFds, ShutdownWatch, configuration::ServerConf},
    services::Service,
};

use ksbh_core::{
    configuration::Configuration,
    proxy::{ProxyService, service::ProxyServiceArgs},
};

use crate::{ksbh_runtime::SharedCell, tls::DynamicTLS};

/// HTTP and HTTPS listeners. They start only after `KsbhRuntime` is ready.
pub struct ProxyListeners {
    config: Arc<Configuration>,
    shared: SharedCell,
    server_conf: Arc<ServerConf>,
    recorder: ksbh_core::metrics::Recorder,
}

impl ProxyListeners {
    pub fn new(
        config: Arc<Configuration>,
        shared: SharedCell,
        server_conf: Arc<ServerConf>,
        recorder: ksbh_core::metrics::Recorder,
    ) -> Self {
        Self {
            config,
            shared,
            server_conf,
            recorder,
        }
    }
}

#[async_trait]
impl Service for ProxyListeners {
    async fn start_service(
        &mut self,
        #[cfg(unix)] fds: Option<ListenFds>,
        shutdown: ShutdownWatch,
        listeners_per_fd: usize,
    ) {
        let Some(shared) = self.shared.get().cloned() else {
            tracing::error!("proxy listeners started before runtime state was published");
            return;
        };

        let proxy_service = ProxyService::new(ProxyServiceArgs {
            config: self.config.clone(),
            module_runtime: shared.module_runtime.clone(),
            snapshots: shared.state.snapshots(),
            clients: shared.clients.clone(),
            in_flight: shared.in_flight.clone(),
            recorder: self.recorder.clone(),
        });

        let mut http_proxy = pingora::proxy::http_proxy(&self.server_conf, proxy_service);
        let mut server_options = pingora::apps::HttpServerOptions::default();
        // HTTP/1 connections are closed after 60 idle seconds too.
        server_options.h2_idle_timeout = Some(::std::time::Duration::from_secs(60));
        // Clients that speak HTTP/2 without TLS, such as gRPC, send the HTTP/2 preface at once.
        server_options.h2c = true;
        let head_limit = self.config.proxy.max_request_head_bytes;
        server_options.h1_header_size_limit =
            Some(usize::try_from(head_limit).unwrap_or(usize::MAX));
        http_proxy.server_options = Some(server_options);
        let mut h2_options = pingora::protocols::http::v2::server::default_h2_options();
        h2_options.max_header_list_size(head_limit);
        http_proxy.h2_options = Some(h2_options);

        let proxy_inner = crate::header_deadline::ConnectionDeadline {
            inner: Arc::new(http_proxy),
        };
        let mut proxy =
            pingora::services::listening::Service::new("HttpProxy".to_string(), proxy_inner);
        if self.config.proxy.ja4 {
            let reader = crate::tls::ja4::Ja4Reader(shared.clients.clone());
            proxy
                .endpoints()
                .set_pre_tls_callback(::std::sync::Arc::new(reader));
        }

        let mut sock_opts = pingora::listeners::TcpSocketOptions::default();
        sock_opts.tcp_fastopen = Some(self.config.server.tcp_options.fast_open_queue_size.into());
        sock_opts.so_reuseport = Some(self.config.server.tcp_options.reuse_port);

        let dynamic_cert = Box::new(DynamicTLS::new(
            shared.state.snapshots(),
            self.config.tls.fallback.clone(),
        ));

        let mut tls_settings =
            match pingora::listeners::tls::TlsSettings::with_callbacks(dynamic_cert) {
                Ok(settings) => settings,
                Err(error) => {
                    tracing::error!("cannot create TLS settings: {error}");
                    return;
                }
            };
        let tls = &self.config.tls;

        if let Err(error) =
            tls_settings.set_min_proto_version(Some(tls.minimum_version.ssl_version()))
        {
            tracing::error!("cannot set minimum TLS version: {error}");
            return;
        }

        if let Some(cipher_list) = &tls.cipher_list
            && let Err(error) = tls_settings.set_cipher_list(cipher_list)
        {
            tracing::error!("cannot set TLS cipher list: {error}");
            return;
        }

        if let Some(cipher_suites) = &tls.cipher_suites
            && let Err(error) = tls_settings.set_ciphersuites(cipher_suites)
        {
            tracing::error!("cannot set TLS cipher suites: {error}");
            return;
        }

        if tls.http2 {
            tls_settings.enable_h2();
        }

        // Pingora's default read buffer is 64 KiB, which every open connection holds, idle or not.
        // No write buffer: Pingora does not flush a response that has a Content-Length until its
        // last byte, so anything buffered here is held back from the client until then.
        let buffers = L4BufferSettings::new(16 * 1024, 0);
        proxy.add_listener(
            ListenerConfig::tcp(self.config.listeners.http.to_string())
                .tcp_socket_options(sock_opts)
                .l4_buffer(buffers),
        );
        proxy.add_listener(
            ListenerConfig::tcp(self.config.listeners.https.to_string())
                .tls(tls_settings)
                .l4_buffer(buffers),
        );
        proxy.threads = Some(self.config.server.threads.get());

        <pingora::services::listening::Service<_> as Service>::start_service(
            &mut proxy,
            fds,
            shutdown,
            listeners_per_fd,
        )
        .await;
    }

    fn name(&self) -> &str {
        "http_proxy"
    }
}
