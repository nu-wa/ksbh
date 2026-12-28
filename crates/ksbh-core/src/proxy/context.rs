use ::std::sync::Arc;

use crate::{
    metrics::ModuleMetric,
    routing::{MatchedRoute, ServiceTarget},
    runtime::RuntimeSnapshot,
};

use super::{in_flight::InFlightGuard, request::ProxyRequest};

#[derive(Clone)]
pub(crate) struct SelectedUpstream {
    pub backend: pingora::lb::Backend,
    pub service: Arc<ServiceTarget>,
}
pub struct ProxyContext {
    pub snapshot: Arc<RuntimeSnapshot>,
    pub req_start: tokio::time::Instant,
    pub req_id: uuid::Uuid,
    pub request: Option<ProxyRequest>,
    pub session_id: uuid::Uuid,
    /// False until the client presents `session_id` or a module stores something under it.
    pub session_may_be_stored: bool,
    /// False when the request carried a valid session cookie with most of its lifetime left.
    pub reissue_cookie: bool,
    pub matched_route: Option<Arc<MatchedRoute>>,
    /// Set when no route matched and `proxy.not_found` serves the request. The
    /// response status is then 404.
    pub(crate) not_found: bool,
    /// Set once the request was copied to the route's mirrors, so a retry does
    /// not copy it again.
    pub(crate) mirrored: bool,

    pub metrics: Vec<ModuleMetric>,
    pub(crate) selected_upstream: Option<SelectedUpstream>,
    /// The status of a response that was sent as a gRPC status instead. This is what happened to
    /// the request; the `200` on the wire is not.
    pub(crate) status_before_grpc: Option<http::StatusCode>,
    /// Held while the client still owes body bytes and has no response yet.
    pub(crate) open_body: Option<super::open_body::OpenBody>,
    /// Released when the context drops, so shutdown can wait for live requests.
    pub in_flight: InFlightGuard,
}

impl ProxyContext {
    pub fn new(snapshot: Arc<RuntimeSnapshot>, in_flight: InFlightGuard) -> Self {
        Self {
            req_start: tokio::time::Instant::now(),
            req_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            session_may_be_stored: false,
            reissue_cookie: true,
            matched_route: None,
            not_found: false,
            mirrored: false,
            request: None,
            metrics: Vec::new(),
            snapshot,
            selected_upstream: None,
            status_before_grpc: None,
            open_body: None,
            in_flight,
        }
    }
}

impl ::std::fmt::Debug for ProxyContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ProxyContext: req_id: {:?}, req_start: {:?}",
            self.req_id, self.req_start,
        )
    }
}
