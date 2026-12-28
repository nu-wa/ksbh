use ::std::collections::BTreeMap;

use gateway_api::{
    gateways::{Gateway, GatewayListeners, GatewayListenersAllowedRoutesNamespacesFrom},
    httproutes::{HttpRoute, HttpRouteParentRefs},
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{LabelSelector, LabelSelectorRequirement};
use kube::{
    Resource,
    core::{Selector, SelectorExt},
};

use ksbh_core::routing::RouteScheme;

use super::translate;

/// Why an HTTPRoute does not attach to a Gateway, named as the Gateway API
/// reasons for the route's `Accepted` condition.
pub(super) enum Refusal {
    NoMatchingParent,
    NotAllowedByListeners,
    NoMatchingListenerHostname,
}

impl Refusal {
    pub(super) fn reason(&self) -> &'static str {
        match self {
            Self::NoMatchingParent => "NoMatchingParent",
            Self::NotAllowedByListeners => "NotAllowedByListeners",
            Self::NoMatchingListenerHostname => "NoMatchingListenerHostname",
        }
    }
}

/// The namespace and name of the Gateway a parentRef points to. `None` when it
/// points to another kind.
pub(super) fn parent_gateway<'a>(
    route: &'a HttpRoute,
    parent: &'a HttpRouteParentRefs,
) -> Option<(&'a str, &'a str)> {
    let gateway_group = parent
        .group
        .as_deref()
        .is_none_or(|group| group == Gateway::group(&()));
    let gateway_kind = parent
        .kind
        .as_deref()
        .is_none_or(|kind| kind == Gateway::kind(&()));
    let namespace = parent
        .namespace
        .as_deref()
        .or(route.metadata.namespace.as_deref())?;

    (gateway_group && gateway_kind).then_some((namespace, parent.name.as_str()))
}

/// The listeners of `gateway` that `route` attaches to through `parent`, or
/// why it attaches to none. Checks, in order: section name, port, and protocol;
/// allowed kinds and namespaces; then hostnames. `namespace_labels` are the
/// labels of the route's namespace, for listeners that select namespaces.
pub(super) fn listeners<'g>(
    route: &HttpRoute,
    parent: &HttpRouteParentRefs,
    gateway: &'g Gateway,
    namespace_labels: &BTreeMap<String, String>,
) -> Result<Vec<&'g GatewayListeners>, Refusal> {
    let route_namespace = route.metadata.namespace.as_deref();
    let gateway_namespace = gateway.metadata.namespace.as_deref();

    let candidates: Vec<&GatewayListeners> = gateway
        .spec
        .listeners
        .iter()
        .filter(|listener| {
            parent
                .section_name
                .as_deref()
                .is_none_or(|section| section == listener.name)
                && parent.port.is_none_or(|port| port == listener.port)
                && matches!(listener.protocol.as_str(), "HTTP" | "HTTPS")
        })
        .collect();

    if candidates.is_empty() {
        return Err(Refusal::NoMatchingParent);
    }

    let allowed: Vec<&GatewayListeners> = candidates
        .into_iter()
        .filter(|listener| {
            let allowed_routes = listener.allowed_routes.as_ref();
            let kind = allowed_routes
                .and_then(|allowed| allowed.kinds.as_deref())
                .filter(|kinds| !kinds.is_empty())
                .is_none_or(|kinds| {
                    kinds.iter().any(|kind| {
                        kind.kind == super::grpc::route_kind(route)
                            && kind
                                .group
                                .as_deref()
                                .is_none_or(|group| group == HttpRoute::group(&()))
                    })
                });
            let namespaces = allowed_routes.and_then(|allowed| allowed.namespaces.as_ref());
            let namespace = match namespaces.and_then(|namespaces| namespaces.from.as_ref()) {
                None | Some(GatewayListenersAllowedRoutesNamespacesFrom::Same) => {
                    route_namespace == gateway_namespace
                }
                Some(GatewayListenersAllowedRoutesNamespacesFrom::All) => true,
                // A missing or invalid selector allows no namespace.
                Some(GatewayListenersAllowedRoutesNamespacesFrom::Selector) => namespaces
                    .and_then(|namespaces| namespaces.selector.clone())
                    .and_then(|selector| {
                        let expressions = selector.match_expressions.map(|expressions| {
                            expressions
                                .into_iter()
                                .map(|expression| LabelSelectorRequirement {
                                    key: expression.key,
                                    operator: expression.operator,
                                    values: expression.values,
                                })
                                .collect()
                        });
                        Selector::try_from(LabelSelector {
                            match_labels: selector.match_labels,
                            match_expressions: expressions,
                        })
                        .ok()
                    })
                    .is_some_and(|selector| selector.matches(namespace_labels)),
            };

            kind && namespace
        })
        .collect();

    if allowed.is_empty() {
        return Err(Refusal::NotAllowedByListeners);
    }

    let route_hostnames = route.spec.hostnames.as_deref().unwrap_or_default();
    let matching: Vec<&GatewayListeners> = allowed
        .into_iter()
        .filter(|listener| {
            let listener = (listener.hostname.clone(), RouteScheme::Any);
            !translate::hosts(route_hostnames, &[listener]).is_empty()
        })
        .collect();

    if matching.is_empty() {
        return Err(Refusal::NoMatchingListenerHostname);
    }

    Ok(matching)
}

#[cfg(test)]
mod tests {
    use gateway_api::{
        gateways::{
            GatewayListenersAllowedRoutes, GatewayListenersAllowedRoutesNamespaces,
            GatewayListenersAllowedRoutesNamespacesSelector, GatewaySpec,
        },
        httproutes::HttpRouteSpec,
    };

    use super::*;

    fn gateway(listeners: Vec<GatewayListeners>) -> Gateway {
        let mut gateway = Gateway::new(
            "edge",
            GatewaySpec {
                gateway_class_name: "ksbh".to_string(),
                listeners,
                ..Default::default()
            },
        );
        gateway.metadata.namespace = Some("infra".to_string());
        gateway
    }

    fn listener(name: &str, hostname: Option<&str>, from_all: bool) -> GatewayListeners {
        GatewayListeners {
            name: name.to_string(),
            protocol: "HTTP".to_string(),
            port: 80,
            hostname: hostname.map(str::to_string),
            allowed_routes: from_all.then(|| GatewayListenersAllowedRoutes {
                namespaces: Some(GatewayListenersAllowedRoutesNamespaces {
                    from: Some(GatewayListenersAllowedRoutesNamespacesFrom::All),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn route(namespace: &str, hostnames: &[&str], section: Option<&str>) -> HttpRoute {
        let mut route = HttpRoute::new(
            "web",
            HttpRouteSpec {
                hostnames: Some(hostnames.iter().map(|host| host.to_string()).collect()),
                parent_refs: Some(vec![HttpRouteParentRefs {
                    name: "edge".to_string(),
                    namespace: Some("infra".to_string()),
                    section_name: section.map(str::to_string),
                    ..Default::default()
                }]),
                ..Default::default()
            },
        );
        route.metadata.namespace = Some(namespace.to_string());
        route
    }

    /// The names of the attached listeners, or the refusal reason.
    fn outcome(route: &HttpRoute, gateway: &Gateway) -> Result<Vec<String>, &'static str> {
        let Some(parent) = route.spec.parent_refs.iter().flatten().next() else {
            return Err("no parentRef");
        };

        let labels = BTreeMap::from([("team".to_string(), "shop".to_string())]);

        listeners(route, parent, gateway, &labels)
            .map(|found| found.iter().map(|listener| listener.name.clone()).collect())
            .map_err(|refusal| refusal.reason())
    }

    #[test]
    fn a_route_attaches_to_the_listeners_whose_hostname_matches() {
        let gateway = gateway(vec![
            listener("any", None, true),
            listener("shop", Some("shop.example.com"), true),
            listener("blog", Some("blog.example.com"), true),
        ]);

        assert_eq!(
            outcome(&route("apps", &["shop.example.com"], None), &gateway),
            Ok(vec!["any".to_string(), "shop".to_string()])
        );
    }

    #[test]
    fn refusals_name_the_first_check_that_failed() {
        let gateway = gateway(vec![
            listener("same-only", None, false),
            listener("shop", Some("shop.example.com"), true),
        ]);

        assert_eq!(
            outcome(&route("apps", &[], Some("missing")), &gateway),
            Err("NoMatchingParent")
        );
        assert_eq!(
            outcome(&route("apps", &[], Some("same-only")), &gateway),
            Err("NotAllowedByListeners")
        );
        assert_eq!(
            outcome(
                &route("apps", &["blog.example.com"], Some("shop")),
                &gateway
            ),
            Err("NoMatchingListenerHostname")
        );
        assert_eq!(
            outcome(&route("infra", &[], Some("same-only")), &gateway),
            Ok(vec!["same-only".to_string()])
        );
    }

    #[test]
    fn a_selector_allows_routes_from_namespaces_with_matching_labels() {
        let selecting = |labels: &[(&str, &str)]| {
            let mut listener = listener("selected", None, false);
            listener.allowed_routes = Some(GatewayListenersAllowedRoutes {
                namespaces: Some(GatewayListenersAllowedRoutesNamespaces {
                    from: Some(GatewayListenersAllowedRoutesNamespacesFrom::Selector),
                    selector: Some(GatewayListenersAllowedRoutesNamespacesSelector {
                        match_labels: Some(
                            labels
                                .iter()
                                .map(|(key, value)| (key.to_string(), value.to_string()))
                                .collect(),
                        ),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            });
            gateway(vec![listener])
        };

        assert_eq!(
            outcome(&route("apps", &[], None), &selecting(&[("team", "shop")])),
            Ok(vec!["selected".to_string()])
        );
        assert_eq!(
            outcome(&route("apps", &[], None), &selecting(&[("team", "blog")])),
            Err("NotAllowedByListeners")
        );
    }
}
