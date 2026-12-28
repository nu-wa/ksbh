use gateway_api::httproutes::{
    HttpRouteRulesBackendRefsFilters, HttpRouteRulesFilters,
    HttpRouteRulesFiltersRequestMirrorBackendRef, HttpRouteRulesFiltersRequestRedirectPathType,
    HttpRouteRulesFiltersRequestRedirectScheme, HttpRouteRulesFiltersType,
    HttpRouteRulesFiltersUrlRewritePathType,
};
use ksbh_core::{
    constants,
    modules::ModuleConfiguration,
    routing::{
        BackendFilters, Cors, HeaderEdits, Mirror, PathRewrite, Redirect, RouteFilters,
        ServiceDefinition,
    },
};
use kube::Resource;

/// The modules and the other filters of a rule, or `None` when one filter is
/// unsupported or invalid. Modules come from ExtensionRef filters to
/// ModuleConfigurations. A RequestRedirect that only switches to https with a
/// 301 is the built-in redirect, which also follows `proxy.https_redirect_port`.
pub(super) fn rule_filters(
    filters: &[HttpRouteRulesFilters],
    mirror_target: &dyn Fn(&HttpRouteRulesFiltersRequestMirrorBackendRef) -> ServiceDefinition,
) -> Option<(Vec<String>, RouteFilters)> {
    let mut modules = Vec::new();
    let mut route_filters = RouteFilters::default();

    for filter in filters {
        match filter.r#type {
            HttpRouteRulesFiltersType::ExtensionRef => {
                let extension = filter.extension_ref.as_ref().filter(|extension| {
                    extension.group == ModuleConfiguration::group(&())
                        && extension.kind == ModuleConfiguration::kind(&())
                })?;
                modules.push(extension.name.clone());
            }
            HttpRouteRulesFiltersType::RequestRedirect => {
                let redirect = filter.request_redirect.as_ref()?;
                let scheme = match redirect.scheme {
                    None => None,
                    Some(HttpRouteRulesFiltersRequestRedirectScheme::Http) => {
                        Some(http::uri::Scheme::HTTP)
                    }
                    Some(HttpRouteRulesFiltersRequestRedirectScheme::Https) => {
                        Some(http::uri::Scheme::HTTPS)
                    }
                };

                if scheme == Some(http::uri::Scheme::HTTPS)
                    && redirect.hostname.is_none()
                    && redirect.path.is_none()
                    && redirect.port.is_none_or(|port| port == 443)
                    && redirect.status_code == Some(301)
                {
                    modules.push(constants::KSBH_HTTPS_REDIRECT.to_string());
                    continue;
                }

                // 302 when left out, as the Gateway API says.
                let status = redirect
                    .status_code
                    .unwrap_or(302)
                    .try_into()
                    .ok()
                    .filter(|status| matches!(status, 301 | 302 | 303 | 307 | 308))
                    .and_then(|status| http::StatusCode::from_u16(status).ok())?;
                let path = match &redirect.path {
                    None => None,
                    Some(path) => Some(path_rewrite(
                        path.r#type
                            == HttpRouteRulesFiltersRequestRedirectPathType::ReplaceFullPath,
                        path.replace_full_path.as_ref(),
                        path.replace_prefix_match.as_ref(),
                    )?),
                };

                route_filters.redirect = Some(Redirect {
                    scheme,
                    host: redirect.hostname.clone(),
                    port: redirect.port.map(u16::try_from).transpose().ok()?,
                    path,
                    status,
                });
            }
            HttpRouteRulesFiltersType::RequestHeaderModifier => {
                let modifier = filter.request_header_modifier.as_ref()?;
                route_filters.request_headers = header_edits(
                    modifier.set.iter().flatten().map(|h| (&h.name, &h.value)),
                    modifier.add.iter().flatten().map(|h| (&h.name, &h.value)),
                    modifier.remove.as_deref().unwrap_or_default(),
                )?;
            }
            HttpRouteRulesFiltersType::ResponseHeaderModifier => {
                let modifier = filter.response_header_modifier.as_ref()?;
                route_filters.response_headers = header_edits(
                    modifier.set.iter().flatten().map(|h| (&h.name, &h.value)),
                    modifier.add.iter().flatten().map(|h| (&h.name, &h.value)),
                    modifier.remove.as_deref().unwrap_or_default(),
                )?;
            }
            HttpRouteRulesFiltersType::UrlRewrite => {
                let rewrite = filter.url_rewrite.as_ref()?;
                route_filters.rewrite_host = rewrite.hostname.clone();
                route_filters.rewrite_path = match &rewrite.path {
                    None => None,
                    Some(path) => Some(path_rewrite(
                        path.r#type == HttpRouteRulesFiltersUrlRewritePathType::ReplaceFullPath,
                        path.replace_full_path.as_ref(),
                        path.replace_prefix_match.as_ref(),
                    )?),
                };
            }
            HttpRouteRulesFiltersType::RequestMirror => {
                let mirror = filter.request_mirror.as_ref()?;
                let backend = &mirror.backend_ref;
                let service = backend.group.as_deref().is_none_or(str::is_empty)
                    && backend.kind.as_deref().is_none_or(|kind| kind == "Service");
                if !service {
                    return None;
                }
                // Every request when neither is set.
                let (numerator, denominator) = match (&mirror.fraction, mirror.percent) {
                    (Some(fraction), _) => {
                        (fraction.numerator, fraction.denominator.unwrap_or(100))
                    }
                    (None, Some(percent)) => (percent, 100),
                    (None, None) => (1, 1),
                };
                route_filters.mirrors.push(Mirror {
                    service: mirror_target(backend),
                    numerator: u32::try_from(numerator).ok()?,
                    denominator: u32::try_from(denominator)
                        .ok()
                        .filter(|denominator| *denominator > 0)?,
                });
            }
            HttpRouteRulesFiltersType::Cors => {
                let cors = filter.cors.as_ref()?;
                let list = |values: &Option<Vec<String>>| values.clone().unwrap_or_default();
                route_filters.cors = Some(Cors {
                    allow_origins: list(&cors.allow_origins),
                    allow_credentials: cors.allow_credentials.unwrap_or(false),
                    allow_methods: list(&cors.allow_methods),
                    allow_headers: list(&cors.allow_headers),
                    expose_headers: list(&cors.expose_headers),
                    max_age: cors.max_age.and_then(|age| u32::try_from(age).ok()),
                });
            }
        }
    }

    Some((modules, route_filters))
}

/// What a backendRef changes: request headers and a URL rewrite. `None` for
/// any other filter. Its filters have the schema of a rule's, so they are read
/// the same way.
pub(super) fn backend_filters(
    filters: &[HttpRouteRulesBackendRefsFilters],
    mirror_target: &dyn Fn(&HttpRouteRulesFiltersRequestMirrorBackendRef) -> ServiceDefinition,
) -> Option<BackendFilters> {
    let as_rule_filters: Vec<HttpRouteRulesFilters> = filters
        .iter()
        .map(|filter| serde_json::from_value(serde_json::to_value(filter).ok()?).ok())
        .collect::<Option<_>>()?;
    let (modules, route) = rule_filters(&as_rule_filters, mirror_target)?;
    let unsupported = !modules.is_empty()
        || route.redirect.is_some()
        || route.cors.is_some()
        || route.response_headers != HeaderEdits::default()
        || !route.mirrors.is_empty();
    if unsupported {
        return None;
    }

    let text = |(name, value): &(http::HeaderName, http::HeaderValue)| {
        Some((name.as_str().to_string(), value.to_str().ok()?.to_string()))
    };
    let edits = route.request_headers;

    Some(BackendFilters {
        remove_headers: edits
            .remove
            .iter()
            .map(|name| name.as_str().to_string())
            .collect(),
        set_headers: edits.set.iter().filter_map(text).collect(),
        add_headers: edits.add.iter().filter_map(text).collect(),
        rewrite_host: route.rewrite_host,
        rewrite_path: route.rewrite_path,
    })
}

/// A path modifier: the full path, or the replacement for the matched prefix.
fn path_rewrite(
    full: bool,
    full_path: Option<&String>,
    prefix: Option<&String>,
) -> Option<PathRewrite> {
    if full {
        full_path.map(|path| PathRewrite::Full(path.clone()))
    } else {
        prefix.map(|path| PathRewrite::Prefix(path.clone()))
    }
}

/// Header edits from a header modifier. `None` when a name or value is not a
/// valid header.
fn header_edits<'a>(
    set: impl Iterator<Item = (&'a String, &'a String)>,
    add: impl Iterator<Item = (&'a String, &'a String)>,
    remove: &[String],
) -> Option<HeaderEdits> {
    let header = |(name, value): (&String, &String)| {
        Some((
            http::HeaderName::from_bytes(name.as_bytes()).ok()?,
            http::HeaderValue::from_str(value).ok()?,
        ))
    };

    Some(HeaderEdits {
        remove: remove
            .iter()
            .map(|name| http::HeaderName::from_bytes(name.as_bytes()).ok())
            .collect::<Option<_>>()?,
        set: set.map(header).collect::<Option<_>>()?,
        add: add.map(header).collect::<Option<_>>()?,
    })
}

#[cfg(test)]
mod tests {
    use gateway_api::httproutes::{
        HttpRouteRulesFiltersRequestHeaderModifier, HttpRouteRulesFiltersRequestHeaderModifierSet,
        HttpRouteRulesFiltersRequestMirror, HttpRouteRulesFiltersRequestMirrorFraction,
        HttpRouteRulesFiltersRequestRedirect, HttpRouteRulesFiltersRequestRedirectPath,
        HttpRouteRulesFiltersUrlRewrite, HttpRouteRulesFiltersUrlRewritePath,
    };

    use super::*;

    fn no_mirror(_: &HttpRouteRulesFiltersRequestMirrorBackendRef) -> ServiceDefinition {
        ServiceDefinition {
            endpoint: None,
            tls: None,
            http2: false,
            invalid: false,
            filters: Default::default(),
        }
    }

    fn redirect(redirect: HttpRouteRulesFiltersRequestRedirect) -> HttpRouteRulesFilters {
        HttpRouteRulesFilters {
            r#type: HttpRouteRulesFiltersType::RequestRedirect,
            request_redirect: Some(redirect),
            ..Default::default()
        }
    }

    #[test]
    fn a_redirect_takes_every_part_and_defaults_to_302() {
        let filter = redirect(HttpRouteRulesFiltersRequestRedirect {
            hostname: Some("new.example.com".to_string()),
            path: Some(HttpRouteRulesFiltersRequestRedirectPath {
                r#type: HttpRouteRulesFiltersRequestRedirectPathType::ReplacePrefixMatch,
                replace_prefix_match: Some("/v2".to_string()),
                replace_full_path: None,
            }),
            port: Some(8443),
            scheme: Some(HttpRouteRulesFiltersRequestRedirectScheme::Https),
            status_code: None,
        });

        let expected = Redirect {
            scheme: Some(http::uri::Scheme::HTTPS),
            host: Some("new.example.com".to_string()),
            port: Some(8443),
            path: Some(PathRewrite::Prefix("/v2".to_string())),
            status: http::StatusCode::FOUND,
        };
        let filters = rule_filters(&[filter], &no_mirror).map(|(_, filters)| filters.redirect);
        assert_eq!(filters, Some(Some(expected)));
    }

    #[test]
    fn a_redirect_with_a_status_that_is_not_a_redirect_is_unsupported() {
        let filter = redirect(HttpRouteRulesFiltersRequestRedirect {
            status_code: Some(200),
            ..Default::default()
        });

        assert!(rule_filters(&[filter], &no_mirror).is_none());
    }

    #[test]
    fn header_modifiers_and_rewrites_become_route_filters() {
        let headers = HttpRouteRulesFilters {
            r#type: HttpRouteRulesFiltersType::RequestHeaderModifier,
            request_header_modifier: Some(HttpRouteRulesFiltersRequestHeaderModifier {
                set: Some(vec![HttpRouteRulesFiltersRequestHeaderModifierSet {
                    name: "X-Env".to_string(),
                    value: "prod".to_string(),
                }]),
                add: None,
                remove: Some(vec!["x-debug".to_string()]),
            }),
            ..Default::default()
        };
        let rewrite = HttpRouteRulesFilters {
            r#type: HttpRouteRulesFiltersType::UrlRewrite,
            url_rewrite: Some(HttpRouteRulesFiltersUrlRewrite {
                hostname: Some("internal.example.com".to_string()),
                path: Some(HttpRouteRulesFiltersUrlRewritePath {
                    r#type: HttpRouteRulesFiltersUrlRewritePathType::ReplaceFullPath,
                    replace_full_path: Some("/index".to_string()),
                    replace_prefix_match: None,
                }),
            }),
            ..Default::default()
        };

        let expected = RouteFilters {
            request_headers: HeaderEdits {
                remove: vec![http::HeaderName::from_static("x-debug")],
                set: vec![(
                    http::HeaderName::from_static("x-env"),
                    http::HeaderValue::from_static("prod"),
                )],
                add: Vec::new(),
            },
            rewrite_host: Some("internal.example.com".to_string()),
            rewrite_path: Some(PathRewrite::Full("/index".to_string())),
            ..RouteFilters::default()
        };
        assert_eq!(
            rule_filters(&[headers, rewrite], &no_mirror),
            Some((Vec::new(), expected))
        );
    }

    #[test]
    fn an_invalid_header_name_is_unsupported() {
        let filter = HttpRouteRulesFilters {
            r#type: HttpRouteRulesFiltersType::ResponseHeaderModifier,
            response_header_modifier: Some(Default::default()),
            ..Default::default()
        };
        let mut invalid = filter.clone();
        if let Some(modifier) = invalid.response_header_modifier.as_mut() {
            modifier.remove = Some(vec!["bad header".to_string()]);
        }

        assert!(rule_filters(&[filter], &no_mirror).is_some());
        assert!(rule_filters(&[invalid], &no_mirror).is_none());
    }

    #[test]
    fn a_mirror_copies_every_request_or_the_share_it_names() {
        let mirror =
            |percent: Option<i32>, fraction: Option<(i32, Option<i32>)>| HttpRouteRulesFilters {
                r#type: HttpRouteRulesFiltersType::RequestMirror,
                request_mirror: Some(HttpRouteRulesFiltersRequestMirror {
                    backend_ref: HttpRouteRulesFiltersRequestMirrorBackendRef {
                        name: "shadow".to_string(),
                        port: Some(80),
                        ..Default::default()
                    },
                    percent,
                    fraction: fraction.map(|(numerator, denominator)| {
                        HttpRouteRulesFiltersRequestMirrorFraction {
                            numerator,
                            denominator,
                        }
                    }),
                }),
                ..Default::default()
            };
        let share = |filter: HttpRouteRulesFilters| {
            rule_filters(&[filter], &no_mirror).map(|(_, filters)| {
                filters
                    .mirrors
                    .iter()
                    .map(|mirror| (mirror.numerator, mirror.denominator))
                    .collect::<Vec<_>>()
            })
        };

        assert_eq!(share(mirror(None, None)), Some(vec![(1, 1)]));
        assert_eq!(share(mirror(Some(25), None)), Some(vec![(25, 100)]));
        assert_eq!(share(mirror(None, Some((1, Some(3))))), Some(vec![(1, 3)]));
        assert_eq!(share(mirror(None, Some((1, Some(0))))), None);
    }
}
