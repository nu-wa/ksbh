use gateway_api::httproutes::{
    HttpRouteRulesMatches, HttpRouteRulesMatchesHeadersType, HttpRouteRulesMatchesQueryParamsType,
};
use ksbh_core::routing::RouteConditions;

/// The conditions of a match, besides its path, and whether KSBH supports all
/// of them. Values match exactly, or the whole value against a regular
/// expression. The first entry for a name wins, as the Gateway API says.
pub(super) fn conditions(path_match: &HttpRouteRulesMatches) -> (RouteConditions, bool) {
    let mut conditions = RouteConditions::default();
    let mut supported = true;

    for header in path_match.headers.iter().flatten() {
        let Ok(name) = http::HeaderName::from_bytes(header.name.as_bytes()) else {
            supported = false;
            continue;
        };
        let known =
            |list: &[(http::HeaderName, String)]| list.iter().any(|(known, _)| *known == name);

        match header.r#type {
            None | Some(HttpRouteRulesMatchesHeadersType::Exact) => {
                if !known(&conditions.headers) {
                    conditions.headers.push((name, header.value.clone()));
                }
            }
            Some(HttpRouteRulesMatchesHeadersType::RegularExpression) => {
                if !known(&conditions.header_patterns) {
                    conditions
                        .header_patterns
                        .push((name, header.value.clone()));
                }
            }
        }
    }

    for param in path_match.query_params.iter().flatten() {
        let known = |list: &[(String, String)]| list.iter().any(|(known, _)| *known == param.name);

        match param.r#type {
            None | Some(HttpRouteRulesMatchesQueryParamsType::Exact) => {
                if !known(&conditions.query) {
                    conditions
                        .query
                        .push((param.name.clone(), param.value.clone()));
                }
            }
            Some(HttpRouteRulesMatchesQueryParamsType::RegularExpression) => {
                if !known(&conditions.query_patterns) {
                    conditions
                        .query_patterns
                        .push((param.name.clone(), param.value.clone()));
                }
            }
        }
    }

    if let Some(method) = &path_match.method {
        // The method enum serializes to its HTTP name.
        conditions.method = serde_json::to_value(method)
            .ok()
            .as_ref()
            .and_then(serde_json::Value::as_str)
            .and_then(|name| http::Method::from_bytes(name.as_bytes()).ok());
        supported &= conditions.method.is_some();
    }

    // Sorted as the runtime keeps them, so a later rule listing the same
    // conditions in another order is a duplicate the first one wins.
    let by_name = |a: &(http::HeaderName, String), b: &(http::HeaderName, String)| {
        (a.0.as_str(), &a.1).cmp(&(b.0.as_str(), &b.1))
    };
    conditions.headers.sort_by(by_name);
    conditions.header_patterns.sort_by(by_name);
    conditions.query.sort();
    conditions.query_patterns.sort();

    (conditions, supported)
}
