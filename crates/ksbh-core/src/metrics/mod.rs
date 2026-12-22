//! Everything related to metrics

use ::std::{cell::RefCell, collections::HashMap, net::IpAddr, sync::Arc};

use tokio::time::Duration;

use http::{StatusCode, method::Method};

use ksbh_modules_runtime::prelude::ModuleEvent;

pub mod prom;
pub mod recorder;
pub mod stage_timer;

pub use recorder::Recorder;
pub use stage_timer::StageTimer;

use crate::routing::modules::{ConfiguredModule, ModuleScope};

type RequestLabels = (&'static str, Option<StatusCode>, &'static str, &'static str);
type RequestHandles = (
    Option<::prometheus::Counter>,
    Option<::prometheus::Histogram>,
);

::std::thread_local! {
    /// The counter and histogram of each label combination this thread has seen. Resolving labels
    /// takes a lock that all worker threads share.
    static REQUEST_HANDLES: RefCell<HashMap<RequestLabels, RequestHandles>> =
        RefCell::new(HashMap::new());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleOutcome {
    Continue,
    Respond,
    Error,
    Timeout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestTarget {
    Service,
    Static,
    Unmatched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestErrorSource {
    Upstream,
    Downstream,
    Internal,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct ModuleMetric {
    /// Shared with the module chain, so recording a call does not copy the name or type.
    pub module: Arc<ConfiguredModule>,
    pub event: ModuleEvent,
    pub exec_time: Duration,
    pub scope: ModuleScope,
    pub outcome: ModuleOutcome,
}

#[derive(Debug, Clone)]
pub struct RequestMetric {
    pub req_id: uuid::Uuid,
    pub duration: Duration,
    pub status: Option<StatusCode>,
    pub method: Option<Method>,
    pub client_ip: Option<IpAddr>,
    pub target: RequestTarget,
    pub modules: Vec<ModuleMetric>,
    pub error: Option<RequestErrorSource>,
}

impl RequestErrorSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Upstream => "upstream",
            Self::Downstream => "downstream",
            Self::Internal => "internal",
            Self::Unknown => "unknown",
        }
    }
}

impl RequestTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Static => "static",
            Self::Unmatched => "unmatched",
        }
    }
}

impl ModuleOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Respond => "respond",
            Self::Error => "error",
            Self::Timeout => "timeout",
        }
    }
}

impl RequestMetric {
    fn method_label(&self) -> &'static str {
        match self.method.as_ref().map(http::Method::as_str) {
            Some("GET") => "GET",
            Some("POST") => "POST",
            Some("PUT") => "PUT",
            Some("DELETE") => "DELETE",
            Some("HEAD") => "HEAD",
            Some("OPTIONS") => "OPTIONS",
            Some("CONNECT") => "CONNECT",
            Some("PATCH") => "PATCH",
            Some("TRACE") => "TRACE",
            Some(_) => "OTHER",
            None => "Unknown",
        }
    }

    pub fn outcome_label(&self) -> &'static str {
        if let Some(err_source) = self.error {
            return match err_source {
                RequestErrorSource::Upstream => "upstream_error",
                RequestErrorSource::Downstream => "downstream_error",
                RequestErrorSource::Internal => "internal_error",
                RequestErrorSource::Unknown => "unknown_error",
            };
        }

        match self.status {
            Some(status) if status.is_success() => "success",
            Some(status) if status.is_redirection() => "redirect",
            Some(status) if status.is_client_error() => "client_error",
            Some(status) if status.is_server_error() => "server_error",
            Some(_) => "other",
            None => "no_response",
        }
    }

    pub fn observe_prometheus(&self) {
        let labels = (
            self.method_label(),
            self.status,
            self.target.as_str(),
            self.outcome_label(),
        );
        REQUEST_HANDLES.with_borrow_mut(|handles| {
            let (requests, durations) = handles.entry(labels).or_insert_with(|| {
                let (method, status, target, outcome) = labels;
                let status = status.as_ref().map_or("none", StatusCode::as_str);
                (
                    prom::HTTP_REQUESTS_TOTAL
                        .as_ref()
                        .map(|vec| vec.with_label_values(&[method, status, target, outcome])),
                    prom::HTTP_RESPONSE_TIME_SECONDS
                        .as_ref()
                        .map(|vec| vec.with_label_values(&[method, target, outcome])),
                )
            });
            if let Some(requests) = requests {
                requests.inc();
            }
            if let Some(durations) = durations {
                durations.observe(self.duration.as_secs_f64());
            }
        });

        if let (Some(err_source), Some(errors)) = (self.error, &*prom::PROXY_ERRORS_TOTAL) {
            errors.with_label_values(&[err_source.as_str()]).inc();
        }

        for metric in &self.modules {
            let evt = match metric.event {
                ModuleEvent::BeforeRouting => "before_routing",
                ModuleEvent::MatchedRequest => "matched_request",
                ModuleEvent::OnResponse => "on_response",
            };

            let scope = match metric.scope {
                ModuleScope::Global => "global",
                ModuleScope::Route => "route",
            };

            let Some(exec_times) = &*prom::MODULE_EXEC_TIME_SECONDS else {
                break;
            };
            exec_times
                .with_label_values(&[
                    metric.module.name.as_str(),
                    metric.module.mod_type.as_str(),
                    evt,
                    scope,
                    metric.outcome.as_str(),
                ])
                .observe(metric.exec_time.as_secs_f64());
        }
    }
}
