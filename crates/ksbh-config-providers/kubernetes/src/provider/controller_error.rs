#[derive(Debug, thiserror::Error)]
pub enum ControllerError {
    #[error("{0}")]
    KubeError(#[source] kube::Error),
    #[error("{0}")]
    InvalidIngress(::std::string::String),
    #[error(
        "cross-namespace secret_ref denied: module='{module}', secret='{secret_name}', \
         secret_namespace='{secret_namespace}', ksbh_namespace='{ksbh_namespace}'"
    )]
    CrossNamespaceSecretsDenied {
        module: ::std::string::String,
        secret_name: ::std::string::String,
        secret_namespace: ::std::string::String,
        ksbh_namespace: ::std::string::String,
    },
}

impl From<kube::Error> for ControllerError {
    fn from(value: kube::Error) -> Self {
        ControllerError::KubeError(value)
    }
}

impl From<crate::provider::ingress_controller::annotations::AnnotationError> for ControllerError {
    fn from(value: crate::provider::ingress_controller::annotations::AnnotationError) -> Self {
        Self::InvalidIngress(value.to_string())
    }
}
