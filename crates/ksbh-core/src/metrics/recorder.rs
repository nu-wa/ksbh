//! Logs and counts finished requests on a thread of its own, so a worker only hands over the
//! facts. Nothing is dropped: a full queue makes the sender wait, and shutdown writes out what is
//! queued.

use ::std::{
    io,
    sync::mpsc::{self, Receiver, SyncSender},
    thread::{self, JoinHandle},
    time::Duration,
};

use super::RequestMetric;

/// Finished requests that may wait for the recorder before workers wait for it.
const QUEUED_REQUESTS: usize = 1 << 14;

/// How long the recorder lets requests pile up before it works through them. Waking for every
/// request costs more CPU than recording it.
const BATCH_INTERVAL: Duration = Duration::from_millis(5);

enum Message {
    Request(Box<Request>),
    Shutdown,
}

/// What the recorder needs to log and count one request.
pub struct Request {
    pub metric: RequestMetric,
    pub host: String,
    pub path: String,
    pub user_agent: String,
    pub pingora_error: Option<String>,
}

#[derive(Clone)]
pub struct Recorder {
    sender: SyncSender<Message>,
}

/// Records every queued request when dropped. Keep it alive until the proxy is done.
pub struct RecorderGuard {
    sender: SyncSender<Message>,
    worker: Option<JoinHandle<()>>,
}

impl Recorder {
    pub fn start() -> io::Result<(Self, RecorderGuard)> {
        let (sender, receiver) = mpsc::sync_channel(QUEUED_REQUESTS);
        let worker = thread::Builder::new()
            .name("ksbh-recorder".to_string())
            .spawn(move || run(&receiver))?;
        let guard = RecorderGuard {
            sender: sender.clone(),
            worker: Some(worker),
        };
        Ok((Self { sender }, guard))
    }

    pub fn record(&self, request: Request) {
        if self
            .sender
            .send(Message::Request(Box::new(request)))
            .is_err()
        {
            tracing::debug!("a request finished after the recorder stopped");
        }
    }
}

impl ::std::ops::Drop for RecorderGuard {
    fn drop(&mut self) {
        if self.sender.send(Message::Shutdown).is_err() {
            tracing::debug!("the recorder had already stopped");
        }
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("the request recorder panicked");
        }
    }
}

fn run(receiver: &Receiver<Message>) {
    // Waits for a request, so an idle proxy never wakes this thread.
    while let Ok(first) = receiver.recv() {
        thread::sleep(BATCH_INTERVAL);
        let mut next = Some(first);
        while let Some(message) = next.take().or_else(|| receiver.try_recv().ok()) {
            match message {
                Message::Request(request) => report(*request),
                Message::Shutdown => return,
            }
        }
    }
}

fn report(request: Request) {
    let Request {
        metric,
        host,
        path,
        user_agent,
        pingora_error,
    } = request;
    let method = metric
        .method
        .as_ref()
        .map_or("UNKNOWN", http::Method::as_str);
    let status = metric.status.map_or(0, |status| status.as_u16());
    let duration_ms = metric.duration.as_secs_f64() * 1000.0;
    let target = metric.target.as_str();
    let outcome = metric.outcome_label();
    let client_ip = metric.client_ip.map(tracing::field::display);

    if tracing::enabled!(tracing::Level::DEBUG) {
        tracing::debug!(target: "ksbh_core::proxy::service::logging", request_id = %metric.req_id, method, host, path, user_agent, status, target, outcome, duration_ms, client_ip, modules = ?metric.modules, pingora_error = ?pingora_error, "request completed");
    } else {
        tracing::info!(target: "ksbh_core::proxy::service::logging", request_id = %metric.req_id, method, host, path, user_agent, status, target, outcome, duration_ms, client_ip, "request completed");
    }

    metric.observe_prometheus();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{RequestTarget, prom};

    #[test]
    fn every_recorded_request_is_counted_before_shutdown_returns() {
        let counter = |status: &str| {
            prom::HTTP_REQUESTS_TOTAL
                .as_ref()
                .map(|requests| {
                    requests
                        .with_label_values(&["GET", status, "service", "client_error"])
                        .get()
                })
                .unwrap_or_default()
        };
        let before = counter("418");
        let Ok((recorder, guard)) = Recorder::start() else {
            panic!("the recorder thread should start");
        };
        for _ in 0..1000 {
            recorder.record(Request {
                metric: RequestMetric {
                    req_id: uuid::Uuid::nil(),
                    duration: ::std::time::Duration::from_millis(1),
                    status: Some(http::StatusCode::IM_A_TEAPOT),
                    method: Some(http::Method::GET),
                    client_ip: None,
                    target: RequestTarget::Service,
                    modules: Vec::new(),
                    error: None,
                },
                host: "recorder.test".to_string(),
                user_agent: String::new(),
                path: "/".to_string(),
                pingora_error: None,
            });
        }
        drop(guard);
        assert!(counter("418") - before >= 1000.0);
    }
}
