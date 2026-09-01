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
}

impl RouteDefinition {
    pub(crate) fn normalize(self) -> Result<Self, RoutingError> {
        Ok(Self {
            host: self.host.normalize()?,
            target: self.target.normalize()?,
            modules: self.modules,
            path: {
                if !self.path.starts_with('/') {
                    return Err(RoutingError::InvalidDefinition(
                        "path is invalid".to_string(),
                    ));
                }

                match &self.path_type {
                    PathType::Exact => self.path,
                    PathType::Prefix | PathType::ImplementationSpecific => {
                        let trimmed = self.path.trim_end_matches('/');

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
        if self.path_type == other.path_type {
            if match self.path_type {
                PathType::Exact => self.path == other.path,
                PathType::Prefix | PathType::ImplementationSpecific => {
                    self.path.trim_end_matches('/') == other.path.trim_end_matches('/')
                }
            } {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod test {
    use super::*;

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
