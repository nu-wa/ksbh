use gateway_api::{backendtlspolicies::BackendTlsPolicy, gateways::Gateway, httproutes::HttpRoute};
use k8s_openapi::api::core::v1::{ConfigMap, Secret};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::{
    Api,
    api::PartialObjectMeta,
    runtime::{
        Controller,
        reflector::{ObjectRef, Store},
        watcher,
    },
};

use crate::provider::gateway::translate;

/// Builds the BackendTLSPolicy controller, which only writes policy status,
/// with HTTPRoute, Gateway, ConfigMap and sibling policy watches.
pub(in crate::provider::gateway) fn build(
    client: &kube::Client,
    watch_namespace: &Option<String>,
) -> Controller<BackendTlsPolicy> {
    let policy_api = match watch_namespace {
        Some(namespace) => Api::<BackendTlsPolicy>::namespaced(client.clone(), namespace),
        None => Api::<BackendTlsPolicy>::all(client.clone()),
    };

    let controller =
        Controller::<BackendTlsPolicy>::new(policy_api.clone(), watcher::Config::default());
    let policies_for_routes = controller.store();
    let policies_for_gateways = controller.store();
    let policies_for_config_maps = controller.store();
    let policies_for_secrets = controller.store();
    let policies_for_policies = controller.store();

    // A route decides which Gateways a policy reports on.
    let route_api = match watch_namespace {
        Some(namespace) => Api::<HttpRoute>::namespaced(client.clone(), namespace),
        None => Api::<HttpRoute>::all(client.clone()),
    };

    let controller = controller.watches(
        route_api,
        watcher::Config::default(),
        move |route: HttpRoute| {
            policies_for_routes
                .state()
                .iter()
                .filter(|policy| {
                    translate::service_names(&route).any(|(namespace, name)| {
                        policy.metadata.namespace.as_deref() == Some(namespace)
                            && policy
                                .spec
                                .target_refs
                                .iter()
                                .any(|target| target.name == name)
                    })
                })
                .map(|policy| ObjectRef::from_obj(policy.as_ref()))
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
        move |_gateway: Gateway| {
            policies_for_gateways
                .state()
                .iter()
                .map(|policy| ObjectRef::from_obj(policy.as_ref()))
                .collect::<Vec<_>>()
        },
    );

    // A CA a policy names can change in its ConfigMap or Secret.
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
    let naming = |policies: &Store<BackendTlsPolicy>, kind: &str, metadata: ObjectMeta| {
        let (Some(name), Some(namespace)) = (metadata.name, metadata.namespace) else {
            return Vec::new();
        };
        policies
            .state()
            .iter()
            .filter(|policy| {
                policy.metadata.namespace.as_deref() == Some(namespace.as_str())
                    && policy
                        .spec
                        .validation
                        .ca_certificate_refs
                        .iter()
                        .flatten()
                        .any(|reference| reference.kind == kind && reference.name == name)
            })
            .map(|policy| ObjectRef::from_obj(policy.as_ref()))
            .collect::<Vec<_>>()
    };

    let controller = controller
        .watches(
            config_map_api,
            watcher::Config::default(),
            move |config_map: PartialObjectMeta<ConfigMap>| {
                naming(&policies_for_config_maps, "ConfigMap", config_map.metadata)
            },
        )
        .watches(
            secret_api,
            watcher::Config::default(),
            move |secret: PartialObjectMeta<Secret>| {
                naming(&policies_for_secrets, "Secret", secret.metadata)
            },
        );

    // An older policy coming or going can settle a conflict.
    controller.watches(
        policy_api,
        watcher::Config::default(),
        move |changed: BackendTlsPolicy| {
            policies_for_policies
                .state()
                .iter()
                .filter(|policy| policy.metadata.namespace == changed.metadata.namespace)
                .map(|policy| ObjectRef::from_obj(policy.as_ref()))
                .collect::<Vec<_>>()
        },
    )
}
