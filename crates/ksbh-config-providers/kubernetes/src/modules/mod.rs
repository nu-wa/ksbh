pub(crate) mod reconcile;

use ::std::{collections::BTreeSet, sync::Arc};

use futures::{FutureExt, StreamExt};
use k8s_openapi::api::core::v1::{Namespace, Secret};
use ksbh_core::{modules::ModuleConfiguration, runtime::RuntimeState};
use kube::{
    Api,
    api::PartialObjectMeta,
    runtime::{
        Controller,
        controller::{Action, Error as ControllerError},
        reflector::{ObjectRef, Store},
        watcher,
    },
};
use tokio::{sync::Mutex, time::Duration};

use crate::provider::error::ReconcileError;

/// Shared state for the cluster-scoped `ModuleConfiguration` controller.
pub(crate) struct ModuleContext {
    pub(crate) client: kube::Client,
    pub(crate) runtime: Arc<RuntimeState>,
    pub(crate) watch_namespace: Option<String>,
    pub(crate) ksbh_namespace: String,
    pub(crate) retry_interval: Duration,
    pub(crate) modules: Store<ModuleConfiguration>,
    /// Names of modules currently published to the runtime.
    pub(crate) applied: Arc<Mutex<BTreeSet<String>>>,
}

/// Builds the `ModuleConfiguration` controller. Secret and Namespace changes map
/// back to the dependent modules.
pub(crate) fn build(
    client: &kube::Client,
    watch_namespace: &Option<String>,
    ksbh_namespace: &str,
) -> Controller<ModuleConfiguration> {
    let module_api = Api::<ModuleConfiguration>::all(client.clone());
    // `Controller::new` is triggered by applied objects only, so a deletion would wait for the
    // periodic sweep. Watching the same objects again triggers on deletions too, and the
    // reconcile that follows finds the object gone and withdraws it.
    let controller =
        Controller::<ModuleConfiguration>::new(module_api.clone(), watcher::Config::default())
            .watches(
                module_api,
                watcher::Config::default(),
                |module: ModuleConfiguration| Some(ObjectRef::from_obj(&module)),
            );
    let modules = controller.store();
    let modules_for_secrets = modules.clone();
    let modules_for_namespace = modules;

    // Metadata-only, like the Ingress TLS watch. Module Secret values are read
    // with `get` during reconcile.
    let secret_api = match watch_namespace {
        Some(namespace) => Api::<PartialObjectMeta<Secret>>::namespaced(client.clone(), namespace),
        None => Api::<PartialObjectMeta<Secret>>::all(client.clone()),
    };

    let namespace_config =
        watcher::Config::default().fields(&format!("metadata.name={ksbh_namespace}"));

    controller
        .watches(
            secret_api,
            watcher::Config::default(),
            move |secret: PartialObjectMeta<Secret>| {
                let (Some(secret_name), Some(secret_namespace)) =
                    (secret.metadata.name.clone(), secret.metadata.namespace)
                else {
                    return Vec::new();
                };

                modules_for_secrets
                    .state()
                    .iter()
                    .filter(|module| {
                        module.spec.secret_ref.as_ref().is_some_and(|reference| {
                            reference.name.as_deref() == Some(secret_name.as_str())
                                && reference.namespace.as_deref() == Some(secret_namespace.as_str())
                        })
                    })
                    .filter_map(|module| module.metadata.name.clone())
                    .map(|name| ObjectRef::<ModuleConfiguration>::new(&name))
                    .collect::<Vec<_>>()
            },
        )
        .watches(
            Api::<Namespace>::all(client.clone()),
            namespace_config,
            move |_namespace: Namespace| {
                // A label change on the KSBH namespace can flip any selector.
                modules_for_namespace
                    .state()
                    .iter()
                    .filter(|module| module.spec.namespace_selector.is_some())
                    .filter_map(|module| module.metadata.name.clone())
                    .map(|name| ObjectRef::<ModuleConfiguration>::new(&name))
                    .collect::<Vec<_>>()
            },
        )
}

/// Runs the module controller until its stream ends. Deleted modules are removed
/// from `ObjectNotFound` events and from the periodic sweep.
pub(crate) async fn run(controller: Controller<ModuleConfiguration>, ctx: Arc<ModuleContext>) {
    let mut stream = ::std::pin::pin!(controller.run(
        |module: Arc<ModuleConfiguration>, ctx: Arc<ModuleContext>| {
            reconcile::reconcile(module, ctx)
        },
        |_module: Arc<ModuleConfiguration>, err: &ReconcileError, ctx: Arc<ModuleContext>| {
            tracing::warn!(error = %err, "ModuleConfiguration reconcile failed; retrying");
            Action::requeue(ctx.retry_interval)
        },
        Arc::clone(&ctx),
    ));

    let mut sweep = tokio::time::interval(ctx.retry_interval);

    loop {
        tokio::select! {
            item = stream.next() => {
                let Some(item) = item else {
                    break;
                };

                match item {
                    Ok((reference, _action)) => {
                        tracing::debug!(object = %reference, "reconciled ModuleConfiguration");
                    }
                    Err(ControllerError::ObjectNotFound(object)) => {
                        if let Err(err) = reconcile::remove_module(&ctx, &object.name).await {
                            tracing::warn!(error = %err, "failed to remove deleted module; retrying on next sweep");
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "ModuleConfiguration controller error");
                    }
                }
            }

            _ = sweep.tick() => {
                // An empty store before its first sync would remove every module.
                let synced = ctx
                    .modules
                    .wait_until_ready()
                    .now_or_never()
                    .is_some_and(|ready| ready.is_ok());

                if !synced {
                    continue;
                }

                let present: BTreeSet<String> = ctx
                    .modules
                    .state()
                    .iter()
                    .filter_map(|module| module.metadata.name.clone())
                    .collect();

                let stale: Vec<String> = {
                    let applied = ctx.applied.lock().await;
                    applied
                        .iter()
                        .filter(|name| !present.contains(*name))
                        .cloned()
                        .collect()
                };

                for name in stale {
                    if let Err(err) = reconcile::remove_module(&ctx, &name).await {
                        tracing::warn!(error = %err, "failed to remove absent module; retrying on next sweep");
                    }
                }
            }
        }
    }

    tracing::error!("ModuleConfiguration controller stream ended");
}
