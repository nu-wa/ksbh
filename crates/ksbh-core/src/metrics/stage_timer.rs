use ::std::sync::LazyLock;

/// The histogram of each stage, looked up once. Resolving a label on every request costs a hash
/// and a lock that all worker threads share.
static HISTOGRAMS: LazyLock<Vec<(&str, prometheus::Histogram)>> = LazyLock::new(|| {
    let Some(stages) = &*crate::metrics::prom::STAGE_DURATION_SECONDS else {
        return Vec::new();
    };

    [
        "early_request_filter",
        "request_filter",
        "upstream_peer",
        "upstream_request_filter",
        "response_filter",
        "logging",
        "fail_to_proxy",
    ]
    .into_iter()
    .map(|name| (name, stages.with_label_values(&[name])))
    .collect()
});

pub struct StageTimer {
    name: &'static str,
    start: tokio::time::Instant,
    request_id: uuid::Uuid,
}

impl StageTimer {
    pub fn new(name: &'static str, request_id: uuid::Uuid) -> Self {
        Self {
            name,
            start: tokio::time::Instant::now(),
            request_id,
        }
    }
}

impl ::std::ops::Drop for StageTimer {
    fn drop(&mut self) {
        let dur = self.start.elapsed();

        if let Some((_, histogram)) = HISTOGRAMS.iter().find(|(name, _)| *name == self.name) {
            histogram.observe(dur.as_secs_f64());
        }

        tracing::debug!(
            request_id = %self.request_id,
            stage = self.name,
            duration_ms = dur.as_secs_f64() * 1000.0,
            "proxy stage completed",
        );
    }
}
