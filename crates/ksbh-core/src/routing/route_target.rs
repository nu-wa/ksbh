use ::std::{
    collections::{BTreeSet, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use arc_swap::ArcSwapOption;
use pingora::lb::{LoadBalancer, health_check::TcpHealthCheck, selection::RoundRobin};
use tokio::time::{Duration, Instant};

use super::RoutingError;

/// Represents provider configuration.
/// `host` will get resolved by pingora.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum RouteTargetDefinition {
    Service(ServiceDefinition),
    Static { list_directory: Option<bool> },
}

#[derive(Clone)]
pub enum RouteTarget {
    Service(Arc<ServiceTarget>),
    Static { list_directory: Option<bool> },
}

enum BackendHealth {
    Up { consecutive_failures: u8 },
    Down { consecutive_successes: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ServiceDefinition {
    pub endpoint: Option<ServiceEndpoint>,
    pub tls: Option<UpstreamTls>,
    /// The backend is spoken to in HTTP/2: h2c, or h2 over TLS when `tls` is set.
    pub http2: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ServiceEndpoint {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct UpstreamTls {
    pub sni: Option<String>,
    pub verify_certificate: bool,
    pub alternative_name: Option<String>,
}

pub struct ServiceTarget {
    pub(crate) definition: ServiceDefinition,
    lb: ArcSwapOption<LoadBalancer<RoundRobin>>,
    /// When the backend's name was last looked up.
    looked_up: Mutex<Instant>,
    /// Only backends that have failed recently. One that is not in here is up.
    backend_health: Mutex<HashMap<pingora::lb::Backend, BackendHealth>>,
    /// The size of `backend_health`, so requests take no lock while every backend is fine.
    troubled: AtomicUsize,
}

impl Default for BackendHealth {
    fn default() -> Self {
        Self::Up {
            consecutive_failures: 0,
        }
    }
}

impl ::std::fmt::Debug for RouteTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "RouteTarget: {}",
            match self {
                Self::Static { .. } => "static".to_string(),
                Self::Service(service) => match &service.definition.endpoint {
                    Some(endpoint) => format!("{}:{}", endpoint.host, endpoint.port),
                    None => "unavailable service".to_string(),
                },
            }
        )
    }
}

impl ServiceTarget {
    pub fn new(definition: ServiceDefinition) -> Self {
        let lb = definition.endpoint.as_ref().and_then(|endpoint| {
            let address = format!("{}:{}", endpoint.host, endpoint.port);
            Self::balancer(&definition, endpoint, &[address])
        });

        Self {
            definition,
            lb: ArcSwapOption::from_pointee(lb),
            looked_up: Mutex::new(Instant::now()),
            backend_health: Mutex::new(HashMap::new()),
            troubled: AtomicUsize::new(0),
        }
    }

    fn balancer(
        definition: &ServiceDefinition,
        endpoint: &ServiceEndpoint,
        addresses: &[String],
    ) -> Option<LoadBalancer<RoundRobin>> {
        let mut lb = match LoadBalancer::try_from_iter(addresses) {
            Ok(lb) => lb,
            Err(e) => {
                tracing::warn!(
                    ?e,
                    "failed to create load balancer for {}:{}",
                    endpoint.host,
                    endpoint.port
                );
                return None;
            }
        };
        let mut health_check: Box<TcpHealthCheck> = if let Some(tls) = &definition.tls {
            let address = tls.sni.as_ref().unwrap_or(&endpoint.host);
            let mut hc = TcpHealthCheck::new_tls(address);

            hc.peer_template.options.verify_cert = tls.verify_certificate;
            hc.peer_template.options.verify_hostname = tls.verify_certificate;
            hc.peer_template.options.alternative_cn = tls.alternative_name.clone();

            hc
        } else {
            TcpHealthCheck::new()
        };
        health_check.consecutive_success = 1;
        health_check.consecutive_failure = 1;
        lb.set_health_check(health_check);

        Some(lb)
    }

    pub fn select_backend(&self) -> Option<pingora::lb::Backend> {
        let lb = self.lb.load_full()?;
        let backend_count = lb.backends().get_backend().len();

        lb.select_with(b"", backend_count, |backend, _pingora_healthy| {
            self.is_healthy(backend)
        })
    }

    /// Probes the backends if any has failed recently. This is the only way a backend that is
    /// down comes back, since no requests are sent to it.
    ///
    /// Also looks the backend's name up again, so that a changed address is followed and a name
    /// that did not resolve is not given up on.
    pub async fn check_health(&self) {
        let due = {
            let mut looked_up = self
                .looked_up
                .lock()
                .unwrap_or_else(|poisonned| poisonned.into_inner());
            let due = self.lb.load().is_none() || looked_up.elapsed() >= Duration::from_secs(10);
            if due {
                *looked_up = Instant::now();
            }
            due
        };
        if due
            && let Some(endpoint) = self.definition.endpoint.as_ref()
            && endpoint.host.parse::<::std::net::IpAddr>().is_err()
            // A failed lookup keeps the addresses that are already known.
            && let Ok(found) = tokio::net::lookup_host((endpoint.host.as_str(), endpoint.port)).await
        {
            let found: BTreeSet<String> = found.map(|address| address.to_string()).collect();
            let known: BTreeSet<String> =
                self.lb.load().as_ref().map_or_else(BTreeSet::new, |lb| {
                    let backends = lb.backends().get_backend();
                    backends
                        .iter()
                        .map(|backend| backend.addr.to_string())
                        .collect()
                });
            if !found.is_empty() && found != known {
                let addresses: Vec<String> = found.into_iter().collect();
                self.lb
                    .store(Self::balancer(&self.definition, endpoint, &addresses).map(Arc::new));
                let mut health = self
                    .backend_health
                    .lock()
                    .unwrap_or_else(|poisonned| poisonned.into_inner());
                health.clear();
                self.troubled.store(0, Ordering::Release);
            }
        }

        if self.troubled.load(Ordering::Acquire) == 0 {
            return;
        }
        if let Some(lb) = self.lb.load_full() {
            lb.backends().run_health_check(false).await;

            for backend in lb.backends().get_backend().iter() {
                if lb.backends().ready(backend) {
                    self.observe_success(backend);
                } else {
                    self.observe_failure(backend);
                }
            }
        }
    }

    pub(crate) fn matches_definition(&self, definition: &ServiceDefinition) -> bool {
        &self.definition == definition
    }

    pub(crate) fn observe_failure(&self, backend: &pingora::lb::Backend) {
        let mut backends = self
            .backend_health
            .lock()
            .unwrap_or_else(|poisonned| poisonned.into_inner());

        let state = backends.entry(backend.clone()).or_default();

        *state = match *state {
            BackendHealth::Up {
                consecutive_failures,
            } => {
                let failures = consecutive_failures.saturating_add(1);

                if failures >= 3 {
                    BackendHealth::Down {
                        consecutive_successes: 0,
                    }
                } else {
                    BackendHealth::Up {
                        consecutive_failures: failures,
                    }
                }
            }
            BackendHealth::Down { .. } => BackendHealth::Down {
                consecutive_successes: 0,
            },
        };
        self.troubled.store(backends.len(), Ordering::Release);
    }

    pub(crate) fn observe_success(&self, backend: &pingora::lb::Backend) {
        if self.troubled.load(Ordering::Acquire) == 0 {
            return;
        }
        let mut backends = self
            .backend_health
            .lock()
            .unwrap_or_else(|poisonned| poisonned.into_inner());

        let Some(state) = backends.get_mut(backend) else {
            return;
        };

        match *state {
            BackendHealth::Down {
                consecutive_successes: 0,
            } => {
                *state = BackendHealth::Down {
                    consecutive_successes: 1,
                };
            }
            // Up again, either from a few failures or from a second success while down.
            BackendHealth::Up { .. } | BackendHealth::Down { .. } => {
                backends.remove(backend);
            }
        }
        self.troubled.store(backends.len(), Ordering::Release);
    }

    fn is_healthy(&self, backend: &pingora::lb::Backend) -> bool {
        if self.troubled.load(Ordering::Acquire) == 0 {
            return true;
        }
        let backends = self
            .backend_health
            .lock()
            .unwrap_or_else(|poisonned| poisonned.into_inner());

        !matches!(backends.get(backend), Some(BackendHealth::Down { .. }))
    }
}

impl RouteTargetDefinition {
    pub(crate) fn normalize(self) -> Result<Self, RoutingError> {
        match self {
            Self::Static { list_directory } => Ok(RouteTargetDefinition::Static { list_directory }),
            Self::Service(mut def) => {
                if let Some(endpoint) = def.endpoint.as_mut() {
                    if endpoint.host.is_empty() {
                        return Err(RoutingError::InvalidDefinition(
                            "upstream.host cannot be empty".to_string(),
                        ));
                    }

                    endpoint.host = endpoint.host.to_ascii_lowercase();

                    if endpoint.port == 0 {
                        return Err(RoutingError::InvalidDefinition(
                            "upstream.port cannot be zero".to_string(),
                        ));
                    }
                }

                if let Some(tls) = &def.tls {
                    if let Some(sni) = &tls.sni
                        && sni.is_empty()
                    {
                        return Err(RoutingError::InvalidDefinition(
                            "upstream.tls.sni cannot be empty".to_string(),
                        ));
                    }

                    if let Some(an) = &tls.alternative_name
                        && an.is_empty()
                    {
                        return Err(RoutingError::InvalidDefinition(
                            "upstream.tls.alternative_name cannot be empty".to_string(),
                        ));
                    }
                }

                Ok(Self::Service(def))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::panic_in_result_fn,
        reason = "tests return Result for setup and assert on behavior"
    )]

    #[tokio::test]
    async fn a_name_that_did_not_resolve_is_looked_up_again() {
        let mut target = super::ServiceTarget::new(super::ServiceDefinition {
            endpoint: Some(super::ServiceEndpoint {
                host: "missing.invalid".to_string(),
                port: 80,
            }),
            tls: None,
            http2: false,
        });
        assert!(target.select_backend().is_none());

        // Stands for the name starting to resolve.
        if let Some(endpoint) = target.definition.endpoint.as_mut() {
            endpoint.host = "localhost".to_string();
        }
        target.check_health().await;

        assert!(target.select_backend().is_some());
    }

    #[test]
    fn a_backend_goes_down_after_three_failures_and_up_after_two_successes()
    -> Result<(), Box<dyn ::std::error::Error>> {
        let target = super::ServiceTarget::new(super::ServiceDefinition {
            endpoint: None,
            tls: None,
            http2: false,
        });
        let backend = pingora::lb::Backend::new("127.0.0.1:1")?;

        target.observe_failure(&backend);
        target.observe_failure(&backend);
        assert!(target.is_healthy(&backend));
        target.observe_success(&backend);
        target.observe_failure(&backend);
        target.observe_failure(&backend);
        assert!(target.is_healthy(&backend), "a success resets the failures");
        target.observe_failure(&backend);
        assert!(!target.is_healthy(&backend));

        target.observe_success(&backend);
        assert!(!target.is_healthy(&backend));
        target.observe_failure(&backend);
        target.observe_success(&backend);
        assert!(
            !target.is_healthy(&backend),
            "a failure resets the successes"
        );
        target.observe_success(&backend);
        assert!(target.is_healthy(&backend));
        Ok(())
    }
}
