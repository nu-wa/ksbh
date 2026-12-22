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
            any_host: if any_host_routes.is_empty() {
                None
            } else {
                Some(HostRoutes::new(any_host_routes))
            },
            fallback,
        }
    }

    pub fn find(&self, host: &str, path: &str) -> Option<Arc<MatchedRoute>> {
        if let Some(routes) = self.exact_hosts.get(host) {
            return routes.find(path).or_else(|| self.fallback.clone());
        }

        if let Some((_, suffix)) = host.split_once('.')
            && let Some(routes) = self.wildcard_hosts.get(suffix)
        {
            return routes.find(path).or_else(|| self.fallback.clone());
        }

        if let Some(routes) = &self.any_host {
            return routes.find(path).or_else(|| self.fallback.clone());
        }

        self.fallback.clone()
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::routing::{ModuleChain, PathType, RouteTarget};

    fn matched() -> Arc<MatchedRoute> {
        Arc::new(MatchedRoute {
            target: RouteTarget::Static {
                list_directory: None,
            },
            module_chain: ModuleChain::default(),
            https_redirect: None,
            compression: None,
        })
    }

    fn route(path: &str, path_type: PathType, matched_route: &Arc<MatchedRoute>) -> Route {
        Route {
            path: path.to_string(),
            path_type,
            matched_route: Arc::clone(matched_route),
        }
    }

    fn is_same(found: Option<Arc<MatchedRoute>>, expected: &Arc<MatchedRoute>) -> bool {
        found.is_some_and(|found| Arc::ptr_eq(&found, expected))
    }

    #[test]
    fn host_precedence_is_exact_then_wildcard_then_any() {
        let exact = matched();
        let wildcard = matched();
        let any = matched();
        let table = RouteTable::new(
            vec![
                (
                    HostMatch::Exact("a.example.com".to_string()),
                    route("/", PathType::Prefix, &exact),
                ),
                (
                    HostMatch::Wildcard("example.com".to_string()),
                    route("/", PathType::Prefix, &wildcard),
                ),
                (HostMatch::Any, route("/", PathType::Prefix, &any)),
            ],
            None,
        );

        assert!(is_same(table.find("a.example.com", "/"), &exact));
        assert!(is_same(table.find("b.example.com", "/"), &wildcard));
        assert!(is_same(table.find("other.test", "/"), &any));
    }

    #[test]
    fn default_applies_only_when_no_host_route_matches() {
        let exact = matched();
        let default = matched();
        let table = RouteTable::new(
            vec![(
                HostMatch::Exact("a.example.com".to_string()),
                route("/", PathType::Prefix, &exact),
            )],
            Some(Arc::clone(&default)),
        );

        assert!(is_same(table.find("other.test", "/"), &default));
        assert!(is_same(table.find("a.example.com", "/"), &exact));

        let no_default = RouteTable::new(Vec::new(), None);
        assert!(no_default.find("other.test", "/").is_none());
    }

    #[test]
    fn wildcard_matches_one_label_only() {
        let wildcard = matched();
        let table = RouteTable::new(
            vec![(
                HostMatch::Wildcard("example.com".to_string()),
                route("/", PathType::Prefix, &wildcard),
            )],
            None,
        );

        assert!(is_same(table.find("a.example.com", "/"), &wildcard));
        assert!(table.find("example.com", "/").is_none());
        assert!(table.find("a.b.example.com", "/").is_none());
    }

    #[test]
    fn exact_host_path_miss_does_not_fall_through() {
        let exact = matched();
        let wildcard = matched();
        let any = matched();
        let default = matched();
        let table = RouteTable::new(
            vec![
                (
                    HostMatch::Exact("a.example.com".to_string()),
                    route("/x", PathType::Prefix, &exact),
                ),
                (
                    HostMatch::Wildcard("example.com".to_string()),
                    route("/", PathType::Prefix, &wildcard),
                ),
                (HostMatch::Any, route("/", PathType::Prefix, &any)),
            ],
            Some(Arc::clone(&default)),
        );

        assert!(is_same(table.find("a.example.com", "/y"), &default));
    }

    #[test]
    fn wildcard_host_path_miss_does_not_fall_through() {
        let wildcard = matched();
        let any = matched();
        let default = matched();
        let table = RouteTable::new(
            vec![
                (
                    HostMatch::Wildcard("example.com".to_string()),
                    route("/x", PathType::Prefix, &wildcard),
                ),
                (HostMatch::Any, route("/", PathType::Prefix, &any)),
            ],
            Some(Arc::clone(&default)),
        );

        assert!(is_same(table.find("b.example.com", "/y"), &default));
    }

    #[test]
    fn prefix_is_path_segment_aware() {
        let foo = matched();
        let table = RouteTable::new(
            vec![(HostMatch::Any, route("/foo", PathType::Prefix, &foo))],
            None,
        );

        assert!(is_same(table.find("h.test", "/foo"), &foo));
        assert!(is_same(table.find("h.test", "/foo/x"), &foo));
        assert!(table.find("h.test", "/foobar").is_none());
    }

    #[test]
    fn longest_match_wins() {
        let short = matched();
        let long = matched();
        let table = RouteTable::new(
            vec![
                (HostMatch::Any, route("/foo", PathType::Prefix, &short)),
                (HostMatch::Any, route("/foo/bar", PathType::Prefix, &long)),
            ],
            None,
        );

        assert!(is_same(table.find("h.test", "/foo/bar/baz"), &long));
        assert!(is_same(table.find("h.test", "/foo/x"), &short));
    }

    #[test]
    fn exact_beats_prefix_on_same_path() {
        let exact = matched();
        let prefix = matched();
        let table = RouteTable::new(
            vec![
                (HostMatch::Any, route("/foo", PathType::Prefix, &prefix)),
                (HostMatch::Any, route("/foo", PathType::Exact, &exact)),
            ],
            None,
        );

        assert!(is_same(table.find("h.test", "/foo"), &exact));
        assert!(is_same(table.find("h.test", "/foo/x"), &prefix));
    }

    #[test]
    fn insertion_order_does_not_change_result() {
        let exact = matched();
        let prefix = matched();
        let longer = matched();
        let other = matched();
        let forward = vec![
            (HostMatch::Any, route("/foo", PathType::Exact, &exact)),
            (HostMatch::Any, route("/foo", PathType::Prefix, &prefix)),
            (HostMatch::Any, route("/foo/bar", PathType::Prefix, &longer)),
            (HostMatch::Any, route("/x", PathType::Exact, &other)),
        ];
        let backward: Vec<_> = forward.iter().cloned().rev().collect();
        let forward_table = RouteTable::new(forward, None);
        let backward_table = RouteTable::new(backward, None);

        assert!(is_same(forward_table.find("h.test", "/foo"), &exact));
        for path in ["/foo", "/foo/bar", "/foo/bar/baz", "/foo/x", "/x", "/zzz"] {
            assert_eq!(
                forward_table
                    .find("h.test", path)
                    .map(|found| Arc::as_ptr(&found)),
                backward_table
                    .find("h.test", path)
                    .map(|found| Arc::as_ptr(&found)),
                "path {path}"
            );
        }
    }
}
