use ::std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use k8s_openapi::api::networking::v1::Ingress;
use ksbh_core::{modules::ModuleConfiguration, runtime::RuntimeState};
use kube::{Api, api::ListParams};
use tokio::{sync::Mutex, time::Duration};

use self::context::{Applied, Context, ObjectKey};
use crate::modules::{self, ModuleContext};

mod context;
pub(crate) mod error;
mod ingress;
mod reconcile;
mod translate;

/// Receives `true` once the initial state has synced and `false` when a
/// controller stops.
type ReadyCallback = Arc<dyn Fn(bool) + Send + Sync>;

/// Watches Ingresses, Services, TLS Secrets, and ModuleConfigurations and
/// publishes the routes, certificates, and modules they describe to the runtime.
pub struct KubeConfigProvider {
    client: kube::Client,
    watch_namespace: Option<String>,
    ingress_class: String,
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
        retry_interval: Duration,
        runtime: Arc<RuntimeState>,
        on_ready: ReadyCallback,
    ) -> Result<Self, kube::Error> {
        let client = kube::Client::try_default().await?;

        Ok(Self {
            client,
            watch_namespace,
            ingress_class,
            retry_interval,
            runtime,
            applied: Arc::new(Mutex::new(HashMap::new())),
            module_applied: Arc::new(Mutex::new(BTreeSet::new())),
            on_ready,
        })
    }

    /// Runs the controllers forever. When they stop, they are rebuilt after
    /// `retry_interval`. Applied state is kept across restarts.
    pub async fn run(self) {
        loop {
            self.run_controllers().await;
            (self.on_ready)(false);

            tracing::error!(
                retry_interval = ?self.retry_interval,
                "Kubernetes controllers stopped; restarting"
            );

            tokio::time::sleep(self.retry_interval).await;
        }
    }

    async fn run_controllers(&self) {
        let ksbh_namespace = self.client.default_namespace().to_string();

        let ingress_controller = ingress::build(&self.client, &self.watch_namespace);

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
        (self.on_ready)(true);

        tokio::select! {
            () = ingress::run(ingress_controller, ingress_context) => {}
            () = modules::run(module_controller, module_context) => {}
        }
    }
}
