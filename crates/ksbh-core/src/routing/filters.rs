use super::{RoutingError, ServiceDefinition};

/// How a filter changes a request path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PathRewrite {
    /// Replaces the whole path.
    Full(String),
    /// Replaces the part of the path that the route's path matched.
    Prefix(String),
}

/// Header changes, applied in this order: remove, set, add.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeaderEdits {
    pub remove: Vec<http::HeaderName>,
    /// Replaces every value of the header.
    pub set: Vec<(http::HeaderName, http::HeaderValue)>,
    /// Adds a value next to the ones already there.
    pub add: Vec<(http::HeaderName, http::HeaderValue)>,
}

/// A redirect the route answers with, instead of proxying. Each part left out
/// keeps the request's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redirect {
    pub scheme: Option<http::uri::Scheme>,
    pub host: Option<String>,
    /// Without it, a redirect that changes the scheme uses that scheme's
    /// default port, and one that does not keeps the port the client wrote.
    pub port: Option<u16>,
    pub path: Option<PathRewrite>,
    pub status: http::StatusCode,
}

/// A backend that gets a copy of the route's requests. Its answers are
/// ignored and nobody waits for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mirror {
    pub service: ServiceDefinition,
    /// `numerator` requests out of `denominator` are copied.
    pub numerator: u32,
    pub denominator: u32,
}

/// What a backendRef changes in the requests it gets, after the route's own
/// changes. Written as text so that the Service definition stays hashable.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BackendFilters {
    pub remove_headers: Vec<String>,
    pub set_headers: Vec<(String, String)>,
    pub add_headers: Vec<(String, String)>,
    pub rewrite_host: Option<String>,
    pub rewrite_path: Option<PathRewrite>,
}

/// What a route changes in the request and response, besides modules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteFilters {
    pub cors: Option<super::Cors>,
    pub redirect: Option<Redirect>,
    /// Applied to the request sent to the backend.
    pub request_headers: HeaderEdits,
    /// Applied to the backend's response.
    pub response_headers: HeaderEdits,
    /// Sent to the backend as the Host header.
    pub rewrite_host: Option<String>,
    /// Sent to the backend instead of the request path. The query is kept.
    pub rewrite_path: Option<PathRewrite>,
    pub mirrors: Vec<Mirror>,
}

impl PathRewrite {
    /// The new path for `path`, which the route's normalized `route_path` matched.
    pub fn apply(&self, route_path: &str, path: &str) -> String {
        let replaced = match self {
            Self::Full(full) => return full.clone(),
            Self::Prefix(replacement) => {
                let rest = path
                    .strip_prefix(route_path.trim_end_matches('/'))
                    .unwrap_or(path);
                format!("{}{rest}", replacement.trim_end_matches('/'))
            }
        };

        if replaced.is_empty() {
            "/".to_string()
        } else {
            replaced
        }
    }

    fn validate(&self) -> Result<(), RoutingError> {
        let (Self::Full(path) | Self::Prefix(path)) = self;

        if path.starts_with('/') && path.parse::<http::uri::PathAndQuery>().is_ok() {
            Ok(())
        } else {
            Err(RoutingError::InvalidDefinition(format!(
                "'{path}' is not a path starting with /"
            )))
        }
    }
}

impl BackendFilters {
    /// Checks that the headers, path and host can be written into a request.
    pub(crate) fn validate(&self) -> Result<(), RoutingError> {
        let names = self.remove_headers.iter().map(String::as_str).chain(
            self.set_headers
                .iter()
                .chain(&self.add_headers)
                .map(|(name, _)| name.as_str()),
        );
        for name in names {
            if http::HeaderName::from_bytes(name.as_bytes()).is_err() {
                return Err(RoutingError::InvalidDefinition(format!(
                    "'{name}' is not a header name"
                )));
            }
        }
        for (_, value) in self.set_headers.iter().chain(&self.add_headers) {
            if http::HeaderValue::from_str(value).is_err() {
                return Err(RoutingError::InvalidDefinition(format!(
                    "'{value}' is not a header value"
                )));
            }
        }
        if let Some(path) = &self.rewrite_path {
            path.validate()?;
        }
        if let Some(host) = &self.rewrite_host
            && (host.parse::<http::uri::Authority>().is_err() || host.contains(':'))
        {
            return Err(RoutingError::InvalidDefinition(format!(
                "'{host}' is not a host name"
            )));
        }
        Ok(())
    }

    /// The header changes, with the names and values parsed. Anything that is
    /// not a header is left out: `validate` has refused it before.
    pub fn header_edits(&self) -> HeaderEdits {
        let parse = |(name, value): &(String, String)| {
            Some((
                http::HeaderName::from_bytes(name.as_bytes()).ok()?,
                http::HeaderValue::from_str(value).ok()?,
            ))
        };

        HeaderEdits {
            remove: self
                .remove_headers
                .iter()
                .filter_map(|name| http::HeaderName::from_bytes(name.as_bytes()).ok())
                .collect(),
            set: self.set_headers.iter().filter_map(parse).collect(),
            add: self.add_headers.iter().filter_map(parse).collect(),
        }
    }
}

impl RouteFilters {
    /// Checks that the paths and hosts can be written into a request.
    pub(crate) fn validate(&self) -> Result<(), RoutingError> {
        let redirect = self.redirect.as_ref();
        let paths = [
            redirect.and_then(|redirect| redirect.path.as_ref()),
            self.rewrite_path.as_ref(),
        ];
        let hosts = [
            redirect.and_then(|redirect| redirect.host.as_deref()),
            self.rewrite_host.as_deref(),
        ];

        for path in paths.into_iter().flatten() {
            path.validate()?;
        }

        for mirror in &self.mirrors {
            if mirror.denominator == 0 || mirror.numerator > mirror.denominator {
                return Err(RoutingError::InvalidDefinition(format!(
                    "a mirror share of {} out of {} is not a fraction",
                    mirror.numerator, mirror.denominator
                )));
            }
        }

        for host in hosts.into_iter().flatten() {
            if host.parse::<http::uri::Authority>().is_err() || host.contains(':') {
                return Err(RoutingError::InvalidDefinition(format!(
                    "'{host}' is not a host name"
                )));
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_rewrite_replaces_only_the_matched_part() {
        let cases = [
            ("/api", "/v2", "/api/users", "/v2/users"),
            ("/api", "/v2", "/api", "/v2"),
            ("/api", "/", "/api/users", "/users"),
            ("/api", "/", "/api", "/"),
            ("/", "/v2", "/users", "/v2/users"),
            ("/api", "/v2/", "/api/", "/v2/"),
        ];

        for (route_path, replacement, path, expected) in cases {
            let rewrite = PathRewrite::Prefix(replacement.to_string());
            assert_eq!(rewrite.apply(route_path, path), expected, "{path}");
        }
    }

    #[test]
    fn filters_with_a_bad_path_or_host_are_invalid() {
        let path = RouteFilters {
            rewrite_path: Some(PathRewrite::Full("no-slash".to_string())),
            ..RouteFilters::default()
        };
        let host = RouteFilters {
            rewrite_host: Some("a.example.com:8080".to_string()),
            ..RouteFilters::default()
        };

        assert!(path.validate().is_err());
        assert!(host.validate().is_err());
        assert!(RouteFilters::default().validate().ok().is_some());
    }
}
