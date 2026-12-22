use ::std::sync::Arc;

use pingora::{
    apps::http_app::{HttpServer, ServeHttp},
    protocols::http::ServerSession,
    services::listening::Service,
};
use prometheus::{Encoder, TextEncoder};

use crate::{ksbh_runtime::SharedCell, runtime_health::RuntimeHealth};

#[derive(Clone, Copy)]
enum Probe {
    Liveness,
    Readiness,
}

/// Serves `/metrics`, `/healthz`, and `/readyz` on the metrics listener.
pub struct MetricsApp {
    health: Arc<RuntimeHealth>,
    shared: SharedCell,
}

/// How long a readiness probe waits for Postgres before reporting it unavailable.
const PING_WAIT: ::std::time::Duration = ::std::time::Duration::from_millis(500);

impl MetricsApp {
    fn text_response(status: http::StatusCode, body: Vec<u8>) -> http::Response<Vec<u8>> {
        http::Response::builder()
            .status(status)
            .header(http::header::CONTENT_LENGTH, body.len())
            .body(body)
            .unwrap_or_else(|_| http::Response::new(Vec::new()))
    }

    fn metrics_response() -> http::Response<Vec<u8>> {
        let encoder = TextEncoder::new();
        let mut body = Vec::new();

        if let Err(error) = encoder.encode(&prometheus::gather(), &mut body) {
            tracing::error!("cannot encode metrics: {error}");
            return Self::text_response(http::StatusCode::INTERNAL_SERVER_ERROR, Vec::new());
        }

        http::Response::builder()
            .status(http::StatusCode::OK)
            .header(http::header::CONTENT_TYPE, encoder.format_type())
            .header(http::header::CONTENT_LENGTH, body.len())
            .body(body)
            .unwrap_or_else(|_| http::Response::new(Vec::new()))
    }

    async fn probe_response(&self, method: &http::Method, probe: Probe) -> http::Response<Vec<u8>> {
        if *method != http::Method::GET && *method != http::Method::HEAD {
            return Self::text_response(http::StatusCode::METHOD_NOT_ALLOWED, Vec::new());
        }

        // Only the body of the readiness answer says whether Postgres answers. The wait is short:
        // a probe that hangs on a silent server counts as failed.
        let storage_reachable = match (probe, self.shared.get()) {
            (Probe::Readiness, Some(shared)) => {
                tokio::time::timeout(PING_WAIT, shared.storage.ping())
                    .await
                    .unwrap_or(false)
            }
            _ => true,
        };
        let (ready, report) = self.health.report(storage_reachable);
        let status = match probe {
            Probe::Liveness => http::StatusCode::OK,
            Probe::Readiness if ready => http::StatusCode::OK,
            Probe::Readiness => http::StatusCode::SERVICE_UNAVAILABLE,
        };

        let Ok(body) = serde_json::to_vec(&report) else {
            return Self::text_response(http::StatusCode::INTERNAL_SERVER_ERROR, Vec::new());
        };
        let length = body.len();
        // HEAD carries the same headers as GET, without the body.
        let body = if *method == http::Method::HEAD {
            Vec::new()
        } else {
            body
        };

        http::Response::builder()
            .status(status)
            .header(http::header::CONTENT_TYPE, "application/json")
            .header(http::header::CACHE_CONTROL, "no-store")
            .header(http::header::CONTENT_LENGTH, length)
            .body(body)
            .unwrap_or_else(|_| http::Response::new(Vec::new()))
    }
}

#[async_trait::async_trait]
impl ServeHttp for MetricsApp {
    async fn response(&self, session: &mut ServerSession) -> http::Response<Vec<u8>> {
        let method = session.req_header().method.clone();

        match session.req_header().uri.path() {
            "/metrics" => Self::metrics_response(),
            "/healthz" => self.probe_response(&method, Probe::Liveness).await,
            "/readyz" => self.probe_response(&method, Probe::Readiness).await,
            _ => Self::text_response(http::StatusCode::NOT_FOUND, Vec::new()),
        }
    }
}

pub fn metrics_service(
    health: Arc<RuntimeHealth>,
    shared: SharedCell,
) -> Service<HttpServer<MetricsApp>> {
    Service::new(
        "metrics_service".to_string(),
        HttpServer::new_app(MetricsApp { health, shared }),
    )
}
