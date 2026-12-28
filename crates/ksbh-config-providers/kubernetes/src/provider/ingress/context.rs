use ::std::{collections::HashMap, sync::Arc};

use k8s_openapi::api::networking::v1::Ingress;
use ksbh_core::runtime::RuntimeState;
use kube::runtime::reflector::Store;
use tokio::{sync::Mutex, time::Duration};

use crate::provider::shared::{Applied, ObjectKey};

pub(in crate::provider) struct Context {
    pub(in crate::provider) client: kube::Client,
    pub(in crate::provider) ingress_class: String,
    pub(in crate::provider) retry_interval: Duration,
    pub(in crate::provider) runtime: Arc<RuntimeState>,
    pub(in crate::provider) ingresses: Store<Ingress>,
    pub(in crate::provider) applied: Arc<Mutex<HashMap<ObjectKey, Applied>>>,
}
