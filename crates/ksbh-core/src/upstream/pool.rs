use std::sync::Arc;

use pingora::lb::{
    Backend, Backends, LoadBalancer,
    discovery::Static,
    selection::RoundRobin,
};
use std::net::SocketAddr;

use super::endpoint::{Endpoint, EndpointInner};
use super::health::HealthState;

/// ksbh-side upstream pool.
///
/// `Pool` wraps a `pingora::lb::LoadBalancer<RoundRobin>` and a
/// `pingora::lb::discovery::Static` discovery. The ksbh-side
/// accept/reject decision is made inside the `select_with` closure by reading
/// the atomic state on the `Arc<EndpointInner>` stashed in each `Backend.ext`.
///
/// One source of truth: `Arc<EndpointInner>`. No parallel map, no raw pointer,
/// no re-implemented hash.
pub struct Pool {
    lb: Arc<LoadBalancer<RoundRobin>>,
    endpoints: Vec<Endpoint>,
}

impl Pool {
    pub async fn new(endpoints: Vec<Endpoint>) -> Self {
        let backend_set: std::collections::BTreeSet<Backend> =
            endpoints.iter().map(|ep| Backend::from(ep)).collect();
        let discovery = Static::new(backend_set);
        let backends = Backends::new(discovery);
        let lb = LoadBalancer::from_backends(backends);
        // Run the initial discovery synchronously-with-await. `Static::discover`
        // returns immediately (no I/O), so `update()` resolves on the first poll.
        // Without this, `select()` returns `None` until the caller manually
        // calls `update()`. Mirrors `LoadBalancer::try_from_iter`'s priming.
        lb.update().await.expect("Static::discover never errors");
        Self {
            lb: Arc::new(lb),
            endpoints,
        }
    }

    pub fn endpoints(&self) -> &[Endpoint] { &self.endpoints }

    pub fn select(&self, key: &[u8]) -> Option<SocketAddr> {
        self.lb
            .select_with(key, 16, |backend, _pingora_ready| {
                backend
                    .ext
                    .get::<Arc<EndpointInner>>()
                    .map(|inner| HealthState::from_u8(inner.state.load_cell()).is_acceptable())
                    .unwrap_or(false)
            })
            .and_then(|b| b.addr.as_inet().copied())
    }

    pub async fn update(&self) -> Result<(), pingora_core::BError> {
        self.lb.update().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};

    fn ep(port: u16) -> Endpoint {
        Endpoint::new(SocketAddr::from((Ipv4Addr::LOCALHOST, port)), 1)
    }

    #[tokio::test]
    async fn round_robin_returns_all_backends_exactly_once() {
        let pool = Pool::new(vec![ep(8001), ep(8002), ep(8003), ep(8004)]).await;
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..4 {
            let addr = pool.select(b"k").expect("healthy peer available");
            seen.insert(addr.port());
        }
        assert_eq!(seen, [8001, 8002, 8003, 8004].iter().copied().collect());
    }

    #[tokio::test]
    async fn unhealthy_endpoint_is_rejected() {
        let pool = Pool::new(vec![ep(8001), ep(8002), ep(8003)]).await;
        pool.endpoints()[1].record_failure(1_000);
        pool.endpoints()[1].record_failure(1_500);
        for _ in 0..6 {
            let addr = pool.select(b"k").expect("at least one healthy peer");
            assert_ne!(addr.port(), 8002);
        }
    }

    #[tokio::test]
    async fn all_unhealthy_returns_none() {
        let pool = Pool::new(vec![ep(8001), ep(8002)]).await;
        pool.endpoints()[0].record_failure(1_000);
        pool.endpoints()[0].record_failure(1_500);
        pool.endpoints()[1].record_failure(1_000);
        pool.endpoints()[1].record_failure(1_500);
        assert!(pool.select(b"k").is_none());
    }

    #[tokio::test]
    async fn select_after_update_sees_same_set() {
        let pool = Pool::new(vec![ep(8001), ep(8002)]).await;
        pool.update().await.expect("static update does not error");
        let addr = pool.select(b"k").expect("at least one peer");
        assert!(addr.port() == 8001 || addr.port() == 8002);
    }

    #[tokio::test]
    async fn clones_of_endpoint_share_failure_state() {
        let pool = Pool::new(vec![ep(8001), ep(8002)]).await;
        let handle = pool.endpoints()[0].clone();
        handle.record_failure(1_000);
        handle.record_failure(1_500);
        for _ in 0..4 {
            let addr = pool.select(b"k").unwrap();
            assert_eq!(addr.port(), 8002);
        }
    }
}