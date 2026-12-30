use ::std::collections::{BTreeMap, HashSet};

use gateway_api::{
    backendtlspolicies::BackendTlsPolicy,
    httproutes::{
        HttpRoute, HttpRouteRulesBackendRefs, HttpRouteRulesFiltersRequestMirrorBackendRef,
        HttpRouteRulesMatches, HttpRouteRulesMatchesPathType,
    },
};
use k8s_openapi::api::{core::v1::Service, networking::v1::ServiceBackendPort};
use ksbh_core::{
    constants,
    routing::{
        BackendFilters, HostMatch, ModuleSelection, PathType, RouteConditions, RouteDefinition,
        RouteScheme, RouteTargetDefinition, ServiceDefinition,
    },
};

use super::exclusions;
use crate::provider::shared::{self, normalize_host};

mod backend_tls;
mod filters;
mod matching;

pub(super) use backend_tls::{Refusal, policy_tls};

/// The BackendTLSPolicies of one namespace, oldest first, and the `ca.crt` of
/// the ConfigMaps and Secrets they name, by kind and name.
#[derive(Default)]
pub(super) struct BackendTls {
    pub policies: Vec<BackendTlsPolicy>,
    pub cas: BTreeMap<(String, String), String>,
}

/// Whether a backendRef names KSBH's static files, `{group: ksbh.rs, kind: Static, name: default}`,
/// as the resource backend of an Ingress does.
pub(super) fn static_backend(backend: &HttpRouteRulesBackendRefs) -> bool {
    backend.group.as_deref() == Some(constants::KSBH_STATIC_API_GROUP)
        && backend.kind.as_deref() == Some(constants::KSBH_STATIC_KIND)
        && backend.name == constants::KSBH_STATIC_NAME
}

/// Namespace and name of each Service an HTTPRoute routes to. A Service can
/// appear more than once. Mirrors count.
pub(super) fn service_names(route: &HttpRoute) -> impl Iterator<Item = (&str, &str)> {
    let rules = route.spec.rules.iter().flatten();
    let backends = rules.clone().flat_map(|rule| {
        rule.backend_refs.iter().flatten().map(|backend| {
            let reference = (&backend.group, &backend.kind, &backend.namespace);
            (reference, backend.name.as_str())
        })
    });
    let mirrors = rules
        .flat_map(|rule| rule.filters.iter().flatten())
        .filter_map(|filter| filter.request_mirror.as_ref())
        .map(|mirror| {
            let backend = &mirror.backend_ref;
            let reference = (&backend.group, &backend.kind, &backend.namespace);
            (reference, backend.name.as_str())
        });

    backends
        .chain(mirrors)
        .filter(|((group, kind, _), _)| {
            group.as_deref().is_none_or(str::is_empty)
                && kind.as_deref().is_none_or(|kind| kind == "Service")
        })
        .filter_map(|((_, _, namespace), name)| {
            let namespace = namespace
                .as_deref()
                .or(route.metadata.namespace.as_deref())?;
            Some((namespace, name))
        })
}

/// The hosts an HTTPRoute serves on the listeners it attached to, each with
/// the scheme of those listeners. A listener hostname of `None` accepts any
/// host. A host reached through both an HTTP and an HTTPS listener serves both
/// schemes. An empty result means the route's hostnames match no listener.
pub(super) fn hosts(
    route_hostnames: &[String],
    listeners: &[(Option<String>, RouteScheme)],
) -> Vec<(HostMatch, RouteScheme)> {
    let mut hosts = Vec::new();

    for (listener, scheme) in listeners {
        let listener = listener.as_deref().map(normalize_host);
        let matched: Vec<String> = match (&listener, route_hostnames.is_empty()) {
            (None, true) => {
                add_host(&mut hosts, HostMatch::Any, *scheme);
                continue;
            }
            (Some(listener), true) => vec![listener.clone()],
            (_, false) => route_hostnames
                .iter()
                .map(|host| normalize_host(host))
                .filter_map(|host| match &listener {
                    None => Some(host),
                    Some(listener) if *listener == host => Some(host),
                    Some(listener) if wildcard_covers(listener, &host) => Some(host),
                    Some(listener) if wildcard_covers(&host, listener) => Some(listener.clone()),
                    Some(_) => None,
                })
                .collect(),
        };

        for host in matched {
            let host = if host.starts_with("*.") {
                HostMatch::Suffix(host)
            } else {
                HostMatch::Exact(host)
            };
            add_host(&mut hosts, host, *scheme);
        }
    }

    hosts
}

/// Builds the routes of an HTTPRoute for `hosts`. A rule with a filter or
/// backendRefs KSBH does not support yet keeps its paths and answers 500, so
/// its requests never reach another rule. A match on a regular expression is
/// dropped. The second value says what was unsupported. Within the route, the
/// first rule wins a duplicate host, path, and conditions. `services` holds,
/// per namespace, the Services the route may use: one missing from it answers
/// 500, as the Gateway API asks for an invalid backendRef. `backend_tls`
/// holds, per namespace, the BackendTLSPolicies; a backendRef whose policy
/// KSBH cannot follow answers 500. The names in the route's
/// `ksbh.rs/excluded-modules` annotation are excluded from every rule, as on
/// an Ingress; a value that cannot be read excludes nothing.
pub(super) fn routes(
    route: &HttpRoute,
    namespace: &str,
    hosts: &[(HostMatch, RouteScheme)],
    services: &BTreeMap<String, BTreeMap<String, Service>>,
    backend_tls: &BTreeMap<String, BackendTls>,
) -> (Vec<RouteDefinition>, Vec<String>) {
    let grpc = super::grpc::route_kind(route) == "GRPCRoute";
    let mut disabled = vec![constants::KSBH_HTTPS_REDIRECT.to_string()];
    for name in exclusions::excluded_modules(route).unwrap_or_default() {
        if !disabled.contains(&name) {
            disabled.push(name);
        }
    }
    let no_services = BTreeMap::new();
    let no_tls = BackendTls::default();
    let mut routes = Vec::new();
    let mut skipped = Vec::new();
    let mut seen: HashSet<(HostMatch, String, PathType, RouteConditions)> = HashSet::new();
    let unavailable = RouteTargetDefinition::Service(ServiceDefinition {
        endpoint: None,
        tls: None,
        http2: false,
        invalid: true,
        filters: Default::default(),
    });

    for (index, rule) in route.spec.rules.iter().flatten().enumerate() {
        // A mirror speaks plain HTTP: no BackendTLSPolicy applies to it.
        let mirror_target = |backend: &HttpRouteRulesFiltersRequestMirrorBackendRef| {
            let backend_namespace = backend.namespace.as_deref().unwrap_or(namespace);
            let port = backend.port.map(|number| ServiceBackendPort {
                name: None,
                number: Some(number),
            });
            shared::service_target(
                services.get(backend_namespace).unwrap_or(&no_services),
                backend_namespace,
                &backend.name,
                port.as_ref(),
                None,
            )
        };
        let filters =
            filters::rule_filters(rule.filters.as_deref().unwrap_or_default(), &mirror_target);
        let supported = filters.is_some();
        let (enabled, route_filters) = filters.unwrap_or_default();

        // An HTTP listener serves HTTP: the built-in redirect runs only when a
        // RequestRedirect asks for it, or when `proxy.https_redirect` is
        // enforced.
        let modules = ModuleSelection {
            enabled,
            disabled: disabled.clone(),
        };

        // Services without backendRef filters. A rule without backendRefs
        // answers 500. Several share the requests by weight, 1 when left out.
        // A rule whose only backendRef is the static files serves them, and its backendRef may
        // have no filters. The Services below are then none.
        let all_backends = rule.backend_refs.as_deref().unwrap_or_default();
        let static_files = matches!(all_backends, [only]
            if static_backend(only) && only.filters.as_deref().is_none_or(<[_]>::is_empty));
        let backends = if static_files { &[] } else { all_backends };
        let backend_filters: Vec<_> = backends
            .iter()
            .map(|backend| {
                filters::backend_filters(
                    backend.filters.as_deref().unwrap_or_default(),
                    &mirror_target,
                )
            })
            .collect();
        let services_only = backends
            .iter()
            .zip(&backend_filters)
            .all(|(backend, filters)| {
                backend.group.as_deref().is_none_or(str::is_empty)
                    && backend.kind.as_deref().is_none_or(|kind| kind == "Service")
                    && filters.is_some()
            });
        let weighted: Vec<_> = backends
            .iter()
            .zip(&backend_filters)
            .map(|(backend, own_filters)| {
                let port = backend.port.map(|number| ServiceBackendPort {
                    name: None,
                    number: Some(number),
                });
                let backend_namespace = backend.namespace.as_deref().unwrap_or(namespace);
                let namespace_services = services.get(backend_namespace).unwrap_or(&no_services);
                let namespace_tls = backend_tls.get(backend_namespace).unwrap_or(&no_tls);
                let tls = backend_tls::upstream_tls(
                    namespace_tls,
                    namespace_services.get(&backend.name),
                    &backend.name,
                    backend.port,
                );
                let mut service = match tls {
                    Ok(tls) => shared::service_target(
                        namespace_services,
                        backend_namespace,
                        &backend.name,
                        port.as_ref(),
                        tls.as_ref(),
                    ),
                    Err(reason) => {
                        skipped.push(format!(
                            "rule {index}: backendRef {}: {reason}, answers 500",
                            backend.name
                        ));
                        ServiceDefinition {
                            endpoint: None,
                            tls: None,
                            http2: false,
                            invalid: true,
                            filters: Default::default(),
                        }
                    }
                };
                service.invalid = service.endpoint.is_none();
                // gRPC is HTTP/2, whatever the Service says about its port.
                service.http2 |= grpc && service.endpoint.is_some();
                service.filters = own_filters
                    .clone()
                    .filter(|own| *own != BackendFilters::default())
                    .map(Box::new);
                let weight = u32::try_from(backend.weight.unwrap_or(1)).unwrap_or_default();
                (service, weight)
            })
            .collect();

        let target = match weighted.as_slice() {
            _ if static_files => Some(RouteTargetDefinition::Static {
                list_directory: None,
            }),
            _ if !services_only => None,
            [] => Some(unavailable.clone()),
            [(service, weight)] if *weight > 0 => {
                Some(RouteTargetDefinition::Service(service.clone()))
            }
            _ => Some(RouteTargetDefinition::Weighted(weighted.clone())),
        };

        let target = match (supported, target) {
            (true, Some(target)) => target,
            _ => {
                skipped.push(format!(
                    "rule {index}: unsupported filter or backendRefs, answers 500"
                ));
                unavailable.clone()
            }
        };

        let default_match = [HttpRouteRulesMatches::default()];
        let matches = rule
            .matches
            .as_deref()
            .filter(|matches| !matches.is_empty());

        for path_match in matches.unwrap_or(&default_match) {
            let (conditions, exact) = matching::conditions(path_match);

            let path = path_match.path.as_ref();
            let path_type = match path.and_then(|path| path.r#type.as_ref()) {
                _ if !exact => None,
                None | Some(HttpRouteRulesMatchesPathType::PathPrefix) => Some(PathType::Prefix),
                Some(HttpRouteRulesMatchesPathType::Exact) => Some(PathType::Exact),
                Some(HttpRouteRulesMatchesPathType::RegularExpression) => Some(PathType::Regex),
            };

            let Some(path_type) = path_type else {
                skipped.push(format!("rule {index}: unsupported match dropped"));
                continue;
            };

            let path = path
                .and_then(|path| path.value.clone())
                .unwrap_or_else(|| "/".to_string());

            for (host, scheme) in hosts {
                if !seen.insert((
                    host.clone(),
                    path.clone(),
                    path_type.clone(),
                    conditions.clone(),
                )) {
                    continue;
                }

                routes.push(RouteDefinition {
                    host: host.clone(),
                    path: path.clone(),
                    path_type: path_type.clone(),
                    scheme: *scheme,
                    conditions: conditions.clone(),
                    target: target.clone(),
                    modules: modules.clone(),
                    filters: route_filters.clone(),
                });
            }
        }
    }

    (routes, skipped)
}

/// Whether `wildcard` (`*.example.com`) covers `host`, which may itself be a
/// more specific wildcard. Matches one or more labels, as the Gateway API does.
fn wildcard_covers(wildcard: &str, host: &str) -> bool {
    let Some(suffix) = wildcard.strip_prefix('*') else {
        return false;
    };

    suffix.starts_with('.') && host.len() > suffix.len() && host.ends_with(suffix)
}

/// Adds a host for a scheme. A host already there for the other scheme now
/// serves both.
fn add_host(hosts: &mut Vec<(HostMatch, RouteScheme)>, host: HostMatch, scheme: RouteScheme) {
    match hosts.iter_mut().find(|(known, _)| *known == host) {
        Some((_, known)) if *known != scheme => *known = RouteScheme::Any,
        Some(_) => {}
        None => hosts.push((host, scheme)),
    }
}

#[cfg(test)]
mod tests;
