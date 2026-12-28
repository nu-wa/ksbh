use ::std::sync::Arc;

use super::{
    HostMatch, ModuleChain, ModuleSelection, PathType, RouteFilters, RouteTarget,
    RouteTargetDefinition, RoutingError,
};

/// Which requests a route serves: plain HTTP, HTTPS, or both. A request counts
/// as HTTPS when the client reached KSBH over TLS, or a trusted proxy says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RouteScheme {
    #[default]
    Any,
    Http,
    Https,
}

/// What a request must carry, besides its host and path, for a route to serve
/// it. Empty conditions accept every request.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct RouteConditions {
    pub method: Option<http::Method>,
    /// Headers that must each have one value equal to the given one.
    pub headers: Vec<(http::HeaderName, String)>,
    /// Query parameters that must each have one value equal to the given one,
    /// compared after percent-decoding.
    pub query: Vec<(String, String)>,
    /// Headers that must each have one value that the whole pattern matches.
    pub header_patterns: Vec<(http::HeaderName, String)>,
    /// Query parameters that must each have one value, compared after
    /// percent-decoding, that the whole pattern matches.
    pub query_patterns: Vec<(String, String)>,
}

/// The regular expressions of a route, compiled once.
#[derive(Debug, Clone, Default)]
pub struct Patterns {
    path: Option<regex::Regex>,
    headers: Vec<(http::HeaderName, regex::Regex)>,
    query: Vec<(String, regex::Regex)>,
}

/// The parts of a request that select its route.
#[derive(Debug, Clone, Copy)]
pub struct RouteRequest<'a> {
    pub host: &'a str,
    pub path: &'a str,
    /// Whether the request arrived over HTTPS.
    pub secure: bool,
    pub method: &'a http::Method,
    pub headers: &'a http::HeaderMap,
    pub query: Option<&'a str>,
}

/// Route configuration from a provider.
#[derive(Debug, Clone)]
pub struct RouteDefinition {
    pub host: HostMatch,
    pub path: String,
    pub path_type: PathType,
    pub scheme: RouteScheme,
    pub conditions: RouteConditions,
    pub target: RouteTargetDefinition,
    pub modules: ModuleSelection,
    pub filters: RouteFilters,
}

#[derive(Debug, Clone)]
pub struct Route {
    pub patterns: Patterns,
    pub path: String,
    pub path_type: PathType,
    pub scheme: RouteScheme,
    pub conditions: RouteConditions,
    pub matched_route: Arc<MatchedRoute>,
}

#[derive(Debug, Clone)]
pub struct MatchedRoute {
    pub target: RouteTarget,
    pub module_chain: ModuleChain,
    /// What the route says about the HTTPS redirect, see [`ModuleSelection::builtin`].
    /// `None` leaves it to `proxy.https_redirect`.
    pub https_redirect: Option<bool>,
    /// What the route says about response compression. `None` leaves it to `proxy.compression`.
    pub compression: Option<bool>,
    pub filters: RouteFilters,
    /// The route's normalized path, the part a prefix rewrite replaces. Empty for the fallback.
    pub path: String,
}

impl Patterns {
    /// Compiles the path, when it is a pattern, and the header and query patterns.
    /// A pattern matches the whole value.
    pub fn compile(
        path_type: &PathType,
        path: &str,
        conditions: &RouteConditions,
    ) -> Result<Self, RoutingError> {
        let compile = |pattern: &str| {
            regex::Regex::new(&format!("^(?:{pattern})$")).map_err(|error| {
                RoutingError::InvalidDefinition(format!(
                    "'{pattern}' is not a regular expression: {error}"
                ))
            })
        };

        Ok(Self {
            path: (*path_type == PathType::Regex)
                .then(|| compile(path))
                .transpose()?,
            headers: conditions
                .header_patterns
                .iter()
                .map(|(name, pattern)| Ok((name.clone(), compile(pattern)?)))
                .collect::<Result<_, RoutingError>>()?,
            query: conditions
                .query_patterns
                .iter()
                .map(|(name, pattern)| Ok((name.clone(), compile(pattern)?)))
                .collect::<Result<_, RoutingError>>()?,
        })
    }
}

impl RouteScheme {
    /// Whether the route serves a request that arrived over HTTPS (`secure`) or not.
    pub fn serves(self, secure: bool) -> bool {
        match self {
            Self::Any => true,
            Self::Http => !secure,
            Self::Https => secure,
        }
    }
}

impl RouteDefinition {
    pub(crate) fn normalize(self) -> Result<Self, RoutingError> {
        self.filters.validate()?;

        Ok(Self {
            host: self.host.normalize()?,
            scheme: self.scheme,
            // Sorted, so that the same conditions in another order are equal.
            conditions: {
                let mut conditions = self.conditions;
                conditions
                    .headers
                    .sort_by(|a, b| (a.0.as_str(), &a.1).cmp(&(b.0.as_str(), &b.1)));
                conditions.query.sort();
                conditions
                    .header_patterns
                    .sort_by(|a, b| (a.0.as_str(), &a.1).cmp(&(b.0.as_str(), &b.1)));
                conditions.query_patterns.sort();
                Patterns::compile(&self.path_type, &self.path, &conditions)?;
                conditions
            },
            target: self.target.normalize()?,
            modules: self.modules,
            filters: self.filters,
            path: {
                // Requests are matched in their normalized form, so routes are stored in it. The
                // characters a client may send either way are written literally in a route.
                let normalized = crate::proxy::request::path::normalize(&self.path)
                    .filter(|path| path.starts_with('/'));
                let Some(mut path) = normalized.map(::std::borrow::Cow::into_owned) else {
                    return Err(RoutingError::InvalidDefinition(
                        "path is invalid".to_string(),
                    ));
                };
                for literal in "!$&'()*+,=:@".chars() {
                    path = path.replace(
                        &format!("%{:02X}", u32::from(literal)),
                        &literal.to_string(),
                    );
                }

                match &self.path_type {
                    // A pattern is kept as written.
                    PathType::Regex => self.path.clone(),
                    PathType::Exact => path,
                    PathType::Prefix | PathType::ImplementationSpecific => {
                        let trimmed = path.trim_end_matches('/');

                        if trimmed.is_empty() {
                            "/".to_string()
                        } else {
                            trimmed.to_string()
                        }
                    }
                }
            },
            path_type: self.path_type,
        })
    }
}

impl Route {
    /// Whether the route serves `request`: its path, then its conditions.
    pub fn matches(&self, request: &RouteRequest) -> bool {
        let conditions = &self.conditions;

        let path_matches = match self.path_type {
            PathType::Regex => self
                .patterns
                .path
                .as_ref()
                .is_some_and(|pattern| pattern.is_match(request.path)),
            _ => self.path_type.matches(&self.path, request.path),
        };

        path_matches
            && conditions
                .method
                .as_ref()
                .is_none_or(|method| method == request.method)
            && conditions.headers.iter().all(|(name, value)| {
                request
                    .headers
                    .get_all(name)
                    .iter()
                    .any(|found| found.as_bytes() == value.as_bytes())
            })
            && conditions.query.iter().all(|(name, value)| {
                request.query.unwrap_or_default().split('&').any(|pair| {
                    let (found_name, found_value) = pair.split_once('=').unwrap_or((pair, ""));
                    let decoded_name = urlencoding::decode(found_name);
                    let decoded_value = urlencoding::decode(found_value);

                    decoded_name.is_ok_and(|decoded| decoded == name.as_str())
                        && decoded_value.is_ok_and(|decoded| decoded == value.as_str())
                })
            })
            && self.patterns.headers.iter().all(|(name, pattern)| {
                request
                    .headers
                    .get_all(name)
                    .iter()
                    .any(|found| found.to_str().is_ok_and(|found| pattern.is_match(found)))
            })
            && self.patterns.query.iter().all(|(name, pattern)| {
                request.query.unwrap_or_default().split('&').any(|pair| {
                    let (found_name, found_value) = pair.split_once('=').unwrap_or((pair, ""));
                    let decoded_name = urlencoding::decode(found_name);
                    let decoded_value = urlencoding::decode(found_value);
                    decoded_name.is_ok_and(|decoded| decoded == name.as_str())
                        && decoded_value.is_ok_and(|decoded| pattern.is_match(&decoded))
                })
            })
    }

    pub fn match_len(&self) -> usize {
        match self.path_type {
            PathType::Exact | PathType::Regex => self.path.len(),
            PathType::Prefix | PathType::ImplementationSpecific => {
                self.path.trim_end_matches('/').len()
            }
        }
    }
}

impl PartialEq for Route {
    fn eq(&self, other: &Self) -> bool {
        self.path_type == other.path_type
            && match self.path_type {
                PathType::Exact | PathType::Regex => self.path == other.path,
                PathType::Prefix | PathType::ImplementationSpecific => {
                    self.path.trim_end_matches('/') == other.path.trim_end_matches('/')
                }
            }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn route_paths_are_written_the_way_requests_arrive() {
        for (configured, stored) in [
            ("/café", "/caf%C3%A9"),
            ("/my files/", "/my%20files"),
            ("/%40internal", "/@internal"),
            ("//a/./%61", "/a/a"),
        ] {
            let route = RouteDefinition {
                host: super::super::HostMatch::Any,
                path: configured.to_string(),
                path_type: PathType::Prefix,
                scheme: RouteScheme::Any,
                conditions: RouteConditions::default(),
                target: RouteTargetDefinition::Static {
                    list_directory: None,
                },
                modules: ModuleSelection::default(),
                filters: RouteFilters::default(),
            };
            let normalized = route.normalize().map(|route| route.path);
            assert_eq!(normalized.ok().as_deref(), Some(stored), "{configured}");
        }
    }

    #[test]
    fn path_matching() {
        let cases = [
            (PathType::Exact, "/foo", "/foo", true),
            (PathType::Exact, "/foo", "/foo/", false),
            (PathType::Prefix, "/foo", "/foo", true),
            (PathType::Prefix, "/foo", "/foo/", true),
            (PathType::Prefix, "/foo", "/foo/bar", true),
            (PathType::Prefix, "/foo", "/foobar", false),
            (PathType::Prefix, "/foo/", "/foo", true),
            (PathType::Prefix, "/", "/anything", true),
        ];

        for (path_type, route_path, request_path, expected) in cases {
            assert_eq!(
                path_type.matches(route_path, request_path),
                expected,
                "{path_type:?}: {route_path:?} against {request_path:?}"
            );
        }
    }
}
