use ::std::{collections::HashMap, sync::Arc};

use super::{HostMatch, HostRoutes, MatchedRoute, Route, RouteRequest};

/// Routes by host for one kind of request: plain HTTP or HTTPS.
struct HostIndex {
    exact_hosts: HashMap<String, HostRoutes>,
    wildcard_hosts: HashMap<String, HostRoutes>,
    suffix_hosts: HashMap<String, HostRoutes>,
    any_host: Option<HostRoutes>,
}

/// Two host indexes, one for plain HTTP and one for HTTPS, so that a route for
/// one scheme never hides a route for the other. A route for both schemes is
/// in both.
pub struct RouteTable {
    plain: HostIndex,
    secure: HostIndex,
    fallback: Option<Arc<MatchedRoute>>,
}

impl HostIndex {
    fn new(elements: impl Iterator<Item = (HostMatch, Route)>) -> Self {
        let mut exact_hosts: HashMap<String, Vec<Route>> = HashMap::new();
        let mut wildcard_hosts: HashMap<String, Vec<Route>> = HashMap::new();
        let mut suffix_hosts: HashMap<String, Vec<Route>> = HashMap::new();
        let mut any_host_routes = vec![];

        for (host_match, route) in elements {
            match host_match {
                HostMatch::Exact(exact_host) => {
                    exact_hosts.entry(exact_host).or_default().push(route);
                }
                HostMatch::Wildcard(wildcard_host) => {
                    wildcard_hosts.entry(wildcard_host).or_default().push(route);
                }
                HostMatch::Suffix(suffix) => {
                    suffix_hosts.entry(suffix).or_default().push(route);
                }
                HostMatch::Any => {
                    any_host_routes.push(route);
                }
            }
        }

        Self {
            exact_hosts: exact_hosts
                .into_iter()
                .map(|(k, v)| (k, HostRoutes::new(v)))
                .collect(),
            wildcard_hosts: wildcard_hosts
                .into_iter()
                .map(|(k, v)| (k, HostRoutes::new(v)))
                .collect(),
            suffix_hosts: suffix_hosts
                .into_iter()
                .map(|(k, v)| (k, HostRoutes::new(v)))
                .collect(),
            any_host: if any_host_routes.is_empty() {
                None
            } else {
                Some(HostRoutes::new(any_host_routes))
            },
        }
    }

    /// The route for a request among the most specific host's routes. A
    /// request that misses there does not fall through to a less specific host.
    fn find(&self, request: &RouteRequest) -> Option<Arc<MatchedRoute>> {
        if let Some(routes) = self.exact_hosts.get(request.host) {
            return routes.find(request);
        }

        if let Some((_, suffix)) = request.host.split_once('.')
            && let Some(routes) = self.wildcard_hosts.get(suffix)
        {
            return routes.find(request);
        }

        // Suffix wildcards cover any number of labels: the longest one wins.
        let mut rest = request.host;
        while let Some((_, suffix)) = rest.split_once('.') {
            if let Some(routes) = self.suffix_hosts.get(suffix) {
                return routes.find(request);
            }
            rest = suffix;
        }

        self.any_host
            .as_ref()
            .and_then(|routes| routes.find(request))
    }
}

impl RouteTable {
    pub fn new(elements: Vec<(HostMatch, Route)>, fallback: Option<Arc<MatchedRoute>>) -> Self {
        let plain = elements
            .iter()
            .filter(|(_, route)| route.scheme.serves(false))
            .cloned();
        let secure = elements
            .iter()
            .filter(|(_, route)| route.scheme.serves(true))
            .cloned();

        Self {
            plain: HostIndex::new(plain),
            secure: HostIndex::new(secure),
            fallback,
        }
    }

    /// The route for a request, or the fallback.
    pub fn find(&self, request: &RouteRequest) -> Option<Arc<MatchedRoute>> {
        let index = if request.secure {
            &self.secure
        } else {
            &self.plain
        };

        index.find(request).or_else(|| self.fallback.clone())
    }
}

#[cfg(test)]
mod tests;
