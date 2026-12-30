mod attach;
mod certificates;
mod controller;
mod exclusions;
mod grpc;
mod listeners;
mod policy;
mod reconcile;
mod route;
mod status;
mod translate;

use ::std::{collections::HashMap, sync::Arc};

use gateway_api::{
    gateways::Gateway, grpcroutes::GrpcRoute, httproutes::HttpRoute,
    referencegrants::ReferenceGrant,
};
use ksbh_core::runtime::RuntimeState;
use kube::{
    Api,
    api::ListParams,
    runtime::{Controller, reflector::Store},
};
use tokio::{
    sync::{Mutex, watch},
    time::Duration,
};

use super::{
    KubeConfigProvider,
    shared::{Applied, ObjectKey},
};

const GATEWAY_API_GROUP: &str = "gateway.networking.k8s.io";
const GATEWAY_API_VERSION: &str = "gateway.networking.k8s.io/v1";
const GATEWAY_RESOURCES: [&str; 3] = ["gatewayclasses", "gateways", "httproutes"];

struct Context {
    client: kube::Client,
    watch_namespace: Option<String>,
    /// Namespace and name of KSBH's own Service, whose addresses the Gateways
    /// report.
    gateway_service: Option<(String, String)>,
    retry_interval: Duration,
    runtime: Arc<RuntimeState>,
    gateways: Store<Gateway>,
    routes: Store<HttpRoute>,
    /// The GRPCRoutes, when the API server serves them.
    grpc_routes: Option<Store<GrpcRoute>>,
    /// Whether the API server serves ReferenceGrants. Without them, routes
    /// cannot use Services in other namespaces.
    reference_grants: bool,
    /// Whether the API server serves BackendTLSPolicies.
    backend_tls_policies: bool,
    /// What KSBH published per Gateway.
    applied: Arc<Mutex<HashMap<ObjectKey, Applied>>>,
    /// What KSBH published per HTTPRoute.
    route_applied: Arc<Mutex<HashMap<ObjectKey, Applied>>>,
}

impl Context {
    /// Every route of either kind, GRPCRoutes as the HTTPRoutes they amount to.
    fn all_routes(&self) -> Vec<Arc<HttpRoute>> {
        let mut all = self.routes.state();

        if let Some(grpc_routes) = &self.grpc_routes {
            all.extend(grpc_routes.state().iter().filter_map(|route| {
                let http = grpc::RouteObject::as_http(route.as_ref())?;
                Some(Arc::new(http.into_owned()))
            }));
        }

        all
    }
}

/// Waits until the API server serves the Gateway API, checking every
/// `retry_interval`, then runs the Gateway and HTTPRoute controllers for every
/// GatewayClass that names KSBH's controller. When they stop they are rebuilt after `retry_interval`,
/// keeping their applied state. Never returns.
///
/// Calls `on_synced` once: when the Gateway API is found missing, or after
/// every Gateway and HTTPRoute has been reconciled once. That first pass waits
/// for `modules_synced`, so that no route is served without its modules.
pub(super) async fn run(
    provider: &KubeConfigProvider,
    mut modules_synced: watch::Receiver<bool>,
    on_synced: impl Fn(),
) {
    let client = &provider.client;
    let watch_namespace = &provider.watch_namespace;
    let retry_interval = provider.retry_interval;
    let mut synced = false;

    let (reference_grants, backend_tls_policies, grpc_routes_served) = loop {
        match client.list_api_group_resources(GATEWAY_API_VERSION).await {
            Ok(list)
                if GATEWAY_RESOURCES
                    .iter()
                    .all(|name| list.resources.iter().any(|resource| resource.name == *name)) =>
            {
                let served =
                    |name: &str| list.resources.iter().any(|resource| resource.name == name);
                break (
                    served("referencegrants"),
                    served("backendtlspolicies"),
                    served("grpcroutes"),
                );
            }
            Ok(_) => {}
            Err(kube::Error::Api(status)) if status.is_not_found() => {}
            Err(error) => {
                tracing::warn!(%error, "cannot check for the Gateway API; retrying");
                tokio::time::sleep(retry_interval).await;
                continue;
            }
        }

        if !synced {
            tracing::info!(
                api_version = GATEWAY_API_VERSION,
                "Gateway API CRDs not installed; serving Ingress only"
            );
            on_synced();
            synced = true;
        }

        tokio::time::sleep(retry_interval).await;
    };

    tracing::info!(
        reference_grants,
        backend_tls_policies,
        grpc_routes_served,
        "Gateway API CRDs found; handling Gateways and routes"
    );

    let applied = Arc::new(Mutex::new(HashMap::new()));
    let route_applied = Arc::new(Mutex::new(HashMap::new()));

    loop {
        let gateway_controller = controller::build_gateways(
            client,
            watch_namespace,
            provider.gateway_service.as_ref(),
            reference_grants,
            grpc_routes_served,
        );
        let route_controller = controller::build_routes::<HttpRoute>(
            client,
            watch_namespace,
            reference_grants,
            backend_tls_policies,
        );
        let grpc_controller = grpc_routes_served.then(|| {
            controller::build_routes::<GrpcRoute>(
                client,
                watch_namespace,
                reference_grants,
                backend_tls_policies,
            )
        });
        let context = Arc::new(Context {
            client: client.clone(),
            watch_namespace: watch_namespace.clone(),
            gateway_service: provider.gateway_service.clone(),
            retry_interval,
            runtime: Arc::clone(&provider.runtime),
            gateways: gateway_controller.store(),
            routes: route_controller.store(),
            grpc_routes: grpc_controller.as_ref().map(Controller::store),
            reference_grants,
            backend_tls_policies,
            applied: Arc::clone(&applied),
            route_applied: Arc::clone(&route_applied),
        });

        // Reconcile every object once before reporting ready: Gateways first,
        // so their certificates are in place before their routes. A failed
        // list does not hold back readiness; the controllers retry it.
        if !synced {
            if let Err(error) = modules_synced.wait_for(|synced| *synced).await {
                tracing::warn!(%error, "cannot wait for ModuleConfigurations to sync");
            }

            let (gateway_api, route_api) = match watch_namespace {
                Some(namespace) => (
                    Api::<Gateway>::namespaced(client.clone(), namespace),
                    Api::<HttpRoute>::namespaced(client.clone(), namespace),
                ),
                None => (
                    Api::<Gateway>::all(client.clone()),
                    Api::<HttpRoute>::all(client.clone()),
                ),
            };
            let all = ListParams::default();

            match tokio::try_join!(gateway_api.list(&all), route_api.list(&all)) {
                Ok((gateways, routes)) => {
                    for gateway in gateways {
                        let result = reconcile::reconcile(Arc::new(gateway), context.clone());
                        if let Err(error) = result.await {
                            tracing::warn!(%error, "Gateway reconcile failed; retrying");
                        }
                    }
                    for http_route in routes {
                        let result = route::reconcile(Arc::new(http_route), context.clone());
                        if let Err(error) = result.await {
                            tracing::warn!(%error, "HTTPRoute reconcile failed; retrying");
                        }
                    }
                }
                Err(error) => {
                    tracing::error!(%error, "cannot list Gateways and HTTPRoutes");
                }
            }

            if grpc_routes_served {
                let api = match watch_namespace {
                    Some(namespace) => Api::<GrpcRoute>::namespaced(client.clone(), namespace),
                    None => Api::<GrpcRoute>::all(client.clone()),
                };

                match api.list(&ListParams::default()).await {
                    Ok(found) => {
                        for grpc_route in found {
                            let result = route::reconcile(Arc::new(grpc_route), context.clone());
                            if let Err(error) = result.await {
                                tracing::warn!(%error, "GRPCRoute reconcile failed; retrying");
                            }
                        }
                    }
                    Err(error) => tracing::error!(%error, "cannot list GRPCRoutes"),
                }
            }

            on_synced();
            synced = true;
        }

        let policy_controller =
            backend_tls_policies.then(|| controller::build_policies(client, watch_namespace));
        controller::run(
            gateway_controller,
            route_controller,
            grpc_controller,
            policy_controller,
            context,
        )
        .await;

        tracing::error!(
            ?retry_interval,
            "Gateway API controllers stopped; restarting"
        );
        tokio::time::sleep(retry_interval).await;
    }
}

/// Whether one of `grants`, the ReferenceGrants of a namespace, lets objects of
/// the Gateway API kind `from_kind` in `from_namespace` refer to the core
/// object of kind `to_kind` named `to_name` there.
fn granted(
    grants: &[ReferenceGrant],
    from_kind: &str,
    from_namespace: &str,
    to_kind: &str,
    to_name: &str,
) -> bool {
    grants.iter().any(|grant| {
        grant.spec.from.iter().any(|from| {
            from.group == GATEWAY_API_GROUP
                && from.kind == from_kind
                && from.namespace == from_namespace
        }) && grant.spec.to.iter().any(|to| {
            to.group.is_empty()
                && to.kind == to_kind
                && to.name.as_deref().is_none_or(|name| name == to_name)
        })
    })
}
