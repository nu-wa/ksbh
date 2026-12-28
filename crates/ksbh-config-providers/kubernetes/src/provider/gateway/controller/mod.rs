mod gateways;
mod policies;
mod routes;

use ::std::sync::Arc;

use futures::{FutureExt, StreamExt, stream};
use gateway_api::{
    backendtlspolicies::BackendTlsPolicy, gatewayclasses::GatewayClass, gateways::Gateway,
    grpcroutes::GrpcRoute, httproutes::HttpRoute,
};
use ksbh_core::constants;
use kube::{
    Api,
    api::ListParams,
    runtime::{
        Controller,
        controller::{Action, Error as ControllerError},
        reflector::ObjectRef,
        watcher,
    },
};

use super::{Context, policy, reconcile, route};
use crate::provider::{
    error,
    shared::{self, ObjectKey},
};

pub(super) use gateways::build as build_gateways;
pub(super) use policies::build as build_policies;
pub(super) use routes::build as build_routes;

/// Watches only the watched namespace when there is one.
fn namespace_config(watch_namespace: &Option<String>) -> watcher::Config {
    match watch_namespace {
        Some(namespace) => watcher::Config::default().fields(&format!("metadata.name={namespace}")),
        None => watcher::Config::default(),
    }
}

/// Runs the Gateway, HTTPRoute and, when given, BackendTLSPolicy controllers
/// until one stream ends. Also
/// removes sources whose object was deleted, from both `ObjectNotFound` events
/// and the periodic sweep.
pub(super) async fn run(
    gateway_controller: Controller<Gateway>,
    route_controller: Controller<HttpRoute>,
    grpc_controller: Option<Controller<GrpcRoute>>,
    policy_controller: Option<Controller<BackendTlsPolicy>>,
    context: Arc<Context>,
) {
    let mut gateways = ::std::pin::pin!(gateway_controller.run(
        |gateway: Arc<Gateway>, ctx: Arc<Context>| reconcile::reconcile(gateway, ctx),
        |_gateway: Arc<Gateway>, err: &error::ReconcileError, ctx: Arc<Context>| {
            tracing::warn!(error = %err, "Gateway reconcile failed; retrying");
            Action::requeue(ctx.retry_interval)
        },
        Arc::clone(&context),
    ));
    let mut routes = ::std::pin::pin!(route_controller.run(
        |route: Arc<HttpRoute>, ctx: Arc<Context>| route::reconcile(route, ctx),
        |_route: Arc<HttpRoute>, err: &error::ReconcileError, ctx: Arc<Context>| {
            tracing::warn!(error = %err, "HTTPRoute reconcile failed; retrying");
            Action::requeue(ctx.retry_interval)
        },
        Arc::clone(&context),
    ));

    let mut grpc_routes = match grpc_controller {
        Some(controller) => controller
            .run(
                |route: Arc<GrpcRoute>, ctx: Arc<Context>| route::reconcile(route, ctx),
                |_route: Arc<GrpcRoute>, err: &error::ReconcileError, ctx: Arc<Context>| {
                    tracing::warn!(error = %err, "GRPCRoute reconcile failed; retrying");
                    Action::requeue(ctx.retry_interval)
                },
                Arc::clone(&context),
            )
            .boxed(),
        None => stream::pending().boxed(),
    };

    let mut policies = match policy_controller {
        Some(controller) => controller
            .run(
                |policy: Arc<BackendTlsPolicy>, ctx: Arc<Context>| policy::reconcile(policy, ctx),
                |_policy: Arc<BackendTlsPolicy>, err: &error::ReconcileError, ctx: Arc<Context>| {
                    tracing::warn!(error = %err, "BackendTLSPolicy reconcile failed; retrying");
                    Action::requeue(ctx.retry_interval)
                },
                Arc::clone(&context),
            )
            .boxed(),
        None => stream::pending().boxed(),
    };

    let mut sweep = tokio::time::interval(context.retry_interval);

    loop {
        tokio::select! {
            item = gateways.next() => {
                let Some(item) = item else {
                    break;
                };

                match item {
                    Ok((reference, _action)) => {
                        tracing::debug!(object = %reference, "reconciled Gateway");
                    }
                    Err(ControllerError::ObjectNotFound(object)) => {
                        let Some(namespace) = object.namespace.clone() else {
                            continue;
                        };
                        let key: ObjectKey = (namespace, object.name.clone());

                        if let Err(err) = shared::withdraw(&context.runtime, &context.applied, &key).await {
                            tracing::warn!(error = %err, "failed to remove deleted Gateway; retrying on next sweep");
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "Gateway controller error");
                    }
                }
            }

            item = routes.next() => {
                let Some(item) = item else {
                    break;
                };

                match item {
                    Ok((reference, _action)) => {
                        tracing::debug!(object = %reference, "reconciled HTTPRoute");
                    }
                    Err(ControllerError::ObjectNotFound(object)) => {
                        let Some(namespace) = object.namespace.clone() else {
                            continue;
                        };
                        let key: ObjectKey = (namespace, object.name.clone());

                        if let Err(err) = shared::withdraw(&context.runtime, &context.route_applied, &key).await {
                            tracing::warn!(error = %err, "failed to remove deleted HTTPRoute; retrying on next sweep");
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "HTTPRoute controller error");
                    }
                }
            }

            item = grpc_routes.next() => {
                match item {
                    None => break,
                    Some(Ok((reference, _action))) => {
                        tracing::debug!(object = %reference, "reconciled GRPCRoute");
                    }
                    Some(Err(ControllerError::ObjectNotFound(object))) => {
                        let Some(namespace) = object.namespace.clone() else {
                            continue;
                        };
                        let key: ObjectKey = (namespace, format!("grpc/{}", object.name));

                        if let Err(err) = shared::withdraw(&context.runtime, &context.route_applied, &key).await {
                            tracing::warn!(error = %err, "failed to remove deleted GRPCRoute; retrying on next sweep");
                        }
                    }
                    Some(Err(err)) => {
                        tracing::warn!(error = %err, "GRPCRoute controller error");
                    }
                }
            }

            item = policies.next() => {
                match item {
                    None => break,
                    // Only status is written, so a deleted policy leaves nothing behind.
                    Some(Ok(_) | Err(ControllerError::ObjectNotFound(_))) => {}
                    Some(Err(err)) => {
                        tracing::warn!(error = %err, "BackendTLSPolicy controller error");
                    }
                }
            }

            _ = sweep.tick() => {
                // KSBH's GatewayClasses are Accepted before any Gateway uses them.
                match Api::<GatewayClass>::all(context.client.clone()).list(&ListParams::default()).await {
                    Ok(classes) => {
                        for class in classes {
                            let Some(name) = class.metadata.name else {
                                continue;
                            };
                            if class.spec.controller_name != constants::KSBH_GATEWAY_CONTROLLER {
                                continue;
                            }
                            if let Err(err) = reconcile::class_handled(&context, &name).await {
                                tracing::warn!(error = %err, class = %name, "cannot accept the GatewayClass; retrying on next sweep");
                            }
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "cannot list GatewayClasses; retrying on next sweep");
                    }
                }

                // Only trust a store after its first full sync; before that it
                // is empty and would remove every applied object.
                let gateways_synced = context
                    .gateways
                    .wait_until_ready()
                    .now_or_never()
                    .is_some_and(|ready| ready.is_ok());

                if gateways_synced {
                    let keys: Vec<ObjectKey> = context.applied.lock().await.keys().cloned().collect();

                    for key in keys {
                        let reference = ObjectRef::<Gateway>::new(&key.1).within(&key.0);

                        if context.gateways.get(&reference).is_some() {
                            continue;
                        }

                        if let Err(err) = shared::withdraw(&context.runtime, &context.applied, &key).await {
                            tracing::warn!(error = %err, "failed to remove absent Gateway; retrying on next sweep");
                        }
                    }
                }

                let routes_synced = context
                    .routes
                    .wait_until_ready()
                    .now_or_never()
                    .is_some_and(|ready| ready.is_ok());

                if routes_synced {
                    let keys: Vec<ObjectKey> = context.route_applied.lock().await.keys().cloned().collect();

                    for key in keys {
                        // A GRPCRoute is kept under `grpc/`, and swept below.
                        if key.1.starts_with("grpc/") {
                            continue;
                        }
                        let reference = ObjectRef::<HttpRoute>::new(&key.1).within(&key.0);

                        if context.routes.get(&reference).is_some() {
                            continue;
                        }

                        if let Err(err) = shared::withdraw(&context.runtime, &context.route_applied, &key).await {
                            tracing::warn!(error = %err, "failed to remove absent HTTPRoute; retrying on next sweep");
                        }
                    }
                }

                let grpc_synced = context.grpc_routes.as_ref().is_some_and(|store| {
                    store.wait_until_ready().now_or_never().is_some_and(|ready| ready.is_ok())
                });

                if grpc_synced && let Some(store) = &context.grpc_routes {
                    let keys: Vec<ObjectKey> = context.route_applied.lock().await.keys().cloned().collect();

                    for key in keys {
                        let Some(name) = key.1.strip_prefix("grpc/") else {
                            continue;
                        };
                        let reference = ObjectRef::<GrpcRoute>::new(name).within(&key.0);

                        if store.get(&reference).is_some() {
                            continue;
                        }

                        if let Err(err) = shared::withdraw(&context.runtime, &context.route_applied, &key).await {
                            tracing::warn!(error = %err, "failed to remove absent GRPCRoute; retrying on next sweep");
                        }
                    }
                }
            }
        }
    }

    tracing::error!("Gateway API controller stream ended");
}
