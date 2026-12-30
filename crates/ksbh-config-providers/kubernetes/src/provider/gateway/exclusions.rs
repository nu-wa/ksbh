use ::std::collections::BTreeMap;

use gateway_api::httproutes::HttpRoute;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Condition;
use ksbh_core::constants;

use super::status;

/// The condition on each parent of a route that excludes global modules.
const CONDITION: &str = "ksbh.rs/ModulesExcluded";

/// The module names in `ksbh.rs/excluded-modules` on the route, which mean what they mean on an
/// Ingress. `Err` says why the value is unusable: an empty name, which includes an empty value.
/// The route then excludes nothing, so a mistake keeps a site closed instead of opening it.
pub(super) fn excluded_modules(route: &HttpRoute) -> Result<Vec<String>, String> {
    let annotation = constants::KSBH_ANNOTATION_EXCLUDED_MODULES;
    let Some(value) = route
        .metadata
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.get(annotation))
    else {
        return Ok(Vec::new());
    };

    let names: Vec<String> = value
        .split(',')
        .map(|name| name.trim().to_string())
        .collect();

    if names.iter().any(String::is_empty) {
        return Err(format!(
            "{annotation} has an empty module name, so nothing is excluded"
        ));
    }

    Ok(names)
}

/// The condition that tells what the annotation did, or `None` for a route without it. `modules`
/// holds the ModuleConfigurations, each with whether it is `enforced`. A name without a
/// ModuleConfiguration, and an enforced module, are not excluded; the other names are, and the
/// condition lists them, because this setting decides who may reach the site.
pub(super) fn condition(
    route: &HttpRoute,
    modules: &BTreeMap<String, bool>,
    generation: Option<i64>,
    previous: &[Condition],
) -> Option<Condition> {
    let has_annotation = route
        .metadata
        .annotations
        .as_ref()
        .is_some_and(|annotations| {
            annotations.contains_key(constants::KSBH_ANNOTATION_EXCLUDED_MODULES)
        });

    if !has_annotation {
        return None;
    }

    let mut excluded = Vec::new();
    let mut ignored = Vec::new();

    match excluded_modules(route) {
        Err(problem) => ignored.push(problem),
        Ok(names) => {
            for name in names {
                let built_in = [constants::KSBH_HTTPS_REDIRECT, constants::KSBH_COMPRESSION]
                    .contains(&name.as_str());

                match modules.get(&name) {
                    _ if built_in => excluded.push(name),
                    Some(true) => {
                        ignored.push(format!("{name} is enforced and cannot be excluded"))
                    }
                    Some(false) => excluded.push(name),
                    None => ignored.push(format!("{name} is not a ModuleConfiguration")),
                }
            }
        }
    }

    if !ignored.is_empty() {
        tracing::warn!(
            route = ?route.metadata.name,
            namespace = ?route.metadata.namespace,
            ignored = %ignored.join("; "),
            "excluded modules of an HTTPRoute ignored"
        );
    }

    let (reason, message) = match (excluded.is_empty(), ignored.is_empty()) {
        (false, true) => (
            "Excluded",
            format!(
                "global modules excluded on this route: {}",
                excluded.join(", ")
            ),
        ),
        (false, false) => (
            "PartiallyApplied",
            format!(
                "global modules excluded on this route: {}. Ignored: {}",
                excluded.join(", "),
                ignored.join("; ")
            ),
        ),
        (true, _) => (
            "Ignored",
            format!("no module is excluded. Ignored: {}", ignored.join("; ")),
        ),
    };

    Some(status::condition(
        CONDITION,
        !excluded.is_empty(),
        reason,
        &message,
        generation,
        previous,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(annotation: Option<&str>) -> HttpRoute {
        let mut route = HttpRoute::new("web", Default::default());
        route.metadata.annotations = annotation.map(|value| {
            BTreeMap::from([(
                constants::KSBH_ANNOTATION_EXCLUDED_MODULES.to_string(),
                value.to_string(),
            )])
        });
        route
    }

    fn modules() -> BTreeMap<String, bool> {
        BTreeMap::from([
            ("private-only".to_string(), false),
            ("sso".to_string(), true),
        ])
    }

    #[test]
    fn names_are_split_and_trimmed() {
        assert_eq!(
            excluded_modules(&route(Some(" private-only , scanner"))),
            Ok(vec!["private-only".to_string(), "scanner".to_string()])
        );
        assert_eq!(excluded_modules(&route(None)), Ok(Vec::new()));
    }

    #[test]
    fn an_empty_name_makes_the_value_unusable() {
        for value in ["", " ", "private-only,", "a,,b"] {
            assert!(excluded_modules(&route(Some(value))).is_err(), "{value:?}");
        }
    }

    #[test]
    fn a_route_without_the_annotation_has_no_condition() {
        assert_eq!(condition(&route(None), &modules(), Some(1), &[]), None);
    }

    #[test]
    fn the_condition_lists_the_excluded_modules() {
        let found = condition(&route(Some("private-only")), &modules(), Some(1), &[]);

        assert_eq!(
            found.as_ref().map(|found| found.status.as_str()),
            Some("True")
        );
        assert_eq!(
            found.as_ref().map(|found| found.reason.as_str()),
            Some("Excluded")
        );
        assert!(found.is_some_and(|found| found.message.contains("private-only")));
    }

    #[test]
    fn an_unknown_or_enforced_module_is_reported_and_not_excluded() {
        let found = condition(&route(Some("sso, nope")), &modules(), Some(1), &[]);

        assert_eq!(
            found.as_ref().map(|found| found.status.as_str()),
            Some("False")
        );
        assert_eq!(
            found.as_ref().map(|found| found.reason.as_str()),
            Some("Ignored")
        );
        let message = found.map(|found| found.message).unwrap_or_default();
        assert!(message.contains("sso is enforced"), "{message}");
        assert!(
            message.contains("nope is not a ModuleConfiguration"),
            "{message}"
        );
    }

    #[test]
    fn some_good_names_next_to_a_bad_one_apply_in_part() {
        let found = condition(&route(Some("private-only, nope")), &modules(), Some(1), &[]);

        assert_eq!(
            found.as_ref().map(|found| found.status.as_str()),
            Some("True")
        );
        assert_eq!(
            found.map(|found| found.reason),
            Some("PartiallyApplied".to_string())
        );
    }

    #[test]
    fn built_in_features_need_no_module() {
        let found = condition(&route(Some("compression")), &BTreeMap::new(), Some(1), &[]);

        assert_eq!(found.map(|found| found.status), Some("True".to_string()));
    }

    #[test]
    fn an_empty_value_is_reported_and_excludes_nothing() {
        let found = condition(&route(Some("")), &modules(), Some(1), &[]);

        assert_eq!(
            found.as_ref().map(|found| found.status.as_str()),
            Some("False")
        );
        assert!(found.is_some_and(|found| found.message.contains("empty module name")));
    }
}
