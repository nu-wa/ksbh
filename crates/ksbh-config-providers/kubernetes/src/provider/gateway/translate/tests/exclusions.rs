use gateway_api::grpcroutes::GrpcRoute;

use super::*;
use crate::provider::gateway::grpc::RouteObject;

/// A route with one rule that answers on `/`, and the exclusion annotation when given.
fn route(annotation: Option<&str>) -> HttpRoute {
    let mut route = http_route(vec![HttpRouteRules {
        backend_refs: Some(vec![backend("web")]),
        ..Default::default()
    }]);
    route.metadata.annotations = annotation.map(|value| {
        BTreeMap::from([(
            constants::KSBH_ANNOTATION_EXCLUDED_MODULES.to_string(),
            value.to_string(),
        )])
    });
    route
}

/// The modules each route built for `route` excludes.
fn disabled(route: &HttpRoute) -> Vec<Vec<String>> {
    routes(
        route,
        "apps",
        &[(exact("a.example.com"), RouteScheme::Any)],
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .0
    .into_iter()
    .map(|route| route.modules.disabled)
    .collect()
}

#[test]
fn a_route_without_the_annotation_only_skips_the_redirect() {
    assert_eq!(disabled(&route(None)), vec![strings(&["https-redirect"])]);
}

#[test]
fn the_annotation_excludes_modules_next_to_the_redirect() {
    assert_eq!(
        disabled(&route(Some("private-only, scanner"))),
        vec![strings(&["https-redirect", "private-only", "scanner"])]
    );
}

#[test]
fn every_rule_of_the_route_excludes_them() {
    let mut route = http_route(vec![
        HttpRouteRules {
            backend_refs: Some(vec![backend("web")]),
            matches: Some(vec![path("/a", HttpRouteRulesMatchesPathType::PathPrefix)]),
            ..Default::default()
        },
        HttpRouteRules {
            backend_refs: Some(vec![backend("api")]),
            matches: Some(vec![path("/b", HttpRouteRulesMatchesPathType::Exact)]),
            ..Default::default()
        },
    ]);
    route.metadata.annotations = Some(BTreeMap::from([(
        constants::KSBH_ANNOTATION_EXCLUDED_MODULES.to_string(),
        "private-only".to_string(),
    )]));

    let found = disabled(&route);

    assert_eq!(found.len(), 2);
    assert!(
        found
            .iter()
            .all(|list| list.contains(&"private-only".to_string()))
    );
}

#[test]
fn the_redirect_is_not_listed_twice() {
    assert_eq!(
        disabled(&route(Some("https-redirect"))),
        vec![strings(&["https-redirect"])]
    );
}

#[test]
fn a_name_that_is_no_module_is_kept_and_does_nothing() {
    // The runtime ignores a name without a module, so a typo excludes nothing.
    assert_eq!(
        disabled(&route(Some("privat-only"))),
        vec![strings(&["https-redirect", "privat-only"])]
    );
}

#[test]
fn an_unusable_value_excludes_nothing() {
    for value in ["", "private-only,", "private-only,,scanner"] {
        assert_eq!(
            disabled(&route(Some(value))),
            vec![strings(&["https-redirect"])],
            "{value:?}"
        );
    }
}

#[test]
fn naming_a_module_on_a_rule_still_wins_over_excluding_it() {
    let mut route = route(Some("limit"));
    if let Some(rules) = route.spec.rules.as_mut() {
        for rule in rules {
            rule.filters = Some(vec![HttpRouteRulesFilters {
                r#type: HttpRouteRulesFiltersType::ExtensionRef,
                extension_ref: Some(HttpRouteRulesFiltersExtensionRef {
                    group: "modules.ksbh.rs".to_string(),
                    kind: "ModuleConfiguration".to_string(),
                    name: "limit".to_string(),
                }),
                ..Default::default()
            }]);
        }
    }

    let built = routes(
        &route,
        "apps",
        &[(exact("a.example.com"), RouteScheme::Any)],
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .0;

    // Both lists name it, and the runtime lets a module that is enabled run.
    assert!(
        built
            .iter()
            .all(|route| route.modules.enabled == strings(&["limit"]))
    );
    assert!(
        built
            .iter()
            .all(|route| route.modules.disabled.contains(&"limit".to_string()))
    );
}

#[test]
fn a_grpc_route_keeps_the_annotation_when_it_becomes_an_http_route() {
    let grpc: Option<GrpcRoute> = serde_json::from_value(serde_json::json!({
        "apiVersion": "gateway.networking.k8s.io/v1",
        "kind": "GRPCRoute",
        "metadata": {
            "name": "echo",
            "namespace": "apps",
            "annotations": {"ksbh.rs/excluded-modules": "private-only"},
        },
        "spec": {
            "parentRefs": [{"name": "gw"}],
            "hostnames": ["a.example.com"],
            "rules": [{"backendRefs": [{"name": "web", "port": 9000}]}],
        },
    }))
    .ok();
    let http = grpc.as_ref().and_then(RouteObject::as_http);

    assert_eq!(
        http.as_deref().map(disabled),
        Some(vec![strings(&["https-redirect", "private-only"])])
    );
    assert_eq!(
        http.as_deref()
            .and_then(|route| route.metadata.annotations.as_ref())
            .and_then(|annotations| annotations.get("ksbh.rs/route-kind"))
            .map(String::as_str),
        Some("GRPCRoute")
    );
}
