use ::std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use k8s_openapi::api::networking::v1::Ingress;
use ksbh_core::{modules::ModuleConfiguration, runtime::RuntimeState};
use kube::{Api, api::ListParams};
use tokio::{
    sync::{Mutex, watch},
    time::Duration,
};

use self::{
    ingress::{context::Context, controller, reconcile},
    shared::{Applied, ObjectKey},
};
use crate::modules::{self, ModuleContext};

pub(crate) mod error;
mod gateway;
mod ingress;
mod shared;

/// Receives `true` once the initial state has synced and `false` when a
/// controller stops. Both the Ingress side and the Gateway API side must have
/// synced for `true`.
type ReadyCallback = Arc<dyn Fn(bool) + Send + Sync>;

/// Watches Ingresses, Gateways and HTTPRoutes when the Gateway API is installed,
/// Services, TLS Secrets, and ModuleConfigurations, and publishes the routes,
/// certificates, and modules they describe to the runtime.
pub struct KubeConfigProvider {
    client: kube::Client,
    watch_namespace: Option<String>,
    ingress_class: String,
    /// Namespace and name of KSBH's own Service, from `namespace/name`.
    gateway_service: Option<(String, String)>,
    retry_interval: Duration,
    runtime: Arc<RuntimeState>,
    applied: Arc<Mutex<HashMap<ObjectKey, Applied>>>,
    module_applied: Arc<Mutex<BTreeSet<String>>>,
    on_ready: ReadyCallback,
}

impl KubeConfigProvider {
    pub async fn new(
        watch_namespace: Option<String>,
        ingress_class: String,
        gateway_service: Option<String>,
        retry_interval: Duration,
        runtime: Arc<RuntimeState>,
        on_ready: ReadyCallback,
    ) -> Result<Self, kube::Error> {
        let client = kube::Client::try_default().await?;

        Ok(Self {
            client,
            watch_namespace,
            ingress_class,
            gateway_service: gateway_service.and_then(|service| {
                let (namespace, name) = service.split_once('/')?;
                Some((namespace.to_string(), name.to_string()))
            }),
            retry_interval,
            runtime,
            applied: Arc::new(Mutex::new(HashMap::new())),
            module_applied: Arc::new(Mutex::new(BTreeSet::new())),
            on_ready,
        })
    }

    /// Runs the controllers forever. When the Ingress and module controllers
    /// stop, they are rebuilt after `retry_interval`. Applied state is kept
    /// across restarts. The Gateway API side runs on its own, so it never stops
    /// the Ingress side.
    pub async fn run(self) {
        let (ingress_synced, modules_synced) = watch::channel(false);
        let (gateway_synced, _) = watch::channel(false);
        let report = || (self.on_ready)(*ingress_synced.borrow() && *gateway_synced.borrow());

        let ingress = async {
            loop {
                self.run_controllers(|| {
                    ingress_synced.send_replace(true);
                    report();
                })
                .await;
                ingress_synced.send_replace(false);
                report();

                tracing::error!(
                    retry_interval = ?self.retry_interval,
                    "Kubernetes controllers stopped; restarting"
                );

                tokio::time::sleep(self.retry_interval).await;
            }
        };
        let gateway = gateway::run(&self, modules_synced, || {
            gateway_synced.send_replace(true);
            report();
        });

        tokio::join!(ingress, gateway);
    }

    /// Runs the Ingress and module controllers until one stops. Calls
    /// `on_synced` once every object has been reconciled once.
    async fn run_controllers(&self, on_synced: impl Fn()) {
        let ksbh_namespace = self.client.default_namespace().to_string();

        let ingress_controller = controller::build(&self.client, &self.watch_namespace);

        let module_controller =
            modules::build(&self.client, &self.watch_namespace, &ksbh_namespace);

        let ingress_context = Arc::new(Context {
            client: self.client.clone(),
            ingress_class: self.ingress_class.clone(),
            retry_interval: self.retry_interval,
            runtime: Arc::clone(&self.runtime),
            ingresses: ingress_controller.store(),
            applied: Arc::clone(&self.applied),
        });

        let module_context = Arc::new(ModuleContext {
            client: self.client.clone(),
            runtime: Arc::clone(&self.runtime),
            watch_namespace: self.watch_namespace.clone(),
            ksbh_namespace,
            retry_interval: self.retry_interval,
            modules: module_controller.store(),
            applied: Arc::clone(&self.module_applied),
        });

        // Listeners open on readiness, so every object is reconciled once before that: modules
        // first, so that no route is served without its modules.
        let module_api = Api::<ModuleConfiguration>::all(self.client.clone());
        let ingress_api = match &self.watch_namespace {
            Some(namespace) => Api::<Ingress>::namespaced(self.client.clone(), namespace),
            None => Api::<Ingress>::all(self.client.clone()),
        };
        let all = ListParams::default();
        let listed = tokio::try_join!(module_api.list(&all), ingress_api.list(&all));
        let (module_list, ingress_list) = match listed {
            Ok(listed) => listed,
            Err(error) => {
                tracing::error!(%error, "cannot list the configuration objects");
                return;
            }
        };
        for module in module_list {
            let result = modules::reconcile::reconcile(Arc::new(module), module_context.clone());
            if let Err(error) = result.await {
                tracing::warn!(%error, "ModuleConfiguration reconcile failed; retrying");
            }
        }
        for ingress in ingress_list {
            let result = reconcile::reconcile(Arc::new(ingress), ingress_context.clone());
            if let Err(error) = result.await {
                tracing::warn!(%error, "Ingress reconcile failed; retrying");
            }
        }
        on_synced();

        tokio::select! {
            () = controller::run(ingress_controller, ingress_context) => {}
            () = modules::run(module_controller, module_context) => {}
        }
    }
}
