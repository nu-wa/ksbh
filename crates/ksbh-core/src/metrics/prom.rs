use ::std::sync::LazyLock;

pub static HTTP_REQUESTS_TOTAL: LazyLock<Option<prometheus::CounterVec>> = LazyLock::new(|| {
    prometheus::register_counter_vec!(
        prometheus::opts!(
            "ksbh_http_requests_total",
            "Total number of completed HTTP requests"
        ),
        &["method", "status", "target", "outcome"]
    )
    .inspect_err(|error| tracing::error!(%error, "failed to register HTTP request counter"))
    .ok()
});

pub static HTTP_RESPONSE_TIME_SECONDS: LazyLock<Option<prometheus::HistogramVec>> =
    LazyLock::new(|| {
        prometheus::register_histogram_vec!(
            "ksbh_http_response_time_seconds",
            "Completed HTTP request duration in seconds",
            &["method", "target", "outcome"],
            vec![
                0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0
            ]
        )
        .inspect_err(
            |error| tracing::error!(%error, "failed to register HTTP request duration histogram"),
        )
        .ok()
    });

pub static MODULE_EXEC_TIME_SECONDS: LazyLock<Option<prometheus::HistogramVec>> =
    LazyLock::new(|| {
        prometheus::register_histogram_vec!(
            "ksbh_module_exec_time_seconds",
            "Module execution duration in seconds",
            &["module_name", "mod_type", "event", "scope", "outcome"],
            vec![0.0001, 0.0005, 0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1.0, 5.0]
        )
        .inspect_err(
            |error| tracing::error!(%error, "failed to register module execution histogram"),
        )
        .ok()
    });

pub static PROXY_ERRORS_TOTAL: LazyLock<Option<prometheus::CounterVec>> = LazyLock::new(|| {
    prometheus::register_counter_vec!(
        prometheus::opts!(
            "ksbh_proxy_errors_total",
            "Total number of proxy errors by source"
        ),
        &["source"]
    )
    .inspect_err(|error| tracing::error!(%error, "failed to register proxy error counter"))
    .ok()
});

pub static STAGE_DURATION_SECONDS: LazyLock<Option<prometheus::HistogramVec>> =
    LazyLock::new(|| {
        prometheus::register_histogram_vec!(
            "ksbh_stage_duration_seconds",
            "Wall-clock duration of each proxy stage in seconds",
            &["stage"],
            vec![
                0.0001, 0.0005, 0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5
            ]
        )
        .inspect_err(
            |error| tracing::error!(%error, "failed to register proxy stage duration histogram"),
        )
        .ok()
    });
