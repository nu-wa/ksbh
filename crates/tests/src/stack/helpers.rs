use ::std::path::PathBuf;

use super::E2eConfig;
use uuid::Uuid;

pub(super) fn env_or(key: &str, default: &str) -> String {
    ::std::env::var(key).unwrap_or_else(|_| default.to_string())
}

pub(super) fn env_flag(key: &str) -> bool {
    ::std::env::var(key)
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// Pick the per-instance namespace. In the default mode this is
/// `<base>-<uuid-v4>`; in shared mode it equals the base verbatim.
pub(super) fn resolve_namespace(_stack_name: &str, cfg: &E2eConfig) -> String {
    let shared_via_flag = env_flag("KSBH_E2E_NAMESPACE_SHARED");
    let shared_via_name = cfg.namespace == "ksbh-shared";
    if shared_via_flag || shared_via_name {
        return cfg.namespace.clone();
    }
    format!("{}-{}", cfg.namespace, Uuid::new_v4())
}

pub(super) fn stacks_dir() -> PathBuf {
    repo_root().join("tests").join("kind").join("stacks")
}

pub(super) fn repo_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .map(PathBuf::from)
        .unwrap_or(manifest_dir)
}
