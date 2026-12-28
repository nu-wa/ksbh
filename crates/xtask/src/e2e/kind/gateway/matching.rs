//! Matches on query parameters, method and headers, and weighted backends.

use super::{
    super::cluster::{Cluster, Request, Response},
    route,
};

pub fn run(cluster: &Cluster) -> anyhow::Result<()> {
    let rules = r#"    - matches: [{path: {type: PathPrefix, value: /}, queryParams: [{name: variant, value: b}]}]
      backendRefs: [{name: beta, port: 80}]
    - matches: [{path: {type: PathPrefix, value: /}, method: POST}]
      backendRefs: [{name: beta, port: 80}]
    - matches: [{path: {type: PathPrefix, value: /}, headers: [{name: x-canary, value: "1"}]}]
      backendRefs: [{name: beta, port: 80}]
    - backendRefs: [{name: alpha, port: 80}]
"#;
    cluster.apply(&route("gw-match", "edge", rules))?;
    cluster.expect_http("gw-match.test", "/?variant=b", 200, "Name: beta")?;
    cluster.expect_http("gw-match.test", "/?variant=a", 200, "Name: alpha")?;
    println!("  ok  a rule that matches a query parameter wins over the same path without it");

    let alpha = |response: &Response| response.body.contains("Name: alpha");
    let beta = |response: &Response| response.body.contains("Name: beta");
    let post = Request {
        host: "gw-match.test",
        path: "/",
        method: Some("POST"),
        ..Request::default()
    };
    cluster.expect(&post, "beta", beta)?;
    cluster.expect_http("gw-match.test", "/", 200, "Name: alpha")?;
    println!("  ok  a rule that matches a method takes only that method");

    let canary = |value: &'static [&'static str]| Request {
        host: "gw-match.test",
        path: "/",
        headers: value,
        ..Request::default()
    };
    cluster.expect(&canary(&["X-Canary: 1"]), "beta", beta)?;
    cluster.expect(&canary(&["X-Canary: 2"]), "alpha", alpha)?;
    println!("  ok  a rule that matches a header takes only that header value");

    let rules = r#"    - matches: [{path: {type: RegularExpression, value: "/users/[0-9]+"}}]
      backendRefs: [{name: beta, port: 80}]
    - matches: [{path: {type: PathPrefix, value: /}, headers: [{name: x-ver, type: RegularExpression, value: "v[0-9]+"}]}]
      backendRefs: [{name: beta, port: 80}]
    - backendRefs: [{name: alpha, port: 80}]
"#;
    cluster.apply(&route("gw-regex", "edge", rules))?;
    cluster.expect_http("gw-regex.test", "/users/42", 200, "Name: beta")?;
    cluster.expect_http("gw-regex.test", "/users/x", 200, "Name: alpha")?;
    cluster.expect_http("gw-regex.test", "/users/42/x", 200, "Name: alpha")?;
    println!("  ok  a path regular expression matches the whole path");

    let version = |value: &'static [&'static str]| Request {
        host: "gw-regex.test",
        path: "/",
        headers: value,
        ..Request::default()
    };
    cluster.expect(&version(&["X-Ver: v12"]), "beta", beta)?;
    cluster.expect(&version(&["X-Ver: xv12"]), "alpha", alpha)?;
    println!("  ok  a header regular expression matches the whole value");

    let rules = r#"    - backendRefs: [{name: alpha, port: 80, weight: 1}, {name: beta, port: 80, weight: 1}]
    - matches: [{path: {type: PathPrefix, value: /zero}}]
      backendRefs: [{name: alpha, port: 80, weight: 1}, {name: beta, port: 80, weight: 0}]
"#;
    cluster.apply(&route("gw-split", "edge", rules))?;
    cluster.expect_http("gw-split.test", "/", 200, "Name: alpha")?;
    cluster.expect_http("gw-split.test", "/", 200, "Name: beta")?;
    println!("  ok  a rule with weighted backendRefs sends requests to each of them");

    let zero = Request {
        host: "gw-split.test",
        path: "/zero",
        ..Request::default()
    };
    cluster.expect(&zero, "alpha", alpha)?;
    cluster.expect_every(&zero, 30, "from alpha", alpha)?;
    println!("  ok  a backendRef with weight 0 gets no requests");
    Ok(())
}
