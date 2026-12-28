mod applied;
mod backend;
mod tls;

pub(super) use applied::{Applied, ObjectKey, publish, withdraw};
pub(super) use backend::service_target;
pub(super) use tls::certificate_material;

/// Lowercases a host and removes one trailing dot.
pub(super) fn normalize_host(host: &str) -> String {
    let lowered = host.to_ascii_lowercase();
    lowered
        .strip_suffix('.')
        .unwrap_or(lowered.as_str())
        .to_string()
}
