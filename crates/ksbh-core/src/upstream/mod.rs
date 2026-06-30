//! KSBH upstream pool: ksbh-native endpoint state backed by pingora's
//! load-balancing primitives. See module docs in `pool.rs` for the integration
//! shape; see ADR-0004 for the architectural rationale.

pub mod discovery;
pub mod endpoint;
pub mod health;
pub mod pool;

pub use endpoint::Endpoint;
pub use health::HealthState;
pub use pool::Pool;