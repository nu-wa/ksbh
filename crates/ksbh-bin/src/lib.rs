//! ksbh library: the proxy, split from the binary so the bulk of the code is a cacheable
//! crate. `main.rs` only sets the allocator and calls [`run`].

#[cfg(any(feature = "profiling-heap", feature = "profiling-pyroscope"))]
mod profiling;

mod fatal;
mod header_deadline;
mod ksbh_runtime;
mod log_writer;
mod metrics_app;
mod proxy_listeners;
mod runtime_health;
mod server;
mod services;
mod tls;

use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

/// Bytes of log lines that may wait for stdout. Beyond this, requests wait for the writer.
const QUEUED_LOG_BYTES: usize = 256 << 20;

pub fn run() -> anyhow::Result<()> {
    let (writer, tracing_guard) =
        log_writer::LogWriter::start(::std::io::stdout(), QUEUED_LOG_BYTES)?;
    #[expect(
        clippy::unused_result_ok,
        reason = "fails only when a logger is already installed"
    )]
    tracing_log::LogTracer::init().ok();
    #[expect(
        clippy::unused_result_ok,
        reason = "fails only when a subscriber is already installed"
    )]
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_target(true)
                .compact(),
        )
        .with(tracing_subscriber::EnvFilter::from_env("DEBUG_LEVEL"))
        .try_init()
        .ok();

    tracing::info!("Starting ksbh...");

    let config = ksbh_core::configuration::Configuration::load()?;

    ::std::fs::create_dir_all(&config.modules.modules_directory)?;
    ::std::fs::create_dir_all(&config.static_files.path)?;

    #[cfg(feature = "profiling-pyroscope")]
    let _agent = profiling::create_pyroscope_agent(&config);
    #[cfg(not(feature = "profiling-pyroscope"))]
    if config.observability.pyroscope.is_some() {
        tracing::warn!(
            "observability.pyroscope is set, but this build has no profiling-pyroscope feature: no profiles are sent"
        );
    }

    let _ = &*ksbh_core::metrics::prom::HTTP_REQUESTS_TOTAL;
    let _ = &*ksbh_core::metrics::prom::HTTP_RESPONSE_TIME_SECONDS;
    let _ = &*ksbh_core::metrics::prom::MODULE_EXEC_TIME_SECONDS;
    let _ = &*ksbh_core::metrics::prom::PROXY_ERRORS_TOTAL;
    let _ = &*ksbh_core::metrics::prom::STAGE_DURATION_SECONDS;

    server::run(config, tracing_guard)
}
