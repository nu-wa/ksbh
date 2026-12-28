use ::std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use gateway_api::{
    gateways::{Gateway, GatewayStatusListeners, GatewayStatusListenersSupportedKinds},
    httproutes::HttpRoute,
};
use k8s_openapi::api::core::v1::Secret;

use super::{GATEWAY_API_GROUP, attach, certificates, status};

/// The listener conditions KSBH writes. Others, written by someone else, are kept.
const OWN_CONDITIONS: [&str; 3] = ["Accepted", "ResolvedRefs", "Programmed"];

/// The status of each listener of `gateway`: whether KSBH serves its protocol,
/// whether its route kinds and certificates resolve, and how many routes
/// attach to it. `secrets` and `refused` are as `certificates::listener_refs`
/// takes them; `namespace_labels` are those of the namespaces of `routes`.
pub(super) fn statuses(
    gateway: &Gateway,
    secrets: &BTreeMap<String, Option<Secret>>,
    refused: &BTreeSet<(String, String)>,
    routes: &[Arc<HttpRoute>],
    namespace_labels: &BTreeMap<String, BTreeMap<String, String>>,
    grpc_served: bool,
) -> Vec<GatewayStatusListeners> {
    let generation = gateway.metadata.generation;
    let previous_listeners = gateway
        .status
        .as_ref()
        .and_then(|status| status.listeners.as_deref())
        .unwrap_or_default();
    let gateway_ref = (
        gateway.metadata.namespace.as_deref().unwrap_or_default(),
        gateway.metadata.name.as_deref().unwrap_or_default(),
    );
    let no_labels = BTreeMap::new();
    let mut listeners = Vec::new();

    for listener in &gateway.spec.listeners {
        let previous = previous_listeners
            .iter()
            .find(|previous| previous.name == listener.name)
            .map(|previous| previous.conditions.as_slice())
            .unwrap_or_default();
        let supported = matches!(listener.protocol.as_str(), "HTTP" | "HTTPS");
        let served_kinds: &[&str] = if grpc_served {
            &["HTTPRoute", "GRPCRoute"]
        } else {
            &["HTTPRoute"]
        };

        // HTTPRoute, and GRPCRoute when served, are the kinds KSBH serves. Any
        // other kind asked for is invalid.
        let kinds = listener
            .allowed_routes
            .as_ref()
            .and_then(|allowed| allowed.kinds.as_deref())
            .filter(|kinds| !kinds.is_empty());
        let is_route = |group: Option<&str>, kind: &str| {
            group.is_none_or(|group| group == GATEWAY_API_GROUP) && served_kinds.contains(&kind)
        };
        let routes_allowed = kinds.is_none_or(|kinds| {
            kinds
                .iter()
                .any(|kind| is_route(kind.group.as_deref(), &kind.kind))
        });
        let invalid_kind = kinds.and_then(|kinds| {
            kinds
                .iter()
                .find(|kind| !is_route(kind.group.as_deref(), &kind.kind))
        });

        let resolved = match invalid_kind {
            Some(kind) => Err((
                "InvalidRouteKinds",
                format!("KSBH does not serve routes of kind {}", kind.kind),
            )),
            None => certificates::listener_refs(gateway, listener, secrets, refused),
        };
        let attached = routes
            .iter()
            .filter(|route| {
                let labels = route
                    .metadata
                    .namespace
                    .as_ref()
                    .and_then(|route_namespace| namespace_labels.get(route_namespace))
                    .unwrap_or(&no_labels);
                route.spec.parent_refs.iter().flatten().any(|parent| {
                    attach::parent_gateway(route, parent) == Some(gateway_ref)
                        && attach::listeners(route, parent, gateway, labels).is_ok_and(|attached| {
                            attached.iter().any(|found| found.name == listener.name)
                        })
                })
            })
            .count();

        let (accepted_reason, accepted_message) = if supported {
            ("Accepted", "")
        } else {
            (
                "UnsupportedProtocol",
                "KSBH serves HTTP and HTTPS listeners only",
            )
        };
        let (resolved_reason, resolved_message) = match &resolved {
            Ok(()) => ("ResolvedRefs", ""),
            Err((reason, message)) => (*reason, message.as_str()),
        };
        let programmed = supported && resolved.is_ok();

        let mut conditions = vec![
            status::condition(
                "Accepted",
                supported,
                accepted_reason,
                accepted_message,
                generation,
                previous,
            ),
            status::condition(
                "ResolvedRefs",
                resolved.is_ok(),
                resolved_reason,
                resolved_message,
                generation,
                previous,
            ),
            status::condition(
                "Programmed",
                programmed,
                if programmed { "Programmed" } else { "Invalid" },
                "",
                generation,
                previous,
            ),
        ];
        conditions.extend(
            previous
                .iter()
                .filter(|condition| !OWN_CONDITIONS.contains(&condition.type_.as_str()))
                .cloned(),
        );

        let supported_kinds = if supported && routes_allowed {
            served_kinds
                .iter()
                .filter(|kind| {
                    kinds.is_none_or(|kinds| kinds.iter().any(|found| found.kind == **kind))
                })
                .map(|kind| GatewayStatusListenersSupportedKinds {
                    group: Some(GATEWAY_API_GROUP.to_string()),
                    kind: (*kind).to_string(),
                })
                .collect()
        } else {
            Vec::new()
        };

        listeners.push(GatewayStatusListeners {
            name: listener.name.clone(),
            attached_routes: i32::try_from(attached).unwrap_or(i32::MAX),
            supported_kinds: Some(supported_kinds),
            conditions,
        });
    }

    listeners
}
