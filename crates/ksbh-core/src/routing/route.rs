use ::std::sync::Arc;

use super::{
    HostMatch, ModuleChain, ModuleSelection, PathType, RouteTarget, RouteTargetDefinition,
    RoutingError,
};

/// Route configuration from a provider.
#[derive(Debug, Clone)]
pub struct RouteDefinition {
    pub host: HostMatch,
    pub path: String,
    pub path_type: PathType,
    pub target: RouteTargetDefinition,
    pub modules: ModuleSelection,
}

#[derive(Debug, Clone)]
pub struct Route {
    pub path: String,
    pub path_type: PathType,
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
}

impl RouteDefinition {
    pub(crate) fn normalize(self) -> Result<Self, RoutingError> {
        Ok(Self {
            host: self.host.normalize()?,
            target: self.target.normalize()?,
            modules: self.modules,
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
    pub fn matches(&self, req_path: &str) -> bool {
        self.path_type.matches(&self.path, req_path)
    }

    pub fn match_len(&self) -> usize {
        match self.path_type {
            PathType::Exact => self.path.len(),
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
                PathType::Exact => self.path == other.path,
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
                target: RouteTargetDefinition::Static {
                    list_directory: None,
                },
                modules: ModuleSelection::default(),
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
