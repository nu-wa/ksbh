use gateway_api::{
    backendtlspolicies::BackendTlsPolicy, gatewayclasses::GatewayClass, gateways::Gateway,
    referencegrants::ReferenceGrant,
};
use k8s_openapi::api::core::v1::{ConfigMap, Namespace, Secret, Service};
use kube::{
    Api,
    api::PartialObjectMeta,
    runtime::{
        Controller,
        reflector::{ObjectRef, Store},
        watcher,
    },
};

use ksbh_core::constants;

use crate::provider::gateway::{attach, grpc::RouteObject, translate};

/// Builds the controller for HTTPRoutes or GRPCRoutes with Service, Gateway, GatewayClass,
/// Namespace, and, when the API serves them, ReferenceGrant and
/// BackendTLSPolicy watches that map related changes back to dependent routes.
pub(in crate::provider::gateway) fn build<K: RouteObject>(
    client: &kube::Client,
    watch_namespace: &Option<String>,
    reference_grants: bool,
    backend_tls_policies: bool,
) -> Controller<K> {
    let route_api = match watch_namespace {
        Some(namespace) => Api::<K>::namespaced(client.clone(), namespace),
        None => Api::<K>::all(client.clone()),
    };

    // `Controller::new` is triggered by applied objects only, so a deletion would wait for the
    // periodic sweep. Watching the same objects again triggers on deletions too, and the
    // reconcile that follows finds the object gone and withdraws it.
    let controller = Controller::<K>::new(route_api.clone(), watcher::Config::default())
        .watches(route_api, watcher::Config::default(), |route: K| {
            Some(ObjectRef::from_obj(&route))
        });
    let routes_for_services = controller.store();
    let routes_for_gateways = controller.store();
    let routes_for_classes = controller.store();
    let routes_for_namespaces = controller.store();
    let routes_for_grants = controller.store();
    let routes_for_policies = controller.store();
    let routes_for_config_maps = controller.store();
    let routes_for_secrets = controller.store();

    let service_api = match watch_namespace {
        Some(namespace) => Api::<Service>::namespaced(client.clone(), namespace),
        None => Api::<Service>::all(client.clone()),
    };

    let controller = controller.watches(
        service_api,
        watcher::Config::default(),
        move |service: Service| {
            let (Some(service_name), Some(namespace)) =
                (service.metadata.name, service.metadata.namespace)
            else {
                return Vec::new();
            };

            routes_for_services
                .state()
                .iter()
                .filter(|route| {
                    route.as_http().is_some_and(|http| {
                        translate::service_names(&http)
                            .any(|backend| backend == (namespace.as_str(), service_name.as_str()))
                    })
                })
                .map(|route| ObjectRef::from_obj(route.as_ref()))
                .collect::<Vec<_>>()
        },
    );

    let gateway_api = match watch_namespace {
        Some(namespace) => Api::<Gateway>::namespaced(client.clone(), namespace),
        None => Api::<Gateway>::all(client.clone()),
    };

    let controller = controller.watches(
        gateway_api,
        watcher::Config::default(),
        move |gateway: Gateway| {
            let (Some(gateway_name), Some(gateway_namespace)) =
                (gateway.metadata.name, gateway.metadata.namespace)
            else {
                return Vec::new();
            };

            routes_for_gateways
                .state()
                .iter()
                .filter(|route| {
                    route.as_http().is_some_and(|http| {
                        http.spec.parent_refs.iter().flatten().any(|parent| {
                            attach::parent_gateway(&http, parent)
                                == Some((gateway_namespace.as_str(), gateway_name.as_str()))
                        })
                    })
                })
                .map(|route| ObjectRef::from_obj(route.as_ref()))
                .collect::<Vec<_>>()
        },
    );

    // A change to one of KSBH's GatewayClasses can attach or detach every route.
    let controller = controller.watches(
        Api::<GatewayClass>::all(client.clone()),
        watcher::Config::default(),
        move |class: GatewayClass| {
            if class.spec.controller_name != constants::KSBH_GATEWAY_CONTROLLER {
                return Vec::new();
            }
            routes_for_classes
                .state()
                .iter()
                .map(|route| ObjectRef::from_obj(route.as_ref()))
                .collect::<Vec<_>>()
        },
    );

    // A label change can attach or detach the routes of that namespace.
    let controller = controller.watches(
        Api::<PartialObjectMeta<Namespace>>::all(client.clone()),
        super::namespace_config(watch_namespace),
        move |namespace: PartialObjectMeta<Namespace>| {
            let Some(namespace_name) = namespace.metadata.name else {
                return Vec::new();
            };

            routes_for_namespaces
                .state()
                .iter()
                .filter(|route| route.meta().namespace.as_deref() == Some(namespace_name.as_str()))
                .map(|route| ObjectRef::from_obj(route.as_ref()))
                .collect::<Vec<_>>()
        },
    );

    // A grant decides whether routes may use the Services of its namespace.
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

                routes_for_grants
                    .state()
                    .iter()
                    .filter(|route| {
                        route.as_http().is_some_and(|http| {
                            translate::service_names(&http)
                                .any(|(namespace, _)| namespace == grant_namespace)
                        })
                    })
                    .map(|route| ObjectRef::from_obj(route.as_ref()))
                    .collect::<Vec<_>>()
            },
        )
    } else {
        controller
    };

    if !backend_tls_policies {
        return controller;
    }

    // A policy decides how routes speak to the Services it targets.
    let policy_api = match watch_namespace {
        Some(namespace) => Api::<BackendTlsPolicy>::namespaced(client.clone(), namespace),
        None => Api::<BackendTlsPolicy>::all(client.clone()),
    };

    let controller = controller.watches(
        policy_api,
        watcher::Config::default(),
        move |policy: BackendTlsPolicy| {
            let Some(policy_namespace) = policy.metadata.namespace.as_deref() else {
                return Vec::new();
            };

            routes_for_policies
                .state()
                .iter()
                .filter(|route| {
                    route.as_http().is_some_and(|http| {
                        translate::service_names(&http).any(|(namespace, name)| {
                            namespace == policy_namespace
                                && policy
                                    .spec
                                    .target_refs
                                    .iter()
                                    .any(|target| target.name == name)
                        })
                    })
                })
                .map(|route| ObjectRef::from_obj(route.as_ref()))
                .collect::<Vec<_>>()
        },
    );

    // A CA a policy names can change in its ConfigMap or Secret. Metadata is
    // enough to notice; the routes read the object again.
    let config_map_api = match watch_namespace {
        Some(namespace) => {
            Api::<PartialObjectMeta<ConfigMap>>::namespaced(client.clone(), namespace)
        }
        None => Api::<PartialObjectMeta<ConfigMap>>::all(client.clone()),
    };
    let secret_api = match watch_namespace {
        Some(namespace) => Api::<PartialObjectMeta<Secret>>::namespaced(client.clone(), namespace),
        None => Api::<PartialObjectMeta<Secret>>::all(client.clone()),
    };
    let in_namespace = |routes: &Store<K>, namespace: Option<String>| {
        let Some(namespace) = namespace else {
            return Vec::new();
        };
        routes
            .state()
            .iter()
            .filter(|route| {
                route.as_http().is_some_and(|http| {
                    translate::service_names(&http).any(|(found, _)| found == namespace)
                })
            })
            .map(|route| ObjectRef::from_obj(route.as_ref()))
            .collect::<Vec<_>>()
    };

    controller
        .watches(
            config_map_api,
            watcher::Config::default(),
            move |config_map: PartialObjectMeta<ConfigMap>| {
                in_namespace(&routes_for_config_maps, config_map.metadata.namespace)
            },
        )
        .watches(
            secret_api,
            watcher::Config::default(),
            move |secret: PartialObjectMeta<Secret>| {
                in_namespace(&routes_for_secrets, secret.metadata.namespace)
            },
        )
}
