//! Ordinary traffic that must not be broken by the proxy.

use ::std::time::Duration;

use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use super::env::{Env, get, port};

/// Browsers send cookies that other software wrote, and some of those are not ASCII.
pub async fn non_ascii_cookie() -> anyhow::Result<()> {
    let mut env = Env::new("non-ascii-cookie").await?;
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] }),
    )
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let response = get("a.test", "/", "cookie: name=José\r\n").await?;
    anyhow::ensure!(
        response.starts_with("HTTP/1.1 200"),
        "a request with a non-ASCII cookie got `{}`",
        response.lines().next().unwrap_or("nothing")
    );
    let received = env.received.lock().await;
    anyhow::ensure!(
        String::from_utf8_lossy(&received).contains("name=José"),
        "the backend did not receive the cookie as it was sent"
    );
    Ok(())
}

/// `upstream_retries` covers a backend that could not be connected to.
pub async fn connect_retry() -> anyhow::Result<()> {
    let mut env = Env::new("connect-retry").await?;
    // Nothing listens on this port.
    let closed = Env::site_on("closed.test", &[], port(18));
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[]), closed] }),
    )
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    get("closed.test", "/", "").await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let log = ::std::fs::read_to_string(env.dir.join("ksbh.log"))?;
    anyhow::ensure!(
        log.contains("tries: 2"),
        "a refused connection was not tried a second time"
    );
    Ok(())
}

/// A download that is running when KSBH is told to stop finishes within the grace period.
pub async fn download_at_shutdown() -> anyhow::Result<()> {
    const LENGTH: usize = 32 * 1024 * 1024;
    let mut env = Env::new("download-at-shutdown").await?;
    env.grace_seconds = 20;
    ::std::fs::create_dir(env.dir.join("static/files.test"))?;
    ::std::fs::write(
        env.dir.join("static/files.test/large.bin"),
        vec![7u8; LENGTH],
    )?;
    env.start(&json!({ "certificates": [], "modules": [], "ingresses": [
        Env::site("a.test", &[]),
        { "name": "files", "host": "files.test", "paths": [
            { "path": "/", "type": "prefix", "target": { "static": {} } }] },
    ]}))
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
    stream
        .write_all(b"GET /large.bin HTTP/1.1\r\nhost: files.test\r\nconnection: close\r\n\r\n")
        .await?;
    let mut chunk = vec![0u8; 64 * 1024];
    let mut received = stream.read(&mut chunk).await?;
    let pid = env
        .pid()
        .ok_or_else(|| anyhow::anyhow!("ksbh is not running"))?;
    ::std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    while let Ok(Ok(read @ 1..)) =
        tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await
    {
        received += read;
    }
    anyhow::ensure!(
        received > LENGTH,
        "the client got {received} of {LENGTH} bytes"
    );
    Ok(())
}

/// Partial content, event streams and gRPC are passed on as the backend sent them.
pub async fn compression_left_alone() -> anyhow::Result<()> {
    let mut env = Env::new("compression-left-alone").await?;
    env.vars
        .push(("KSBH__PROXY__COMPRESSION", "on".to_string()));
    let listener = TcpListener::bind(("127.0.0.1", port(17))).await?;
    let backend = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                let Ok(read @ 1..) = stream.read(&mut buffer).await else {
                    return;
                };
                let request = String::from_utf8_lossy(buffer.get(..read).unwrap_or_default());
                let body = "data: compressible compressible compressible\n\n";
                let (head, holds) = if request.starts_with("GET /events") {
                    ("200 OK\r\ncontent-type: text/event-stream", true)
                } else if request.starts_with("GET /grpc") {
                    ("200 OK\r\ncontent-type: application/grpc", false)
                } else {
                    (
                        "206 Partial Content\r\ncontent-type: text/plain\r\ncontent-range: bytes 0-45/900",
                        false,
                    )
                };
                let framing = if holds {
                    "transfer-encoding: chunked".to_string()
                } else {
                    format!("content-length: {}", body.len())
                };
                let payload = if holds {
                    format!("{:x}\r\n{body}\r\n", body.len())
                } else {
                    body.to_string()
                };
                let response =
                    format!("HTTP/1.1 {head}\r\n{framing}\r\nconnection: close\r\n\r\n{payload}");
                if stream.write_all(response.as_bytes()).await.is_ok() && holds {
                    tokio::time::sleep(Duration::from_secs(8)).await;
                }
            });
        }
    });
    ::std::fs::create_dir(env.dir.join("static/files.test"))?;
    ::std::fs::write(
        env.dir.join("static/files.test/page.html"),
        "text ".repeat(20_000),
    )?;
    env.start(&json!({ "certificates": [], "modules": [], "ingresses": [
        Env::site_on("a.test", &[], port(17)),
        { "name": "files", "host": "files.test", "paths": [
            { "path": "/", "type": "prefix", "target": { "static": {} } }] },
    ]}))
    .await?;

    let mut failures = Vec::new();
    env.expect(10, "files.test", "/page.html", "text text")
        .await?;
    let range = get(
        "files.test",
        "/page.html",
        "accept-encoding: gzip\r\nrange: bytes=0-99\r\n",
    )
    .await?;
    if range.to_ascii_lowercase().contains("content-encoding") || !range.contains("text text") {
        failures.push(format!(
            "a range of a static file: `{}`",
            range.lines().next().unwrap_or("nothing")
        ));
    }
    for path in ["/range", "/grpc", "/events"] {
        let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
        let request = format!(
            "GET {path} HTTP/1.1\r\nhost: a.test\r\naccept-encoding: gzip\r\nconnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await?;
        let mut response = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(Ok(read @ 1..)) =
            tokio::time::timeout(Duration::from_secs(3), stream.read(&mut chunk)).await
        {
            response.extend_from_slice(chunk.get(..read).unwrap_or_default());
        }
        let text = String::from_utf8_lossy(&response);
        if text.to_ascii_lowercase().contains("content-encoding")
            || !text.contains("data: compressible")
        {
            failures.push(format!(
                "{path}: `{}`",
                text.chars().take(200).collect::<String>()
            ));
        }
    }
    backend.abort();
    anyhow::ensure!(
        failures.is_empty(),
        "changed by compression:\n{}",
        failures.join("\n")
    );
    Ok(())
}

/// A module callback on a route that opted out of the HTTPS redirect is not redirected.
pub async fn callback_redirect_opt_out() -> anyhow::Result<()> {
    let mut env = Env::new("callback-redirect-opt-out").await?;
    env.vars
        .push(("KSBH__PROXY__HTTPS_REDIRECT", "on".to_string()));
    let mut site = Env::site("a.test", &[]);
    if let Some(site) = site.as_object_mut() {
        site.insert("excluded_modules".to_string(), json!(["https-redirect"]));
    }
    env.start(&json!({
        "certificates": [],
        "modules": [{ "name": "guard", "type": "misbehave", "weight": 0, "global": false,
            "capabilities": ["logging", "storage"], "config": { "mode": { "literal": "replace" } } }],
        "ingresses": [site],
    }))
    .await?;
    env.expect(60, "a.test", "/", "backend user=").await?;

    let response = get("a.test", "/_ksbh/modules/guard/callback", "").await?;
    anyhow::ensure!(
        response.starts_with("HTTP/1.1 200"),
        "the callback got `{}`",
        response.lines().next().unwrap_or("nothing")
    );
    Ok(())
}

/// A client that leaves before KSBH writes its own answer does not panic the proxy.
pub async fn gone_before_the_answer() -> anyhow::Result<()> {
    let mut env = Env::new("gone-before-the-answer").await?;
    env.vars
        .push(("KSBH__PROXY__COMPRESSION", "on".to_string()));
    ::std::fs::create_dir(env.dir.join("static/files.test"))?;
    ::std::fs::write(
        env.dir.join("static/files.test/page.html"),
        "text ".repeat(20_000),
    )?;
    env.start(&json!({ "certificates": [], "modules": [], "ingresses": [
        Env::site("a.test", &[]),
        { "name": "files", "host": "files.test", "paths": [
            { "path": "/", "type": "prefix", "target": { "static": {} } }] },
    ]}))
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    for _ in 0..300 {
        let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
        stream
            .write_all(
                b"GET /page.html HTTP/1.1\r\nhost: files.test\r\naccept-encoding: gzip\r\n\r\n",
            )
            .await?;
        #[expect(
            deprecated,
            reason = "a zero linger makes the close a reset, and it does not block"
        )]
        stream.set_linger(Some(Duration::ZERO))?;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let log = ::std::fs::read_to_string(env.dir.join("ksbh.log"))?;
    anyhow::ensure!(!log.contains("panicked"), "ksbh panicked, see its log");
    Ok(())
}

/// A backend that never answers is given up on after `upstream_read_timeout`.
pub async fn silent_backend() -> anyhow::Result<()> {
    let mut env = Env::new("silent-backend").await?;
    env.vars
        .push(("KSBH__PROXY__UPSTREAM_READ_TIMEOUT", "2s".to_string()));
    let listener = TcpListener::bind(("127.0.0.1", port(17))).await?;
    let backend = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });
    let silent = Env::site_on("silent.test", &[], port(17));
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[]), silent] }),
    )
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let response = get("silent.test", "/", "").await?;
    backend.abort();
    anyhow::ensure!(
        response.starts_with("HTTP/1.1 504"),
        "a backend that never answers gave `{}`",
        response.lines().next().unwrap_or("no response within 20 s")
    );
    Ok(())
}
