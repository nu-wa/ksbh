use ::std::sync::Arc;

use super::{MatchedRoute, Route, RouteRequest, RoutingError};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HostMatch {
    Exact(String),
    /// `*.suffix`, covering one more label, as Ingress wildcards do.
    Wildcard(String),
    /// `*.suffix`, covering one or more labels, as Gateway API wildcards do.
    Suffix(String),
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

    /// Most specific first, as the Gateway API orders matches: longest path,
    /// exact before prefix, a method, more headers, then more query
    /// parameters. The sort is stable, so equal routes keep their given order.
    pub fn sort(&mut self) {
        self.routes.sort_by(|a, b| {
            b.match_len()
                .cmp(&a.match_len())
                .then_with(|| a.path_type.cmp(&b.path_type))
                .then_with(|| {
                    b.conditions
                        .method
                        .is_some()
                        .cmp(&a.conditions.method.is_some())
                })
                .then_with(|| b.conditions.headers.len().cmp(&a.conditions.headers.len()))
                .then_with(|| b.conditions.query.len().cmp(&a.conditions.query.len()))
        });
    }

    pub fn find(&self, request: &RouteRequest) -> Option<Arc<MatchedRoute>> {
        for route in &self.routes {
            if route.matches(request) {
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
            Self::Wildcard(host) => Ok(Self::Wildcard(wildcard_suffix(&host)?)),
            Self::Suffix(host) => Ok(Self::Suffix(wildcard_suffix(&host)?)),
            Self::Any => Ok(Self::Any),
        }
    }
}

fn wildcard_suffix(host: &str) -> Result<String, RoutingError> {
    let Some(suffix) = host.strip_prefix("*.") else {
        return Err(RoutingError::InvalidDefinition(
            "wildcard host must start with `*.`".to_string(),
        ));
    };

    normalize_dns_name(suffix)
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
