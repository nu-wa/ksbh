//! Ways a client has tried to get a request past routing or modules.

use ::std::time::Duration;

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use super::env::{Env, get, port};

/// After a 101 the connection is a raw pipe to the backend. Only a websocket may get one.
pub async fn upgrade_smuggling() -> anyhow::Result<()> {
    let mut env = Env::new("upgrade-smuggling").await?;
    let listener = TcpListener::bind(("127.0.0.1", port(17))).await?;
    let switcher = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buffer = [0u8; 4096];
            if let Ok(1..) = stream.read(&mut buffer).await {
                let answer =
                    b"HTTP/1.1 101 Switching Protocols\r\nupgrade: h2c\r\nconnection: upgrade\r\n\r\n";
                if stream.write_all(answer).await.is_ok() {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    });
    let mut eager = Env::site("eager.test", &[]);
    if let Some(number) = eager.pointer_mut("/paths/0/target/service/port") {
        *number = json!(port(17));
    }
    env.start(&json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[]), eager] }))
        .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    for headers in [
        "upgrade: h2c\r\nhttp2-settings: AAMAAABk\r\n",
        "upgrade: H2C\r\n",
        "upgrade: websocket, h2c\r\n",
        "upgrade: websocket\r\nupgrade: h2c\r\n",
        "upgrade: TLS/1.2\r\n",
        "http2-settings: AAMAAABk\r\n",
    ] {
        env.received.lock().await.clear();
        let response = get("a.test", "/", headers).await?;
        anyhow::ensure!(
            response.starts_with("HTTP/1.1 200"),
            "`{headers:?}` should be answered as a normal request, got `{}`",
            response.lines().next().unwrap_or("nothing")
        );
        let received = env.received.lock().await;
        let received = String::from_utf8_lossy(&received).to_ascii_lowercase();
        anyhow::ensure!(
            !received.contains("upgrade") && !received.contains("http2-settings"),
            "the backend was asked to switch protocols by {headers:?}:\n{received}"
        );
    }

    let response = get("eager.test", "/", "").await?;
    switcher.abort();
    anyhow::ensure!(
        !response.starts_with("HTTP/1.1 101"),
        "a backend switched protocols for a request that did not ask, and the client got the 101"
    );
    Ok(())
}

/// `Connection` lets a client name headers for the proxy to drop. That must not reach headers a
/// module added.
pub async fn connection_header() -> anyhow::Result<()> {
    let mut env = Env::new("connection-header").await?;
    env.start(&json!({
        "certificates": [],
        "modules": [{
            "name": "tag", "type": "misbehave", "weight": 0, "capabilities": ["logging", "storage"],
            "config": { "mode": { "literal": "tag" } },
        }],
        "ingresses": [Env::site("tag.test", &["tag"]), Env::site("plain.test", &[])],
    }))
    .await?;
    env.expect(60, "tag.test", "/", "backend user=").await?;

    env.received.lock().await.clear();
    let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
    stream
        .write_all(b"GET / HTTP/1.1\r\nhost: tag.test\r\nx-mine: 1\r\nx-kept: 1\r\nconnection: close, x-tag, x-mine\r\n\r\n")
        .await?;
    let mut answer = [0u8; 512];
    let _read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut answer)).await;
    {
        let received = env.received.lock().await;
        let received = String::from_utf8_lossy(&received).to_ascii_lowercase();
        anyhow::ensure!(
            received.contains("x-tag: yes"),
            "a client removed the header a module adds:\n{received}"
        );
        anyhow::ensure!(
            received.contains("x-kept: 1") && !received.contains("x-mine"),
            "exactly the client's own named header should be gone:\n{received}"
        );
    }

    for named in ["host", "content-length", "transfer-encoding"] {
        let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
        let request =
            format!("GET / HTTP/1.1\r\nhost: plain.test\r\nconnection: close, {named}\r\n\r\n");
        stream.write_all(request.as_bytes()).await?;
        let mut answer = [0u8; 512];
        let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut answer))
            .await
            .unwrap_or(Ok(0))?;
        anyhow::ensure!(
            answer.starts_with(b"HTTP/1.1 400"),
            "`Connection: {named}` got `{}`",
            String::from_utf8_lossy(answer.get(..read).unwrap_or_default())
        );
    }
    Ok(())
}

/// A module that reads bodies gets them on the Ingress it is attached to, not only as a global
/// module.
pub async fn body_module_on_ingress() -> anyhow::Result<()> {
    let waf: Value = json!({
        "name": "wants-body", "type": "misbehave-body", "weight": 0,
        "capabilities": ["logging", "storage", "request-body"],
        "config": { "mode": { "literal": "wants-body" } },
    });
    let mut env = Env::new("body-module-on-ingress").await?;
    env.start(&json!({
        "certificates": [], "modules": [waf],
        "ingresses": [Env::site("waf.test", &["wants-body"]), Env::site("plain.test", &[])],
    }))
    .await?;
    env.expect(10, "plain.test", "/", "backend user=").await?;

    // The module lets `secret` through and refuses every other body.
    for (body, expected) in [("secret", "HTTP/1.1 200"), ("attack", "HTTP/1.1 50")] {
        let started = tokio::time::Instant::now();
        loop {
            let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
            let request = format!(
                "POST / HTTP/1.1\r\nhost: waf.test\r\ncontent-length: 6\r\nconnection: close\r\n\r\n{body}"
            );
            stream.write_all(request.as_bytes()).await?;
            let mut answer = [0u8; 512];
            let read = tokio::time::timeout(Duration::from_secs(20), stream.read(&mut answer))
                .await
                .unwrap_or(Ok(0))?;
            let answer = String::from_utf8_lossy(answer.get(..read).unwrap_or_default());
            if answer.starts_with(expected) {
                break;
            }
            anyhow::ensure!(
                started.elapsed() < Duration::from_secs(60),
                "a POST of `{body}` got `{}`, expected {expected}",
                answer.lines().next().unwrap_or("nothing")
            );
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    Ok(())
}

/// Modules get query parameters decoded, once. An OIDC code from Google contains a `/`.
pub async fn query_decoding() -> anyhow::Result<()> {
    let mut env = Env::new("query-decoding").await?;
    env.start(&json!({
        "certificates": [],
        "modules": [{
            "name": "query", "type": "misbehave", "weight": 0, "capabilities": ["logging", "storage"],
            "config": { "mode": { "literal": "query" } },
        }],
        "ingresses": [Env::site("query.test", &["query"])],
    }))
    .await?;
    env.expect(
        60,
        "query.test",
        "/?code=4%2F0AV+x%2By%3D%3D&twice=%252F",
        "backend user=",
    )
    .await
}

/// Tomcat and others drop `;...` from each path segment, so `/x/..;/admin` is `/admin` to them. A
/// path that would be another route read that way must not get past that route's modules.
pub async fn path_parameters() -> anyhow::Result<()> {
    let mut env = Env::new("path-parameters").await?;
    let mut admin = Env::site("a.test", &["https-redirect"]);
    if let Some(path) = admin.pointer_mut("/paths/0/path") {
        *path = json!("/admin");
    }
    if let Some(name) = admin.pointer_mut("/name") {
        *name = json!("admin");
    }
    env.start(&json!({
        "certificates": [],
        "ingresses": [admin, Env::site("a.test", &[])],
    }))
    .await?;
    env.expect(60, "a.test", "/admin/page", "HTTP/1.1 301")
        .await?;

    let mut wrong = Vec::new();
    for (path, expected) in [
        ("/admin;x/page", "400"),
        ("/x/..;/admin/page", "400"),
        ("/x/..;a=b/admin/page", "400"),
        ("/;/admin/page", "400"),
        ("/x/%2e%2e;/admin/page", "400"),
        ("/x/..%3B/admin/page", "400"),
        ("/x/..;%2Fadmin/page", "400"),
        ("/x%2F..;/admin/page", "400"),
        ("/admin/..;/public", "400"),
        // Parameters that do not change the route are nobody's business.
        ("/admin/page;v=2", "301"),
        ("/shop;jsessionid=1/cart", "200"),
        ("/shop/cart;jsessionid=1", "200"),
        ("/search/a%3Bb", "200"),
    ] {
        let response = get("a.test", path, "").await?;
        let status = response.split(' ').nth(1).unwrap_or("nothing");
        if status != expected {
            wrong.push(format!("{path} answered {status}, expected {expected}"));
        }
    }
    anyhow::ensure!(wrong.is_empty(), "{}", wrong.join("\n          "));
    Ok(())
}

/// An Ingress can opt out of a global module, unless the operator marked the module as enforced.
/// The module panics, so a request that reaches it is a 5xx.
pub async fn enforced_module() -> anyhow::Result<()> {
    for (enforced, expected) in [(false, "HTTP/1.1 200"), (true, "HTTP/1.1 500")] {
        let mut env = Env::new("enforced-module").await?;
        env.start(&json!({
            "certificates": [],
            "modules": [{ "name": "bad", "type": "misbehave", "weight": 0, "global": true,
                "enforced": enforced, "capabilities": ["logging", "storage"],
                "config": { "mode": { "literal": "panic" } } }],
            "ingresses": [{ "name": "a", "host": "a.test", "excluded_modules": ["bad"],
                "paths": [{ "path": "/", "type": "prefix", "target": { "service": {
                    "host": "127.0.0.1", "port": port(13) } } }] }],
        }))
        .await?;
        env.expect(60, "a.test", "/", expected)
            .await
            .map_err(|error| {
                error.context(format!(
                    "global module with `enforced: {enforced}`, excluded by the Ingress"
                ))
            })?;
        env.holds("a.test", "/", expected).await?;
    }
    Ok(())
}

/// The HTTP to HTTPS redirect is on by default and an Ingress can opt out, unless the operator set
/// it to `enforced`. `off` is the other way round: nothing redirects until an Ingress opts in.
pub async fn https_redirect() -> anyhow::Result<()> {
    let ingresses = |modules: serde_json::Value, excluded: serde_json::Value| {
        json!([{ "name": "a", "host": "a.test", "modules": modules, "excluded_modules": excluded,
            "paths": [{ "path": "/", "type": "prefix", "target": { "service": {
                "host": "127.0.0.1", "port": port(13) } } }] }])
    };
    let cases = [
        ("on", json!([]), json!([]), "HTTP/1.1 301"),
        ("on", json!([]), json!(["https-redirect"]), "HTTP/1.1 200"),
        (
            "enforced",
            json!([]),
            json!(["https-redirect"]),
            "HTTP/1.1 301",
        ),
        ("off", json!([]), json!([]), "HTTP/1.1 200"),
        ("off", json!(["https-redirect"]), json!([]), "HTTP/1.1 301"),
    ];
    for (mode, modules, excluded, expected) in cases {
        let mut env = Env::new("https-redirect").await?;
        env.vars
            .push(("KSBH__PROXY__HTTPS_REDIRECT", mode.to_string()));
        env.start(&json!({
            "certificates": [], "modules": [], "ingresses": ingresses(modules.clone(), excluded.clone()),
        }))
        .await?;
        env.expect(60, "a.test", "/", expected)
            .await
            .map_err(|error| {
                error.context(format!(
                    "mode `{mode}`, Ingress enables {modules} and excludes {excluded}"
                ))
            })?;
    }

    // Where it points: the path and query stay, a port the client wrote becomes the HTTPS
    // listener's, and a WebSocket upgrade is not redirected.
    let mut env = Env::new("https-redirect-location").await?;
    env.vars
        .push(("KSBH__PROXY__HTTPS_REDIRECT", "on".to_string()));
    env.start(&json!({
        "certificates": [], "modules": [], "ingresses": ingresses(json!([]), json!([])),
    }))
    .await?;
    let plain = get("a.test", "/path?q=1", "").await?.to_ascii_lowercase();
    let ported = get("a.test:8080", "/x", "").await?.to_ascii_lowercase();
    let upgrade = get(
        "a.test",
        "/",
        "upgrade: websocket\r\nconnection: upgrade\r\n",
    )
    .await?;
    let claimed = get("a.test:443", "/", "").await?;
    let https_port = port(11);
    let mut wrong = Vec::new();
    if !claimed.starts_with("HTTP/1.1 301") {
        wrong.push("plain HTTP that claimed port 443 was not redirected".to_string());
    }
    if !plain.contains("location: https://a.test/path?q=1\r\n") {
        wrong.push(format!("a request without a port got `{plain}`"));
    }
    if !ported.contains(&format!("location: https://a.test:{https_port}/x\r\n")) {
        wrong.push(format!("a request with a port got `{ported}`"));
    }
    if upgrade.starts_with("HTTP/1.1 301") {
        wrong.push("a WebSocket upgrade was redirected".to_string());
    }
    anyhow::ensure!(wrong.is_empty(), "{}", wrong.join("\n          "));
    drop(env);

    // Behind a Service or NodePort, clients reach HTTPS on another port than the listener's.
    let mut env = Env::new("https-redirect-port").await?;
    env.vars
        .push(("KSBH__PROXY__HTTPS_REDIRECT", "on".to_string()));
    env.vars
        .push(("KSBH__PROXY__HTTPS_REDIRECT_PORT", "30443".to_string()));
    env.start(&json!({
        "certificates": [], "modules": [], "ingresses": ingresses(json!([]), json!([])),
    }))
    .await?;
    let ported = get("a.test:8080", "/x", "").await?.to_ascii_lowercase();
    anyhow::ensure!(
        ported.contains("location: https://a.test:30443/x\r\n"),
        "with https_redirect_port set, a request with a port got `{ported}`"
    );
    Ok(())
}
