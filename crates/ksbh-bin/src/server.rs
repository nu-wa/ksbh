//! Bootstraps Pingora and the KSBH services.

use ::std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

use pingora::server::{RunArgs, configuration::Opt, configuration::ServerConf};

use ksbh_core::configuration::Configuration;

use crate::{
    fatal::FatalSignal,
    ksbh_runtime::{KsbhRuntime, SharedCell},
    proxy_listeners::ProxyListeners,
    runtime_health::RuntimeHealth,
};

/// Runs KSBH in the foreground. Returns an error after a fatal runtime event.
pub fn run(config: Configuration, _guard: crate::log_writer::LogGuard) -> anyhow::Result<()> {
    let mut server = pingora::server::Server::new_with_opt_and_conf(
        Opt {
            daemon: false,
            ..Default::default()
        },
        ServerConf {
            threads: config.server.threads.get(),
            max_retries: usize::from(config.proxy.upstream_retries) + 1,
            // Pingora takes this per thread and multiplies it back up.
            upstream_keepalive_pool_size: config
                .proxy
                .upstream_idle_connections
                .get()
                .div_ceil(config.server.threads.get()),
            grace_period_seconds: Some(config.server.grace_period_seconds),
            graceful_shutdown_timeout_seconds: Some(
                config.server.graceful_shutdown_timeout_seconds,
            ),
            ..Default::default()
        },
    );

    // Declared after `_guard`, so every queued request is recorded before the log queue closes.
    let (recorder, _recorder_guard) = ksbh_core::metrics::Recorder::start()?;
    let server_conf = server.configuration.clone();
    let config = Arc::new(config);
    let shared: SharedCell = Arc::new(OnceLock::new());
    let failed = Arc::new(AtomicBool::new(false));
    let (fatal, shutdown_signals) = FatalSignal::new(failed.clone());

    let health = Arc::new(RuntimeHealth::new(config.storage.postgres_url.is_some()));

    let runtime = server.add_service(KsbhRuntime::new(
        config.clone(),
        shared.clone(),
        fatal,
        health.clone(),
    ));

    let listeners = server.add_service(ProxyListeners::new(
        config.clone(),
        shared.clone(),
        server_conf,
        recorder,
    ));
    listeners.add_dependency(&runtime);

    let mut metrics = crate::metrics_app::metrics_service(health, shared);
    metrics.threads = Some(1);
    metrics.add_tcp(&config.listeners.metrics.to_string());
    server.add_service(metrics);

    #[cfg(feature = "profiling-heap")]
    if let Some(address) = config.listeners.profiling {
        let mut profiling = crate::profiling::profiling_service();
        profiling.threads = Some(1);
        profiling.add_tcp(&address.to_string());
        server.add_service(profiling);
    }

    server.bootstrap();
    server.run(RunArgs {
        shutdown_signal: Box::new(shutdown_signals),
    });

    if failed.load(Ordering::SeqCst) {
        anyhow::bail!("KSBH stopped after a fatal runtime error");
    }

    Ok(())
}
