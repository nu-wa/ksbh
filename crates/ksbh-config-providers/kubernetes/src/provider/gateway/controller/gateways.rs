use gateway_api::{
    gatewayclasses::GatewayClass,
    gateways::{Gateway, GatewayListenersAllowedRoutesNamespacesFrom},
    grpcroutes::GrpcRoute,
    httproutes::HttpRoute,
    referencegrants::ReferenceGrant,
};
use k8s_openapi::api::core::v1::{Namespace, Secret, Service};
use kube::{
    Api,
    api::PartialObjectMeta,
    runtime::{Controller, reflector::ObjectRef, watcher},
};

use ksbh_core::constants;

use crate::provider::gateway::{attach, certificates, grpc::RouteObject};

/// Builds the Gateway controller with GatewayClass, HTTPRoute, Namespace, TLS
/// Secret, and KSBH's own Service watches that map related changes back to
/// dependent Gateways.
pub(in crate::provider::gateway) fn build(
    client: &kube::Client,
    watch_namespace: &Option<String>,
    gateway_service: Option<&(String, String)>,
    reference_grants: bool,
    grpc_routes: bool,
) -> Controller<Gateway> {
    let gateway_api = match watch_namespace {
        Some(namespace) => Api::<Gateway>::namespaced(client.clone(), namespace),
        None => Api::<Gateway>::all(client.clone()),
    };

    // `Controller::new` is triggered by applied objects only, so a deletion would wait for the
    // periodic sweep. Watching the same objects again triggers on deletions too, and the
    // reconcile that follows finds the object gone and withdraws it.
    let controller = Controller::<Gateway>::new(gateway_api.clone(), watcher::Config::default())
        .watches(
            gateway_api,
            watcher::Config::default(),
            |gateway: Gateway| Some(ObjectRef::from_obj(&gateway)),
        );
    let gateways_for_classes = controller.store();
    let gateways_for_secrets = controller.store();
    let gateways_for_namespaces = controller.store();
    let gateways_for_service = controller.store();
    let gateways_for_grants = controller.store();

    // GatewayClasses are cluster-scoped. Only those naming KSBH's controller,
    // which never changes, can change what is served.
    let controller = controller.watches(
        Api::<GatewayClass>::all(client.clone()),
        watcher::Config::default(),
        move |class: GatewayClass| {
            let Some(class_name) = class.metadata.name else {
                return Vec::new();
            };
            if class.spec.controller_name != constants::KSBH_GATEWAY_CONTROLLER {
                return Vec::new();
            }

            gateways_for_classes
                .state()
                .iter()
                .filter(|gateway| gateway.spec.gateway_class_name == class_name)
                .map(|gateway| ObjectRef::from_obj(gateway.as_ref()))
                .collect::<Vec<_>>()
        },
    );

    // A route that attaches or detaches changes its Gateways' attachedRoutes.
    let route_api = match watch_namespace {
        Some(namespace) => Api::<HttpRoute>::namespaced(client.clone(), namespace),
        None => Api::<HttpRoute>::all(client.clone()),
    };

    let controller =
        controller.watches(route_api, watcher::Config::default(), |route: HttpRoute| {
            route
                .spec
                .parent_refs
                .iter()
                .flatten()
                .filter_map(|parent| attach::parent_gateway(&route, parent))
                .map(|(namespace, name)| ObjectRef::<Gateway>::new(name).within(namespace))
                .collect::<Vec<_>>()
        });

    let controller = if grpc_routes {
        let grpc_api = match watch_namespace {
            Some(namespace) => Api::<GrpcRoute>::namespaced(client.clone(), namespace),
            None => Api::<GrpcRoute>::all(client.clone()),
        };

        controller.watches(grpc_api, watcher::Config::default(), |route: GrpcRoute| {
            let Some(http) = route.as_http() else {
                return Vec::new();
            };

            http.spec
                .parent_refs
                .iter()
                .flatten()
                .filter_map(|parent| attach::parent_gateway(&http, parent))
                .map(|(namespace, name)| ObjectRef::<Gateway>::new(name).within(namespace))
                .collect::<Vec<_>>()
        })
    } else {
        controller
    };

    // Namespace labels decide which routes a selecting listener takes.
    let controller = controller.watches(
        Api::<PartialObjectMeta<Namespace>>::all(client.clone()),
        super::namespace_config(watch_namespace),
        move |_namespace: PartialObjectMeta<Namespace>| {
            gateways_for_namespaces
                .state()
                .iter()
                .filter(|gateway| {
                    gateway.spec.listeners.iter().any(|listener| {
                        listener
                            .allowed_routes
                            .as_ref()
                            .and_then(|allowed| allowed.namespaces.as_ref())
                            .and_then(|namespaces| namespaces.from.as_ref())
                            == Some(&GatewayListenersAllowedRoutesNamespacesFrom::Selector)
                    })
                })
                .map(|gateway| ObjectRef::from_obj(gateway.as_ref()))
                .collect::<Vec<_>>()
        },
    );

    // Metadata-only watch, as for Ingresses: Secret data never arrives through events.
    let secret_api = match watch_namespace {
        Some(namespace) => Api::<PartialObjectMeta<Secret>>::namespaced(client.clone(), namespace),
        None => Api::<PartialObjectMeta<Secret>>::all(client.clone()),
    };
    let secret_config = watcher::Config::default().fields("type=kubernetes.io/tls");

    let controller = controller.watches(
        secret_api,
        secret_config,
        move |secret: PartialObjectMeta<Secret>| {
            let (Some(secret_name), Some(secret_namespace)) =
                (secret.metadata.name, secret.metadata.namespace)
            else {
                return Vec::new();
            };

            gateways_for_secrets
                .state()
                .iter()
                .filter(|gateway| {
                    certificates::secret_refs(gateway)
                        .any(|found| found == (secret_namespace.as_str(), secret_name.as_str()))
                })
                .map(|gateway| ObjectRef::from_obj(gateway.as_ref()))
                .collect::<Vec<_>>()
        },
    );

    // A grant decides whether Gateways may use the Secrets of its namespace.
    let controller = if reference_grants {
        let grant_api = match watch_namespace {
            Some(namespace) => Api::<ReferenceGrant>::namespaced(client.clone(), namespace),
            None => Api::<ReferenceGrant>::all(client.clone()),
        };

        controller.watches(
            grant_api,
            watcher::Config::default(),
            move |grant: ReferenceGrant| {
                let Some(grant_namespace) = grant.metadata.namespace else {
                    return Vec::new();
                };

                gateways_for_grants
                    .state()
                    .iter()
                    .filter(|gateway| {
                        certificates::secret_refs(gateway)
                            .any(|(namespace, _)| namespace == grant_namespace)
                    })
                    .map(|gateway| ObjectRef::from_obj(gateway.as_ref()))
                    .collect::<Vec<_>>()
            },
        )
    } else {
        controller
    };

    // KSBH's own Service holds the addresses every Gateway reports.
    let Some((service_namespace, service_name)) = gateway_service else {
        return controller;
    };
    let service_config =
        watcher::Config::default().fields(&format!("metadata.name={service_name}"));

    controller.watches(
        Api::<Service>::namespaced(client.clone(), service_namespace),
        service_config,
        move |_service: Service| {
            gateways_for_service
                .state()
                .iter()
                .map(|gateway| ObjectRef::from_obj(gateway.as_ref()))
                .collect::<Vec<_>>()
        },
    )
}
