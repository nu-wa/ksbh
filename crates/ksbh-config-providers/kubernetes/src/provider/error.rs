/// Transient failures. The controller retries these after `retry_interval`.
/// Structural problems with an Ingress are logged and do not use this type.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ReconcileError {
    #[error("Kubernetes API request failed: {0}")]
    Kubernetes(#[from] kube::Error),
    #[error("runtime update failed: {0}")]
    Runtime(#[from] ksbh_core::runtime::RuntimeStateError),
}
