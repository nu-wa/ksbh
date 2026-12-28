//! HTTPRoute filters: redirects, rewrites and header modifiers.

use super::{
    super::{
        APPS,
        cluster::{Cluster, Request},
    },
    route, wait_for,
};

pub fn run(cluster: &Cluster) -> anyhow::Result<()> {
    let rules = r#"    - matches: [{path: {type: PathPrefix, value: /old}}]
      filters: [{type: RequestRedirect, requestRedirect: {path: {type: ReplacePrefixMatch, replacePrefixMatch: /new}}}]
    - matches: [{path: {type: PathPrefix, value: /moved}}]
      filters: [{type: RequestRedirect, requestRedirect: {scheme: https, hostname: elsewhere.test, port: 8443, statusCode: 301}}]
    - matches: [{path: {type: PathPrefix, value: /api}}]
      filters:
        - {type: RequestHeaderModifier, requestHeaderModifier: {set: [{name: x-env, value: e2e}], remove: [x-debug]}}
        - {type: ResponseHeaderModifier, responseHeaderModifier: {set: [{name: x-served-by, value: ksbh}], remove: [content-type]}}
        - {type: URLRewrite, urlRewrite: {hostname: rewritten.test, path: {type: ReplacePrefixMatch, replacePrefixMatch: /v2}}}
      backendRefs: [{name: beta, port: 80}]
    - matches: [{path: {type: PathPrefix, value: /mirror}}]
      filters: [{type: RequestMirror, requestMirror: {backendRef: {name: shadow, port: 80}}}]
      backendRefs: [{name: alpha, port: 80}]
    - matches: [{path: {type: PathPrefix, value: /unsupported}}]
      backendRefs:
        - name: alpha
          port: 80
          filters: [{type: RequestRedirect, requestRedirect: {hostname: elsewhere.test}}]
    - backendRefs: [{name: alpha, port: 80}]
"#;
    cluster.apply(&route("gw-partial", "edge", rules))?;
    cluster.expect_http("gw-partial.test", "/", 200, "Name: alpha")?;

    let old = Request {
        host: "gw-partial.test",
        path: "/old/page?q=1",
        ..Request::default()
    };
    cluster.expect(&old, "302 to /new/page?q=1", |response| {
        response.status == 302
            && response.header("location") == Some("http://gw-partial.test/new/page?q=1")
    })?;
    let moved = Request {
        path: "/moved",
        ..old
    };
    cluster.expect(
        &moved,
        "301 to https://elsewhere.test:8443/moved",
        |response| {
            response.status == 301
                && response.header("location") == Some("https://elsewhere.test:8443/moved")
        },
    )?;
    println!("  ok  RequestRedirect filters answer with the redirect they describe");

    let api = Request {
        host: "gw-partial.test",
        path: "/api/users",
        headers: &["X-Debug: 1"],
        ..Request::default()
    };
    cluster.expect(&api, "the rewritten request", |response| {
        response.status == 200
            && response.body.contains("GET /v2/users")
            && response.body.contains("Host: rewritten.test")
            && response.body.contains("X-Env: e2e")
            && !response.body.contains("X-Debug")
    })?;
    println!("  ok  URLRewrite and RequestHeaderModifier filters change the proxied request");
    cluster.expect(&api, "the modified response headers", |response| {
        response.header("x-served-by") == Some("ksbh") && response.header("content-type").is_none()
    })?;
    println!("  ok  a ResponseHeaderModifier filter changes the backend's response headers");

    // nginx logs every request it gets, so its log shows the copies.
    cluster.apply(&format!(
        r#"apiVersion: apps/v1
kind: Deployment
metadata:
  name: shadow
  namespace: {APPS}
spec:
  selector:
    matchLabels: {{app: shadow}}
  template:
    metadata:
      labels: {{app: shadow}}
    spec:
      containers:
        - name: nginx
          image: nginx:1.27-alpine
---
apiVersion: v1
kind: Service
metadata:
  name: shadow
  namespace: {APPS}
spec:
  selector: {{app: shadow}}
  ports:
    - port: 80
"#
    ))?;
    cluster.kubectl(&[
        "-n",
        APPS,
        "wait",
        "--for=condition=Available",
        "--timeout=180s",
        "deployment/shadow",
    ])?;
    cluster.expect_http("gw-partial.test", "/mirror/probe", 200, "Name: alpha")?;
    let deadline = ::std::time::Instant::now() + ::std::time::Duration::from_secs(60);
    // The route learns about the shadow Service through a watch, so each try
    // sends a new request.
    let probe = Request {
        host: "gw-partial.test",
        path: "/mirror/probe",
        ..Request::default()
    };
    loop {
        cluster.send(&probe)?;
        let log = cluster.kubectl(&["-n", APPS, "logs", "deployment/shadow"])?;
        if log.contains("GET /mirror/probe") {
            break;
        }
        anyhow::ensure!(
            ::std::time::Instant::now() < deadline,
            "the mirror never got a copy of the request: {log}"
        );
        ::std::thread::sleep(::std::time::Duration::from_secs(1));
    }
    println!(
        "  ok  a RequestMirror filter copies requests to its backend, and the client gets the main one's answer"
    );

    cluster.expect_http("gw-partial.test", "/unsupported", 500, "")?;
    let partial = r#"{.status.parents[0].conditions[?(@.type=="PartiallyInvalid")].reason}"#;
    wait_for(cluster, "httproute/gw-partial", partial, "UnsupportedValue")?;
    println!("  ok  a rule with an unsupported filter answers 500 and is reported");
    Ok(())
}
