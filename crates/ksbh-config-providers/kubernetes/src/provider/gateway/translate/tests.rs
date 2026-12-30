use gateway_api::httproutes::{
    HttpRouteRules, HttpRouteRulesBackendRefs, HttpRouteRulesFilters,
    HttpRouteRulesFiltersExtensionRef, HttpRouteRulesFiltersRequestRedirect,
    HttpRouteRulesFiltersRequestRedirectScheme, HttpRouteRulesFiltersType,
    HttpRouteRulesMatchesHeaders, HttpRouteRulesMatchesHeadersType, HttpRouteRulesMatchesMethod,
    HttpRouteRulesMatchesPath, HttpRouteRulesMatchesQueryParams,
    HttpRouteRulesMatchesQueryParamsType, HttpRouteSpec,
};

use super::*;

mod backends;
mod exclusions;
mod static_files;

fn exact(host: &str) -> HostMatch {
    HostMatch::Exact(host.to_string())
}

fn wildcard(host: &str) -> HostMatch {
    HostMatch::Suffix(host.to_string())
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn backend(name: &str) -> HttpRouteRulesBackendRefs {
    HttpRouteRulesBackendRefs {
        name: name.to_string(),
        port: Some(80),
        ..Default::default()
    }
}
fn path(value: &str, path_type: HttpRouteRulesMatchesPathType) -> HttpRouteRulesMatches {
    HttpRouteRulesMatches {
        path: Some(HttpRouteRulesMatchesPath {
            r#type: Some(path_type),
            value: Some(value.to_string()),
        }),
        ..Default::default()
    }
}

fn http_route(rules: Vec<HttpRouteRules>) -> HttpRoute {
    let mut route = HttpRoute::new(
        "web",
        HttpRouteSpec {
            rules: Some(rules),
            ..Default::default()
        },
    );
    route.metadata.namespace = Some("apps".to_string());
    route
}

/// Path, path type, and enabled modules of each route built for one host.
fn summary(route: &HttpRoute) -> Vec<(String, PathType, Vec<String>)> {
    routes(
        route,
        "apps",
        &[(exact("a.example.com"), RouteScheme::Any)],
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .0
    .into_iter()
    .map(|route| (route.path, route.path_type, route.modules.enabled))
    .collect()
}

fn listener(hostname: Option<&str>, scheme: RouteScheme) -> (Option<String>, RouteScheme) {
    (hostname.map(str::to_string), scheme)
}

/// The hosts alone, for tests where every listener has the same scheme.
fn names(hosts: Vec<(HostMatch, RouteScheme)>) -> Vec<HostMatch> {
    hosts.into_iter().map(|(host, _)| host).collect()
}

#[test]
fn no_hostnames_anywhere_serves_any_host() {
    assert_eq!(
        hosts(&[], &[listener(None, RouteScheme::Http)]),
        vec![(HostMatch::Any, RouteScheme::Http)],
    );
}

#[test]
fn route_hostnames_are_intersected_with_the_listener() {
    let route = strings(&["A.example.com", "other.org", "*.b.example.com"]);
    let http = RouteScheme::Http;

    assert_eq!(
        names(hosts(&route, &[listener(Some("*.example.com"), http)])),
        vec![exact("a.example.com"), wildcard("*.b.example.com")]
    );
    assert_eq!(
        names(hosts(
            &strings(&["*.example.com"]),
            &[listener(Some("app.example.com"), http)]
        )),
        vec![exact("app.example.com")]
    );
    assert_eq!(
        names(hosts(&route, &[listener(Some("example.net"), http)])),
        Vec::new()
    );
}

#[test]
fn a_host_keeps_the_schemes_of_the_listeners_it_came_through() {
    let listeners = [
        listener(None, RouteScheme::Http),
        listener(Some("a.example.com"), RouteScheme::Https),
    ];

    assert_eq!(
        hosts(&[], &listeners),
        vec![
            (HostMatch::Any, RouteScheme::Http),
            (exact("a.example.com"), RouteScheme::Https),
        ]
    );
    assert_eq!(
        hosts(&strings(&["a.example.com"]), &listeners),
        vec![(exact("a.example.com"), RouteScheme::Any)]
    );
}

#[test]
fn only_a_redirect_to_https_turns_the_builtin_redirect_on() {
    let route = http_route(vec![
        HttpRouteRules {
            filters: Some(vec![HttpRouteRulesFilters {
                r#type: HttpRouteRulesFiltersType::RequestRedirect,
                request_redirect: Some(HttpRouteRulesFiltersRequestRedirect {
                    scheme: Some(HttpRouteRulesFiltersRequestRedirectScheme::Https),
                    status_code: Some(301),
                    ..Default::default()
                }),
                ..Default::default()
            }]),
            ..Default::default()
        },
        HttpRouteRules {
            backend_refs: Some(vec![backend("web")]),
            matches: Some(vec![path(
                "/plain",
                HttpRouteRulesMatchesPathType::PathPrefix,
            )]),
            ..Default::default()
        },
    ]);

    let (built, _) = routes(
        &route,
        "apps",
        &[(exact("a.example.com"), RouteScheme::Any)],
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    let redirects: Vec<_> = built
        .iter()
        .map(|route| (route.path.as_str(), route.modules.builtin("https-redirect")))
        .collect();

    assert_eq!(redirects, vec![("/", Some(true)), ("/plain", Some(false))]);
}

#[test]
fn a_rule_without_matches_serves_every_path() {
    let route = http_route(vec![HttpRouteRules {
        backend_refs: Some(vec![backend("web")]),
        ..Default::default()
    }]);

    assert_eq!(
        summary(&route),
        vec![("/".to_string(), PathType::Prefix, Vec::new())]
    );
}

#[test]
fn extension_refs_to_module_configurations_select_modules() {
    let route = http_route(vec![HttpRouteRules {
        backend_refs: Some(vec![backend("web")]),
        filters: Some(vec![HttpRouteRulesFilters {
            r#type: HttpRouteRulesFiltersType::ExtensionRef,
            extension_ref: Some(HttpRouteRulesFiltersExtensionRef {
                group: "modules.ksbh.rs".to_string(),
                kind: "ModuleConfiguration".to_string(),
                name: "auth".to_string(),
            }),
            ..Default::default()
        }]),
        matches: Some(vec![path("/api", HttpRouteRulesMatchesPathType::Exact)]),
        ..Default::default()
    }]);

    assert_eq!(
        summary(&route),
        vec![("/api".to_string(), PathType::Exact, strings(&["auth"]))]
    );
}

#[test]
fn unsupported_rules_answer_500() {
    let route = http_route(vec![
        HttpRouteRules {
            backend_refs: Some(vec![backend("web")]),
            filters: Some(vec![HttpRouteRulesFilters {
                r#type: HttpRouteRulesFiltersType::RequestRedirect,
                ..Default::default()
            }]),
            ..Default::default()
        },
        HttpRouteRules {
            backend_refs: Some(vec![HttpRouteRulesBackendRefs {
                kind: Some("ConfigMap".to_string()),
                ..backend("a")
            }]),
            ..Default::default()
        },
        HttpRouteRules {
            backend_refs: Some(vec![backend("web")]),
            matches: Some(vec![path(
                "/kept",
                HttpRouteRulesMatchesPathType::PathPrefix,
            )]),
            ..Default::default()
        },
    ]);

    // The two unsupported rules keep `/` (the first wins it) and answer 500.
    assert_eq!(
        summary(&route),
        vec![
            ("/".to_string(), PathType::Prefix, Vec::new()),
            ("/kept".to_string(), PathType::Prefix, Vec::new()),
        ]
    );

    let (_, skipped) = routes(
        &route,
        "apps",
        &[(exact("a.example.com"), RouteScheme::Any)],
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    assert_eq!(skipped.len(), 2, "{skipped:?}");
}

#[test]
fn exact_header_query_and_method_matches_become_conditions() {
    let header = |name: &str, value: &str| HttpRouteRulesMatchesHeaders {
        name: name.to_string(),
        r#type: None,
        value: value.to_string(),
    };
    let route = http_route(vec![HttpRouteRules {
        backend_refs: Some(vec![backend("web")]),
        matches: Some(vec![HttpRouteRulesMatches {
            // The first entry for a header name wins.
            headers: Some(vec![header("X-Canary", "yes"), header("x-canary", "no")]),
            query_params: Some(vec![HttpRouteRulesMatchesQueryParams {
                name: "debug".to_string(),
                r#type: None,
                value: "on".to_string(),
            }]),
            method: Some(HttpRouteRulesMatchesMethod::Post),
            ..path("/api", HttpRouteRulesMatchesPathType::PathPrefix)
        }]),
        ..Default::default()
    }]);

    let (built, skipped) = routes(
        &route,
        "apps",
        &[(exact("a.example.com"), RouteScheme::Any)],
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    let conditions: Vec<_> = built.iter().map(|route| route.conditions.clone()).collect();

    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(
        conditions,
        vec![RouteConditions {
            method: Some(http::Method::POST),
            headers: vec![(http::HeaderName::from_static("x-canary"), "yes".to_string())],
            query: vec![("debug".to_string(), "on".to_string())],
            ..RouteConditions::default()
        }]
    );
}

#[test]
fn regular_expressions_match_paths_headers_and_query_parameters() {
    let route = http_route(vec![HttpRouteRules {
        backend_refs: Some(vec![backend("web")]),
        matches: Some(vec![HttpRouteRulesMatches {
            headers: Some(vec![HttpRouteRulesMatchesHeaders {
                name: "X-Version".to_string(),
                r#type: Some(HttpRouteRulesMatchesHeadersType::RegularExpression),
                value: "v[0-9]+".to_string(),
            }]),
            query_params: Some(vec![HttpRouteRulesMatchesQueryParams {
                name: "id".to_string(),
                r#type: Some(HttpRouteRulesMatchesQueryParamsType::RegularExpression),
                value: "[a-f0-9]+".to_string(),
            }]),
            ..path(
                "/users/[0-9]+",
                HttpRouteRulesMatchesPathType::RegularExpression,
            )
        }]),
        ..Default::default()
    }]);
    let (built, skipped) = routes(
        &route,
        "apps",
        &[(exact("a.example.com"), RouteScheme::Any)],
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    let found: Vec<_> = built
        .iter()
        .map(|route| {
            (
                route.path.clone(),
                route.path_type.clone(),
                route.conditions.clone(),
            )
        })
        .collect();

    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(
        found,
        vec![(
            "/users/[0-9]+".to_string(),
            PathType::Regex,
            RouteConditions {
                header_patterns: vec![(
                    http::HeaderName::from_static("x-version"),
                    "v[0-9]+".to_string()
                )],
                query_patterns: vec![("id".to_string(), "[a-f0-9]+".to_string())],
                ..RouteConditions::default()
            }
        )]
    );
}

#[test]
fn headers_in_another_order_make_a_duplicate_the_first_rule_wins() {
    let rule = |names: [&str; 2]| HttpRouteRules {
        backend_refs: Some(vec![backend("web")]),
        matches: Some(vec![HttpRouteRulesMatches {
            headers: Some(
                names
                    .map(|name| HttpRouteRulesMatchesHeaders {
                        name: name.to_string(),
                        r#type: None,
                        value: "on".to_string(),
                    })
                    .to_vec(),
            ),
            ..path("/", HttpRouteRulesMatchesPathType::Exact)
        }]),
        ..Default::default()
    };
    let route = http_route(vec![rule(["x-a", "x-b"]), rule(["x-b", "x-a"])]);

    assert_eq!(summary(&route).len(), 1);
}
