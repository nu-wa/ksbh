use ::std::borrow::Cow;

use gateway_api::{grpcroutes::GrpcRoute, httproutes::HttpRoute};
use k8s_openapi::serde::{Serialize, de::DeserializeOwned};

/// The annotation that marks an HTTPRoute as the translation of a GRPCRoute.
const ROUTE_KIND_ANNOTATION: &str = "ksbh.rs/route-kind";

/// A route object KSBH serves: an HTTPRoute, or a GRPCRoute translated to the
/// HTTPRoute it amounts to, so that both share one implementation.
pub(super) trait RouteObject:
    kube::Resource<DynamicType = (), Scope = k8s_openapi::NamespaceResourceScope>
    + Clone
    + DeserializeOwned
    + Serialize
    + ::std::fmt::Debug
    + Send
    + Sync
    + 'static
{
    /// The route as an HTTPRoute, or `None` when it cannot be translated.
    fn as_http(&self) -> Option<Cow<'_, HttpRoute>>;
}

impl RouteObject for HttpRoute {
    fn as_http(&self) -> Option<Cow<'_, HttpRoute>> {
        Some(Cow::Borrowed(self))
    }
}

impl RouteObject for GrpcRoute {
    /// A match on a service and method is the path `/service/method`; on a
    /// service alone, the prefix `/service`. Any other match is a regular
    /// expression over the path.
    fn as_http(&self) -> Option<Cow<'_, HttpRoute>> {
        let mut value = serde_json::to_value(self).ok()?;

        for rule in value
            .pointer_mut("/spec/rules")
            .and_then(serde_json::Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(object) = rule.as_object_mut() {
                object.remove("sessionPersistence");
            }

            let matches = rule.get("matches").and_then(serde_json::Value::as_array);
            let converted: Vec<serde_json::Value> = matches
                .into_iter()
                .flatten()
                .map(|found| {
                    let text = |key: &str| {
                        found
                            .pointer(&format!("/method/{key}"))
                            .and_then(serde_json::Value::as_str)
                    };
                    let exact = found
                        .pointer("/method/type")
                        .and_then(serde_json::Value::as_str)
                        .is_none_or(|kind| kind == "Exact");
                    let path = match (found.get("method"), exact, text("service"), text("method")) {
                        (None, ..) => serde_json::json!({"type": "PathPrefix", "value": "/"}),
                        (_, true, Some(service), Some(method)) => {
                            serde_json::json!({"type": "Exact", "value": format!("/{service}/{method}")})
                        }
                        (_, true, Some(service), None) => {
                            serde_json::json!({"type": "PathPrefix", "value": format!("/{service}")})
                        }
                        // A method alone, written as text, is any service.
                        (_, true, None, Some(method)) => {
                            let value = format!("/[^/]+/{}", regex::escape(method));
                            serde_json::json!({"type": "RegularExpression", "value": value})
                        }
                        // Both are patterns; one left out is any.
                        _ => {
                            let value = format!(
                                "/{}/{}",
                                text("service").unwrap_or("[^/]+"),
                                text("method").unwrap_or("[^/]+")
                            );
                            serde_json::json!({"type": "RegularExpression", "value": value})
                        }
                    };

                    match found.get("headers") {
                        Some(headers) => serde_json::json!({"path": path, "headers": headers}),
                        None => serde_json::json!({"path": path}),
                    }
                })
                .collect();

            if let Some(object) = rule.as_object_mut()
                && object.contains_key("matches")
            {
                object.insert("matches".to_string(), converted.into());
            }
        }

        let metadata = value.get_mut("metadata")?.as_object_mut()?;
        metadata
            .entry("annotations")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()?
            .insert(ROUTE_KIND_ANNOTATION.to_string(), "GRPCRoute".into());

        serde_json::from_value(value).ok().map(Cow::Owned)
    }
}

/// The kind of route an HTTPRoute stands for.
pub(super) fn route_kind(route: &HttpRoute) -> &'static str {
    let grpc = route
        .metadata
        .annotations
        .as_ref()
        .is_some_and(|annotations| annotations.contains_key(ROUTE_KIND_ANNOTATION));

    if grpc { "GRPCRoute" } else { "HTTPRoute" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grpc_route(rules: serde_json::Value) -> Option<GrpcRoute> {
        serde_json::from_value(serde_json::json!({
            "apiVersion": "gateway.networking.k8s.io/v1",
            "kind": "GRPCRoute",
            "metadata": {"name": "echo", "namespace": "apps"},
            "spec": {"parentRefs": [{"name": "gw"}], "hostnames": ["a.example.com"], "rules": rules},
        }))
        .ok()
    }

    #[test]
    fn methods_become_paths_and_the_route_is_marked() {
        let route = grpc_route(serde_json::json!([
            {
                "matches": [
                    {"method": {"service": "echo.Echo", "method": "Ping"}},
                    {"method": {"service": "echo.Echo"}},
                    {"method": {"method": "Ping"}},
                    {"method": {"type": "RegularExpression", "service": "echo\\..*"}},
                    {"headers": [{"name": "x-a", "value": "1"}]},
                ],
                "backendRefs": [{"name": "web", "port": 9000}],
            },
            {"backendRefs": [{"name": "web", "port": 9000}]},
        ]));
        let http = route.as_ref().and_then(RouteObject::as_http);
        let rules = http
            .as_ref()
            .and_then(|http| http.spec.rules.as_ref())
            .cloned()
            .unwrap_or_default();
        let paths: Vec<_> = rules
            .first()
            .and_then(|rule| rule.matches.as_ref())
            .into_iter()
            .flatten()
            .map(|found| found.path.as_ref().and_then(|path| path.value.clone()))
            .collect();

        assert_eq!(
            paths,
            vec![
                Some("/echo.Echo/Ping".to_string()),
                Some("/echo.Echo".to_string()),
                Some("/[^/]+/Ping".to_string()),
                Some("/echo\\..*/[^/]+".to_string()),
                Some("/".to_string()),
            ]
        );
        assert!(rules.get(1).is_some_and(|rule| rule.matches.is_none()));
        assert_eq!(http.as_deref().map(route_kind), Some("GRPCRoute"));
    }
}
