use ::std::sync::Arc;

use super::{MatchedRoute, Route, RoutingError};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HostMatch {
    Exact(String),
    Wildcard(String),
    Any,
}

#[derive(Debug, Clone)]
pub struct HostRoutes {
    routes: Vec<Route>,
}

impl HostRoutes {
    pub fn new(routes: Vec<Route>) -> Self {
        let mut n = Self { routes };
        n.sort();

        n
    }

    pub fn sort(&mut self) {
        self.routes.sort_by(|a, b| {
            b.match_len()
                .cmp(&a.match_len())
                .then_with(|| a.path_type.cmp(&b.path_type))
        });
    }
    pub fn find(&self, req_path: &str) -> Option<Arc<MatchedRoute>> {
        for route in &self.routes {
            if route.matches(req_path) {
                return Some(route.matched_route.clone());
            }
        }

        None
    }
}

impl HostMatch {
    pub(crate) fn normalize(self) -> Result<Self, RoutingError> {
        match self {
            Self::Exact(host) => {
                if host.is_empty() {
                    return Err(RoutingError::InvalidDefinition(
                        "exact host match cannot be empty".to_string(),
                    ));
                }

                Ok(Self::Exact(host.to_ascii_lowercase()))
            }
            Self::Wildcard(raw) => {
                let Some(suffix) = raw.strip_prefix("*.") else {
                    return Err(RoutingError::InvalidDefinition(
                        "wildcard must start *.".to_string(),
                    ));
                };

                if suffix.is_empty() {
                    return Err(RoutingError::InvalidDefinition(
                        "wildcard suffix cannot be empty".to_string(),
                    ));
                }

                if suffix.contains('*') {
                    return Err(RoutingError::InvalidDefinition(
                        "wildcard suffix cannot contain *".to_string(),
                    ));
                }

                for lbl in suffix.split('.') {
                    if lbl.is_empty() {
                        return Err(RoutingError::InvalidDefinition(
                            "wildcard suffix contains an empty label".to_string(),
                        ));
                    }
                }

                Ok(Self::Wildcard(suffix.to_ascii_lowercase()))
            }
            Self::Any => Ok(Self::Any),
        }
    }
}
