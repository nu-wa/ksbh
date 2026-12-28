use super::*;
use crate::routing::{ModuleChain, PathType, Patterns, RouteConditions, RouteTarget};

fn matched() -> Arc<MatchedRoute> {
    Arc::new(MatchedRoute {
        target: RouteTarget::Static {
            list_directory: None,
        },
        module_chain: ModuleChain::default(),
        https_redirect: None,
        compression: None,
        filters: crate::routing::RouteFilters::default(),
        path: String::new(),
    })
}

fn route(path: &str, path_type: PathType, matched_route: &Arc<MatchedRoute>) -> Route {
    Route {
        patterns: crate::routing::Patterns::default(),
        path: path.to_string(),
        path_type,
        scheme: super::super::RouteScheme::Any,
        conditions: RouteConditions::default(),
        matched_route: Arc::clone(matched_route),
    }
}

/// Looks up a GET request without headers or query.
fn find(table: &RouteTable, host: &str, path: &str, secure: bool) -> Option<Arc<MatchedRoute>> {
    table.find(&RouteRequest {
        host,
        path,
        secure,
        method: &http::Method::GET,
        headers: &http::HeaderMap::new(),
        query: None,
    })
}

fn is_same(found: Option<Arc<MatchedRoute>>, expected: &Arc<MatchedRoute>) -> bool {
    found.is_some_and(|found| Arc::ptr_eq(&found, expected))
}

#[test]
fn a_route_for_one_scheme_never_hides_the_other_scheme() {
    let secure_only = matched();
    let plain_any_host = matched();
    let table = RouteTable::new(
        vec![
            (
                HostMatch::Exact("a.example.com".to_string()),
                Route {
                    scheme: super::super::RouteScheme::Https,
                    ..route("/", PathType::Prefix, &secure_only)
                },
            ),
            (
                HostMatch::Any,
                Route {
                    scheme: super::super::RouteScheme::Http,
                    ..route("/", PathType::Prefix, &plain_any_host)
                },
            ),
        ],
        None,
    );

    assert!(is_same(
        find(&table, "a.example.com", "/", true),
        &secure_only
    ));
    assert!(is_same(
        find(&table, "a.example.com", "/", false),
        &plain_any_host
    ));
    assert!(find(&table, "b.example.com", "/", true).is_none());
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

    assert!(is_same(find(&table, "a.example.com", "/", false), &exact));
    assert!(is_same(
        find(&table, "b.example.com", "/", false),
        &wildcard
    ));
    assert!(is_same(find(&table, "other.test", "/", false), &any));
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

    assert!(is_same(find(&table, "other.test", "/", false), &default));
    assert!(is_same(find(&table, "a.example.com", "/", false), &exact));

    let no_default = RouteTable::new(Vec::new(), None);
    assert!(find(&no_default, "other.test", "/", false).is_none());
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

    assert!(is_same(
        find(&table, "a.example.com", "/", false),
        &wildcard
    ));
    assert!(find(&table, "example.com", "/", false).is_none());
    assert!(find(&table, "a.b.example.com", "/", false).is_none());
}

#[test]
fn suffix_matches_any_number_of_labels_and_the_longest_wins() {
    let short = matched();
    let long = matched();
    let table = RouteTable::new(
        vec![
            (
                HostMatch::Suffix("example.com".to_string()),
                route("/", PathType::Prefix, &short),
            ),
            (
                HostMatch::Suffix("b.example.com".to_string()),
                route("/", PathType::Prefix, &long),
            ),
        ],
        None,
    );

    assert!(is_same(find(&table, "a.example.com", "/", false), &short));
    assert!(is_same(find(&table, "a.c.example.com", "/", false), &short));
    assert!(is_same(find(&table, "a.b.example.com", "/", false), &long));
    assert!(find(&table, "example.com", "/", false).is_none());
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

    assert!(is_same(
        find(&table, "a.example.com", "/y", false),
        &default
    ));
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

    assert!(is_same(
        find(&table, "b.example.com", "/y", false),
        &default
    ));
}

#[test]
fn prefix_is_path_segment_aware() {
    let foo = matched();
    let table = RouteTable::new(
        vec![(HostMatch::Any, route("/foo", PathType::Prefix, &foo))],
        None,
    );

    assert!(is_same(find(&table, "h.test", "/foo", false), &foo));
    assert!(is_same(find(&table, "h.test", "/foo/x", false), &foo));
    assert!(find(&table, "h.test", "/foobar", false).is_none());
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

    assert!(is_same(
        find(&table, "h.test", "/foo/bar/baz", false),
        &long
    ));
    assert!(is_same(find(&table, "h.test", "/foo/x", false), &short));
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

    assert!(is_same(find(&table, "h.test", "/foo", false), &exact));
    assert!(is_same(find(&table, "h.test", "/foo/x", false), &prefix));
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

    assert!(is_same(
        find(&forward_table, "h.test", "/foo", false),
        &exact
    ));
    for path in ["/foo", "/foo/bar", "/foo/bar/baz", "/foo/x", "/x", "/zzz"] {
        assert_eq!(
            find(&forward_table, "h.test", path, false).map(|found| Arc::as_ptr(&found)),
            find(&backward_table, "h.test", path, false).map(|found| Arc::as_ptr(&found)),
            "path {path}"
        );
    }
}

#[test]
fn the_route_with_more_conditions_is_tried_first() {
    let plain = matched();
    let by_header = matched();
    let by_method_and_query = matched();
    let conditioned = |matched_route: &Arc<MatchedRoute>, conditions: RouteConditions| {
        let found = Route {
            conditions,
            ..route("/", PathType::Prefix, matched_route)
        };
        (HostMatch::Any, found)
    };
    let table = RouteTable::new(
        vec![
            conditioned(&plain, RouteConditions::default()),
            conditioned(
                &by_header,
                RouteConditions {
                    headers: vec![(http::HeaderName::from_static("x-canary"), "yes".to_string())],
                    ..Default::default()
                },
            ),
            conditioned(
                &by_method_and_query,
                RouteConditions {
                    method: Some(http::Method::POST),
                    query: vec![("debug".to_string(), "on off".to_string())],
                    ..Default::default()
                },
            ),
        ],
        None,
    );
    let mut headers = http::HeaderMap::new();
    headers.insert("x-canary", http::HeaderValue::from_static("yes"));
    let request = |method: &'static http::Method, query: Option<&'static str>| RouteRequest {
        host: "h.test",
        path: "/x",
        secure: false,
        method,
        headers: &headers,
        query,
    };

    // The method comes before headers, so a POST with the query wins.
    let post = request(&http::Method::POST, Some("a=1&debug=on%20off"));
    assert!(is_same(table.find(&post), &by_method_and_query));
    let get = request(&http::Method::GET, Some("debug=on%20off"));
    assert!(is_same(table.find(&get), &by_header));
    assert!(is_same(find(&table, "h.test", "/x", false), &plain));
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]
#[test]
fn patterns_match_the_whole_path_header_and_query_value() -> Result<(), crate::routing::RoutingError>
{
    let matched = matched();
    let conditions = RouteConditions {
        header_patterns: vec![(http::HeaderName::from_static("x-v"), "v[0-9]+".to_string())],
        query_patterns: vec![("id".to_string(), "[a-f0-9]{4}".to_string())],
        ..RouteConditions::default()
    };
    let patterns =
        crate::routing::Patterns::compile(&PathType::Regex, "/users/[0-9]+", &conditions)?;
    let table = RouteTable::new(
        vec![(
            HostMatch::Any,
            Route {
                patterns,
                path: "/users/[0-9]+".to_string(),
                path_type: PathType::Regex,
                scheme: crate::routing::RouteScheme::Any,
                conditions,
                matched_route: Arc::clone(&matched),
            },
        )],
        None,
    );
    let find = |path: &str, header: &str, query: &str| {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            "x-v",
            http::HeaderValue::from_str(header)
                .unwrap_or_else(|_| http::HeaderValue::from_static("")),
        );
        table.find(&RouteRequest {
            host: "a.test",
            path,
            secure: false,
            method: &http::Method::GET,
            headers: &headers,
            query: Some(query),
        })
    };

    assert!(is_same(find("/users/42", "v7", "id=ab12"), &matched));
    assert!(find("/users/42/x", "v7", "id=ab12").is_none());
    assert!(find("/users/x", "v7", "id=ab12").is_none());
    assert!(find("/users/42", "xv7", "id=ab12").is_none());
    assert!(find("/users/42", "v7", "id=ab123").is_none());
    assert!(
        Patterns::compile(&PathType::Regex, "(", &RouteConditions::default())
            .ok()
            .is_none()
    );

    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]
#[test]
fn a_path_pattern_wins_over_a_root_prefix() -> Result<(), crate::routing::RoutingError> {
    let pattern = matched();
    let root = matched();
    let conditions = RouteConditions::default();
    let patterns = Patterns::compile(&PathType::Regex, "/users/[0-9]+", &conditions)?;
    let table = RouteTable::new(
        vec![
            (HostMatch::Any, route("/", PathType::Prefix, &root)),
            (
                HostMatch::Any,
                Route {
                    patterns,
                    path: "/users/[0-9]+".to_string(),
                    path_type: PathType::Regex,
                    scheme: crate::routing::RouteScheme::Any,
                    conditions,
                    matched_route: Arc::clone(&pattern),
                },
            ),
        ],
        None,
    );

    assert!(is_same(
        find(&table, "a.test", "/users/42", false),
        &pattern
    ));
    assert!(is_same(find(&table, "a.test", "/users/x", false), &root));

    Ok(())
}
