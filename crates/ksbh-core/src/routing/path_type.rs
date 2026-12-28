/// Matches Kubernetes Ingress definition, for now ImplementationSpecific is just Prefix.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PathType {
    Exact,
    /// The route's path is a regular expression that must match the whole request path.
    /// A `Route` matches it with its compiled expression, not through `matches`. Routes are
    /// ranked by the length of their path, so the expression's length stands for how specific
    /// it is, and an `Exact` path of the same length ranks first.
    Regex,
    Prefix,
    ImplementationSpecific,
}

impl PathType {
    pub fn matches(&self, route_path: &str, request_path: &str) -> bool {
        match self {
            Self::Regex => false,
            Self::Exact => request_path == route_path,
            Self::Prefix | Self::ImplementationSpecific => {
                let route_path = route_path.trim_end_matches('/');

                route_path.is_empty()
                    || request_path == route_path
                    || request_path
                        .strip_prefix(route_path)
                        .is_some_and(|rest| rest.starts_with('/'))
            }
        }
    }
}
