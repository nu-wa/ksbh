use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use pingora::lb::Backend;
use std::net::SocketAddr;

use super::health::{AtomicHealthState, HealthState};

/// ksbh-side persistent representation of an upstream peer.
///
/// `Endpoint` is a thin `Arc` wrapper around `EndpointInner`. Clones share
/// state. The `From<&Endpoint> for Backend` impl stashes an `Arc<EndpointInner>`
/// in `Backend.ext`, giving `Pool::select`'s `accept_fn` type-safe access to
/// the same atomic state without any parallel map.
#[derive(Debug)]
pub struct Endpoint {
    inner: Arc<EndpointInner>,
}

#[derive(Debug)]
pub(super) struct EndpointInner {
    addr: SocketAddr,
    weight: u16,
    max_fails: u32,
    fail_timeout: Duration,
    fall_count: AtomicU32,
    rise_count: AtomicU32,
    last_failure_ms: AtomicU64,
    pub(super) state: AtomicHealthState,
}

impl Clone for Endpoint {
    fn clone(&self) -> Self { Self { inner: Arc::clone(&self.inner) } }
}

impl Endpoint {
    pub fn new(addr: SocketAddr, weight: u16) -> Self {
        Self::with_limits(addr, weight, 1, Duration::from_secs(10))
    }

    pub fn with_limits(
        addr: SocketAddr,
        weight: u16,
        max_fails: u32,
        fail_timeout: Duration,
    ) -> Self {
        Self {
            inner: Arc::new(EndpointInner {
                addr,
                weight,
                max_fails,
                fail_timeout,
                fall_count: AtomicU32::new(0),
                rise_count: AtomicU32::new(0),
                last_failure_ms: AtomicU64::new(0),
                state: AtomicHealthState::default(),
            }),
        }
    }

    pub fn addr(&self) -> SocketAddr { self.inner.addr }
    pub fn weight(&self) -> u16 { self.inner.weight }

    pub fn healthy(&self) -> bool { self.inner.state.load().is_acceptable() }

    pub fn record_success(&self) {
        let count = self.inner.rise_count.fetch_add(1, Ordering::AcqRel) + 1;
        let current = self.inner.state.load();
        match current {
            HealthState::Healthy => {
                self.inner.rise_count.store(0, Ordering::Release);
            }
            HealthState::Suspect => {
                if count >= 2 {
                    self.inner.fall_count.store(0, Ordering::Release);
                    self.inner.state.store(HealthState::Healthy);
                }
            }
            HealthState::Unhealthy => {
                self.inner.state.store(HealthState::Suspect);
            }
        }
    }

    pub fn record_failure(&self, now_ms: u64) {
        let last_ms = self.inner.last_failure_ms.load(Ordering::Acquire);
        let window_ms = self.inner.fail_timeout.as_millis() as u64;
        match self.inner.state.load() {
            HealthState::Healthy => {
                self.inner.last_failure_ms.store(now_ms, Ordering::Release);
                self.inner.fall_count.store(1, Ordering::Release);
                self.inner.rise_count.store(0, Ordering::Release);
                self.inner.state.store(HealthState::Suspect);
            }
            HealthState::Suspect => {
                if now_ms.saturating_sub(last_ms) > window_ms {
                    self.inner.last_failure_ms.store(now_ms, Ordering::Release);
                    self.inner.fall_count.store(1, Ordering::Release);
                } else {
                    let count = self.inner.fall_count.fetch_add(1, Ordering::AcqRel) + 1;
                    if count >= self.inner.max_fails {
                        self.inner.state.store(HealthState::Unhealthy);
                    }
                }
            }
            HealthState::Unhealthy => {}
        }
    }
}

impl From<&Endpoint> for Backend {
    fn from(ep: &Endpoint) -> Backend {
        let mut b = Backend::new_with_weight(
            &ep.inner.addr.to_string(),
            ep.inner.weight as usize,
        )
        .expect("SocketAddr::to_string is always parseable as &str");
        b.ext.insert(Arc::clone(&ep.inner));
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};

    fn ep() -> Endpoint {
        Endpoint::new(SocketAddr::from((Ipv4Addr::LOCALHOST, 8080)), 1)
    }

    #[test]
    fn new_is_healthy() {
        assert!(ep().healthy());
    }

    #[test]
    fn single_failure_demotes_to_suspect() {
        let e = ep();
        e.record_failure(1_000);
        assert!(e.healthy());
        assert_eq!(e.inner.state.load(), HealthState::Suspect);
    }

    #[test]
    fn max_fails_within_window_promotes_to_unhealthy() {
        let e = ep();
        e.record_failure(1_000);
        e.record_failure(1_500);
        assert_eq!(e.inner.state.load(), HealthState::Unhealthy);
        assert!(!e.healthy());
    }

    #[test]
    fn failure_outside_window_resets_count() {
        let e = ep();
        e.record_failure(1_000);
        e.record_failure(12_000);
        assert_eq!(e.inner.state.load(), HealthState::Suspect);
        assert_eq!(e.inner.fall_count.load(Ordering::Acquire), 1);
    }

    #[test]
    fn two_successes_after_suspect_promote_to_healthy() {
        let e = ep();
        e.record_failure(1_000);
        e.record_success();
        assert_eq!(e.inner.state.load(), HealthState::Suspect);
        e.record_success();
        assert_eq!(e.inner.state.load(), HealthState::Healthy);
    }

    #[test]
    fn success_after_unhealthy_demotes_to_suspect_then_healthy() {
        let e = ep();
        e.record_failure(1_000);
        e.record_failure(1_500);
        e.record_success();
        assert_eq!(e.inner.state.load(), HealthState::Suspect);
        e.record_success();
        assert_eq!(e.inner.state.load(), HealthState::Healthy);
    }

    #[test]
    fn clones_share_state() {
        let e1 = ep();
        let e2 = e1.clone();
        e1.record_failure(1_000);
        assert_eq!(e2.inner.state.load(), HealthState::Suspect);
    }

    #[test]
    fn backend_conversion_stashes_endpoint_inner() {
        let e = ep();
        let b: Backend = (&e).into();
        let inner = b.ext.get::<Arc<EndpointInner>>().expect("ext carries Arc<EndpointInner>");
        assert_eq!(inner.addr, e.addr());
    }
}