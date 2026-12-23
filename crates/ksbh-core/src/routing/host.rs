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
            Self::Exact(host) => Ok(Self::Exact(normalize_dns_name(&host)?)),
            Self::Wildcard(host) => {
                let Some(suffix) = host.strip_prefix("*.") else {
                    return Err(RoutingError::InvalidDefinition(
                        "wildcard host must start with `*.`".to_string(),
                    ));
                };

                Ok(Self::Wildcard(normalize_dns_name(suffix)?))
            }
            Self::Any => Ok(Self::Any),
        }
    }
}

fn normalize_dns_name(raw: &str) -> Result<String, RoutingError> {
    let normalized = raw.to_ascii_lowercase();
    let normalized = normalized.strip_suffix('.').unwrap_or(&normalized);

    if normalized.is_empty() {
        return Err(RoutingError::InvalidDefinition(
            "host cannot be empty".to_string(),
        ));
    }

    if normalized.len() > 253 {
        return Err(RoutingError::InvalidDefinition(
            "host cannot exceed 253 bytes".to_string(),
        ));
    }

    if normalized.contains(':') {
        return Err(RoutingError::InvalidDefinition(
            "configured route host cannot contain a port".to_string(),
        ));
    }

    for label in normalized.split('.') {
        let bytes = label.as_bytes();

        if bytes.is_empty() {
            return Err(RoutingError::InvalidDefinition(
                "host cannot contain an empty DNS label".to_string(),
            ));
        }

        if bytes.len() > 63 {
            return Err(RoutingError::InvalidDefinition(
                "DNS label cannot exceed 63 bytes".to_string(),
            ));
        }

        #[expect(clippy::indexing_slicing, reason = "empty labels are rejected above")]
        if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
            return Err(RoutingError::InvalidDefinition(
                "DNS label must start and end with an ASCII letter or digit".to_string(),
            ));
        }

        if !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        {
            return Err(RoutingError::InvalidDefinition(
                "DNS label may contain only ASCII letters, digits, or `-`".to_string(),
            ));
        }
    }

    Ok(normalized.to_string())
}
