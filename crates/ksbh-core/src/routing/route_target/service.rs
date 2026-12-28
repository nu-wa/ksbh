use ::std::{
    any::Any,
    collections::{BTreeSet, HashMap},
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use arc_swap::ArcSwapOption;
use openssl::x509::X509;
use pingora::lb::{LoadBalancer, health_check::TcpHealthCheck, selection::RoundRobin};
use pingora_core::protocols::tls::{HandshakeCompleteHook, TlsRef};
use tokio::time::{Duration, Instant};

use super::{ServiceDefinition, ServiceEndpoint, SubjectAltName};

enum BackendHealth {
    Up { consecutive_failures: u8 },
    Down { consecutive_successes: u8 },
}

pub struct ServiceTarget {
    pub(crate) definition: ServiceDefinition,
    /// `definition.tls.ca`, parsed.
    pub(crate) ca: Option<Arc<Box<[X509]>>>,
    /// Checks `definition.tls.subject_alt_names` once a TLS handshake is done, and leaves
    /// `SubjectAltNameMatched` on the connection when one is found.
    pub(crate) san_check: Option<HandshakeCompleteHook>,
    /// Keeps connections apart in Pingora's pool, which only tells some TLS settings apart.
    pub(crate) pool_key: u64,
    lb: ArcSwapOption<LoadBalancer<RoundRobin>>,
    /// When the backend's name was last looked up.
    looked_up: Mutex<Instant>,
    /// Only backends that have failed recently. One that is not in here is up.
    backend_health: Mutex<HashMap<pingora::lb::Backend, BackendHealth>>,
    /// The size of `backend_health`, so requests take no lock while every backend is fine.
    troubled: AtomicUsize,
}

/// Left on a TLS connection whose certificate holds one of the wanted subject alt names.
pub(crate) struct SubjectAltNameMatched;

impl Default for BackendHealth {
    fn default() -> Self {
        Self::Up {
            consecutive_failures: 0,
        }
    }
}

impl ServiceTarget {
    pub fn new(definition: ServiceDefinition) -> Self {
        let ca = definition
            .tls
            .as_ref()
            .and_then(|tls| tls.ca.as_deref())
            .and_then(|pem| X509::stack_from_pem(pem.as_bytes()).ok())
            .map(|certificates| Arc::new(certificates.into_boxed_slice()));
        let wanted = definition
            .tls
            .as_ref()
            .map(|tls| tls.subject_alt_names.clone())
            .unwrap_or_default();
        let san_check = (!wanted.is_empty()).then(|| {
            let hook: HandshakeCompleteHook = Arc::new(move |ssl: &TlsRef| {
                let names = ssl.peer_certificate()?.subject_alt_names()?;
                let matched = names.iter().any(|name| {
                    wanted.iter().any(|want| match want {
                        SubjectAltName::Uri(want) => name.uri() == Some(want.as_str()),
                        SubjectAltName::Dns(want) => name.dnsname().is_some_and(|dns| {
                            let dns = dns.to_ascii_lowercase();
                            // A wildcard covers exactly one leftmost label.
                            dns == *want
                                || dns.strip_prefix("*.").is_some_and(|suffix| {
                                    want.split_once('.').is_some_and(|(label, rest)| {
                                        !label.is_empty() && rest == suffix
                                    })
                                })
                        }),
                    })
                });
                matched.then(|| Arc::new(SubjectAltNameMatched) as Arc<dyn Any + Send + Sync>)
            });
            hook
        });
        let mut hasher = DefaultHasher::new();
        definition.hash(&mut hasher);
        let pool_key = hasher.finish();
        let lb = definition.endpoint.as_ref().and_then(|endpoint| {
            let address = format!("{}:{}", endpoint.host, endpoint.port);
            Self::balancer(&definition, ca.as_ref(), endpoint, &[address])
        });

        Self {
            definition,
            ca,
            san_check,
            pool_key,
            lb: ArcSwapOption::from_pointee(lb),
            looked_up: Mutex::new(Instant::now()),
            backend_health: Mutex::new(HashMap::new()),
            troubled: AtomicUsize::new(0),
        }
    }

    fn balancer(
        definition: &ServiceDefinition,
        ca: Option<&Arc<Box<[X509]>>>,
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
            // Subject alt names are checked on requests only.
            hc.peer_template.options.verify_hostname =
                tls.verify_certificate && tls.subject_alt_names.is_empty();
            hc.peer_template.options.alternative_cn = tls.alternative_name.clone();
            hc.peer_template.options.ca = ca.cloned();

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
                self.lb.store(
                    Self::balancer(&self.definition, self.ca.as_ref(), endpoint, &addresses)
                        .map(Arc::new),
                );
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
                // A label over 63 bytes is never a name, so no resolver can answer for it. A
                // wildcard DNS suffix on the runner answers for `missing.invalid`.
                host: "x".repeat(64),
                port: 80,
            }),
            tls: None,
            http2: false,
            invalid: false,
            filters: Default::default(),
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
            invalid: false,
            filters: Default::default(),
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
