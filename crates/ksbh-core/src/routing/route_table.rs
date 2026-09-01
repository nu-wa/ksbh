use ::std::{collections::HashMap, sync::Arc};

use super::{HostMatch, HostRoutes, MatchedRoute, Route};

pub struct RouteTable {
    exact_hosts: HashMap<String, HostRoutes>,
    wildcard_hosts: HashMap<String, HostRoutes>,
    any_host: Option<HostRoutes>,
    fallback: Option<Arc<MatchedRoute>>,
}

impl RouteTable {
    pub fn new(elements: Vec<(HostMatch, Route)>, fallback: Option<Arc<MatchedRoute>>) -> Self {
        let mut exact_hosts: HashMap<String, Vec<Route>> = HashMap::new();
        let mut wildcard_hosts: HashMap<String, Vec<Route>> = HashMap::new();
        let mut any_host_routes = vec![];

        for (host_match, route) in elements {
            match host_match {
                HostMatch::Exact(exact_host) => {
                    exact_hosts.entry(exact_host).or_default().push(route);
                }
                HostMatch::Wildcard(wildcard_host) => {
                    wildcard_hosts.entry(wildcard_host).or_default().push(route);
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
            any_host: if !any_host_routes.is_empty() {
                Some(HostRoutes::new(any_host_routes))
            } else {
                None
            },
            fallback,
        }
    }

    pub fn find(&self, host: &str, path: &str) -> Option<Arc<MatchedRoute>> {
        if let Some(exact_hosts) = self.exact_hosts.get(host)
            && let Some(matched_route) = exact_hosts.find(path)
        {
            return Some(matched_route);
        }

        if let Some(split) = host.split_once('.')
            && let Some(wildcard_hosts) = self.wildcard_hosts.get(split.1)
            && let Some(matched_route) = wildcard_hosts.find(path)
        {
            return Some(matched_route);
        }

        if let Some(any_hosts) = &self.any_host
            && let Some(matched_route) = any_hosts.find(path)
        {
            return Some(matched_route);
        }

        self.fallback.clone()
    }
}

#[cfg(test)]
mod tests {
    use crate::routing::{ModuleChain, PathType, Route, RouteTargetDefinition};

    use super::*;

    #[test]
    fn test_find() {
        let mut exact_hosts = HashMap::new();
        let mut wildcard_hosts = HashMap::new();
        let matched_route = Arc::new(MatchedRoute {
            target: RouteTargetDefinition::Service {
                host: "127.0.0.1".to_string(),
                port: 443,
            },
            module_chain: ModuleChain,
        });
        let matched_route2 = Arc::new(MatchedRoute {
            target: RouteTargetDefinition::Service {
                host: "127.0.0.1".to_string(),
                port: 80,
            },
            module_chain: ModuleChain,
        });
        let matched_fallback = Arc::new(MatchedRoute {
            target: RouteTargetDefinition::Service {
                host: "127.0.0.1".to_string(),
                port: 1337,
            },
            module_chain: ModuleChain,
        });

        let host_routes = HostRoutes::new(vec![Route {
            path_type: PathType::Exact,
            path: "/".to_string(),
            matched_route: matched_route.clone(),
        }]);

        exact_hosts.insert("example.com".to_string(), host_routes.clone());
        wildcard_hosts.insert(
            "example.com".to_string(),
            HostRoutes::new(vec![Route {
                path_type: PathType::Exact,
                path: "/some_path/".to_string(),
                matched_route: matched_route2.clone(),
            }]),
        );

        let route_table = RouteTable {
            exact_hosts,
            wildcard_hosts,
            any_host: None,
            fallback: Some(matched_fallback.clone()),
        };

        assert_eq!(route_table.find("example.com", "/"), Some(matched_route));
        assert_eq!(
            route_table.find("api.example.com", "/some_path/"),
            Some(matched_route2)
        );
        assert_eq!(
            route_table.find("some.api.example.com", "/"),
            Some(matched_fallback.clone())
        );
        assert_eq!(route_table.find("rust.com", "/"), Some(matched_fallback));
    }
}
