/// Matches Kubernetes Ingress definition, for now ImplementationSpecific is just Prefix.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PathType {
    Exact,
    Prefix,
    ImplementationSpecific,
}

impl PathType {
    pub fn matches(&self, route_path: &str, request_path: &str) -> bool {
        match self {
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
