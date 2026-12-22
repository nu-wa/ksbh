use ::std::{collections::HashMap, sync::Arc};

use k8s_openapi::api::{core::v1::Service, networking::v1::Ingress};
use ksbh_core::{
    certs::CertificateId,
    runtime::{RuntimeState, SourceId},
};
use kube::runtime::reflector::Store;
use tokio::{sync::Mutex, time::Duration};

/// Namespace and name of an Ingress. The UID is not part of the key, so a
/// recreated Ingress replaces its predecessor's state.
pub(super) type ObjectKey = (String, String);

/// What KSBH last published for one Ingress.
pub(super) struct Applied {
    pub(super) source: SourceId,
    pub(super) certificates: Vec<CertificateId>,
}

pub(super) struct Context {
    pub(super) client: kube::Client,
    pub(super) ingress_class: String,
    pub(super) retry_interval: Duration,
    pub(super) runtime: Arc<RuntimeState>,
    pub(super) services: Store<Service>,
    pub(super) ingresses: Store<Ingress>,
    pub(super) applied: Arc<Mutex<HashMap<ObjectKey, Applied>>>,
}
