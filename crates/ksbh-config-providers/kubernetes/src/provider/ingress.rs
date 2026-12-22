use ::std::sync::Arc;

use futures::{FutureExt, StreamExt};
use k8s_openapi::api::{
    core::v1::{Secret, Service},
    networking::v1::Ingress,
};
use kube::{
    Api,
    api::PartialObjectMeta,
    runtime::{
        Controller,
        controller::{Action, Error as ControllerError},
        reflector::ObjectRef,
        watcher,
    },
};

use super::{
    context::{Context, ObjectKey},
    error, reconcile,
};

/// Builds the Ingress controller with Service and TLS Secret watches that map
/// related changes back to dependent Ingresses.
pub(super) fn build(
    client: &kube::Client,
    watch_namespace: &Option<String>,
) -> Controller<Ingress> {
    let ingress_api = match watch_namespace {
        Some(namespace) => Api::<Ingress>::namespaced(client.clone(), namespace),
        None => Api::<Ingress>::all(client.clone()),
    };

    let controller = Controller::<Ingress>::new(ingress_api, watcher::Config::default());
    let ingresses = controller.store();
    let services_for_ingresses = ingresses.clone();

    let service_api = match watch_namespace {
        Some(namespace) => Api::<Service>::namespaced(client.clone(), namespace),
        None => Api::<Service>::all(client.clone()),
    };

    let controller = controller.watches(
        service_api,
        watcher::Config::default(),
        move |service: Service| {
            let Some(service_name) = service.metadata.name.clone() else {
                return Vec::new();
            };
            let Some(namespace) = service.metadata.namespace else {
                return Vec::new();
            };

            services_for_ingresses
                .state()
                .iter()
                .filter(|ingress| ingress.metadata.namespace.as_deref() == Some(&namespace))
                .filter(|ingress| {
                    ingress.spec.as_ref().is_some_and(|spec| {
                        let rule_backends = spec
                            .rules
                            .iter()
                            .flatten()
                            .filter_map(|rule| rule.http.as_ref())
                            .flat_map(|http| http.paths.iter())
                            .map(|path| &path.backend);
                        let default_backend = spec.default_backend.iter();

                        rule_backends.chain(default_backend).any(|backend| {
                            backend
                                .service
                                .as_ref()
                                .is_some_and(|reference| reference.name == service_name)
                        })
                    })
                })
                .filter_map(|ingress| ingress.metadata.name.clone())
                .map(|name| ObjectRef::<Ingress>::new(&name).within(&namespace))
                .collect::<Vec<_>>()
        },
    );

    // Metadata-only watch: the API server sends names and labels, never
    // Secret data, so tls.key does not enter KSBH memory through events.
    // The certificate itself is read with `get` during reconcile.
    let secret_api = match watch_namespace {
        Some(namespace) => Api::<PartialObjectMeta<Secret>>::namespaced(client.clone(), namespace),
        None => Api::<PartialObjectMeta<Secret>>::all(client.clone()),
    };
    let secret_config = watcher::Config::default().fields("type=kubernetes.io/tls");
    let ingresses_for_secrets = ingresses;

    controller.watches(
        secret_api,
        secret_config,
        move |secret: PartialObjectMeta<Secret>| {
            let (Some(secret_name), Some(secret_namespace)) =
                (secret.metadata.name.clone(), secret.metadata.namespace)
            else {
                return Vec::new();
            };

            ingresses_for_secrets
                .state()
                .iter()
                .filter(|ingress| {
                    ingress.metadata.namespace.as_deref() == Some(secret_namespace.as_str())
                })
                .filter(|ingress| {
                    ingress.spec.as_ref().is_some_and(|spec| {
                        spec.tls
                            .iter()
                            .flatten()
                            .any(|tls| tls.secret_name.as_deref() == Some(secret_name.as_str()))
                    })
                })
                .filter_map(|ingress| ingress.metadata.name.clone())
                .map(|name| ObjectRef::<Ingress>::new(&name).within(&secret_namespace))
                .collect::<Vec<_>>()
        },
    )
}

/// Runs the Ingress controller until its stream ends. Also removes sources whose
/// Ingress was deleted, from both `ObjectNotFound` events and the periodic sweep.
pub(super) async fn run(controller: Controller<Ingress>, context: Arc<Context>) {
    let mut stream = ::std::pin::pin!(controller.run(
        |ingress: Arc<Ingress>, ctx: Arc<Context>| reconcile::reconcile(ingress, ctx),
        |_ingress: Arc<Ingress>, err: &error::ReconcileError, ctx: Arc<Context>| {
            tracing::warn!(error = %err, "Ingress reconcile failed; retrying");
            Action::requeue(ctx.retry_interval)
        },
        Arc::clone(&context),
    ));

    let mut sweep = tokio::time::interval(context.retry_interval);

    loop {
        tokio::select! {
            item = stream.next() => {
                let Some(item) = item else {
                    break;
                };

                match item {
                    Ok((reference, _action)) => {
                        tracing::debug!(object = %reference, "reconciled Ingress");
                    }
                    Err(ControllerError::ObjectNotFound(object)) => {
                        let Some(namespace) = object.namespace.clone() else {
                            continue;
                        };
                        let key: ObjectKey = (namespace, object.name.clone());

                        if let Err(err) = reconcile::remove_ingress(&context, &key).await {
                            tracing::warn!(error = %err, "failed to remove deleted Ingress; retrying on next sweep");
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "Ingress controller error");
                    }
                }
            }

            _ = sweep.tick() => {
                // Only trust the store after its first full sync; before
                // that it is empty and would remove every applied Ingress.
                let synced = context
                    .ingresses
                    .wait_until_ready()
                    .now_or_never()
                    .is_some_and(|ready| ready.is_ok());

                if !synced {
                    continue;
                }

                let keys: Vec<ObjectKey> = context.applied.lock().await.keys().cloned().collect();

                for key in keys {
                    let reference = ObjectRef::<Ingress>::new(&key.1).within(&key.0);

                    if context.ingresses.get(&reference).is_some() {
                        continue;
                    }

                    if let Err(err) = reconcile::remove_ingress(&context, &key).await {
                        tracing::warn!(error = %err, "failed to remove absent Ingress; retrying on next sweep");
                    }
                }
            }
        }
    }

    tracing::error!("Ingress controller stream ended");
}
