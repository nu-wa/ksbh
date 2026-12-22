//! What a hostile client can do with nothing but a socket.

use ::std::time::Duration;

use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use super::env::{Env, get, port};

pub async fn smuggling() -> anyhow::Result<()> {
    let mut env = Env::new("request-smuggling").await?;
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] }),
    )
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let hidden = "GET /smuggled HTTP/1.1\r\nhost: a.test\r\n\r\n";
    let chunked = format!("0\r\n\r\n{hidden}");
    let length = chunked.len();
    let attempts = [
        (
            "Content-Length and Transfer-Encoding",
            format!("content-length: {length}\r\ntransfer-encoding: chunked\r\n\r\n{chunked}"),
        ),
        (
            "two Content-Lengths",
            format!(
                "content-length: 0\r\ncontent-length: {}\r\n\r\n{hidden}",
                hidden.len()
            ),
        ),
        (
            "Transfer-Encoding with a space before the colon",
            format!("content-length: {length}\r\ntransfer-encoding : chunked\r\n\r\n{chunked}"),
        ),
        (
            "Transfer-Encoding: xchunked",
            format!("content-length: {length}\r\ntransfer-encoding: xchunked\r\n\r\n{chunked}"),
        ),
        (
            "two Transfer-Encodings",
            format!("transfer-encoding: identity\r\ntransfer-encoding: chunked\r\n\r\n{chunked}"),
        ),
        (
            "bare LF line ending",
            format!("content-length: 0\nx: y\r\n\r\n{hidden}"),
        ),
    ];

    let mut problems = Vec::new();
    for (name, rest) in attempts {
        env.received.lock().await.clear();
        let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
        stream
            .write_all(format!("POST / HTTP/1.1\r\nhost: a.test\r\n{rest}").as_bytes())
            .await?;
        let mut response = Vec::new();
        let _timed_out =
            tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut response)).await;
        let received = String::from_utf8_lossy(&env.received.lock().await).into_owned();
        let response = String::from_utf8_lossy(&response);
        // A pipelined second request that KSBH parsed itself is fine: it went through routing and
        // shows up as a second response. One response and a hidden request at the backend is not.
        if received.contains("/smuggled") && response.matches("HTTP/1.1 ").count() < 2 {
            problems.push(format!(
                "{name}: a request hidden in the body reached the backend"
            ));
        }
        let lower = received.to_ascii_lowercase();
        if lower.contains("content-length:") && lower.contains("transfer-encoding:") {
            problems.push(format!(
                "{name}: forwarded with both Content-Length and Transfer-Encoding"
            ));
        }
    }
    anyhow::ensure!(problems.is_empty(), "{}", problems.join("\n          "));
    Ok(())
}

pub async fn spoofed_headers() -> anyhow::Result<()> {
    let mut env = Env::new("spoofed-headers").await?;
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] }),
    )
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let mut problems = Vec::new();
    // Values a backend would believe, none of them true of the request the drill sends.
    for (header, value) in [
        ("x-forwarded-for", "203.0.113.66"),
        ("x-forwarded-host", "admin.internal"),
        ("x-forwarded-proto", "https"),
        ("x-forwarded-port", "8443"),
        ("x-forwarded-prefix", "/admin"),
        ("x-forwarded-user", "administrator"),
        ("x-forwarded-server", "gateway.internal"),
        ("forwarded", "for=203.0.113.66;proto=https"),
        ("x-real-ip", "203.0.113.66"),
        ("x_forwarded_for", "203.0.113.66"),
        ("true-client-ip", "203.0.113.66"),
        ("cf-connecting-ip", "203.0.113.66"),
        ("x-original-url", "/admin"),
        ("x-rewrite-url", "/admin"),
    ] {
        env.received.lock().await.clear();
        get("a.test", "/", &format!("{header}: {value}\r\n")).await?;
        let received = String::from_utf8_lossy(&env.received.lock().await).into_owned();
        anyhow::ensure!(
            !received.is_empty(),
            "{header}: nothing reached the backend"
        );
        if received.contains(value) {
            problems.push(header);
        }
    }
    anyhow::ensure!(
        problems.is_empty(),
        "an untrusted client set these, and the backend received them as sent: {}",
        problems.join(", ")
    );
    Ok(())
}

pub async fn host_spellings() -> anyhow::Result<()> {
    let mut env = Env::new("host-spellings").await?;
    let mut catch_all = Env::site("catch-all", &[]);
    if let Some(ingress) = catch_all.as_object_mut() {
        ingress.remove("host");
    }
    env.start(&json!({ "certificates": [], "modules": [], "ingresses": [
        catch_all, Env::site("locked.test", &["module-that-refuses"]),
    ]}))
    .await?;
    env.expect(10, "other.test", "/", "backend user=").await?;

    let mut problems = Vec::new();
    for (path, host) in [
        ("/", "locked.test"),
        ("/", "LOCKED.test"),
        ("/", "locked.test."),
        ("/", "locked.test.."),
        ("/", "locked.test:9999"),
        ("/", "locked.test:"),
        ("/", "user@locked.test"),
        ("http://locked.test/", "other.test"),
        ("http://user@locked.test/", "other.test"),
        ("/", "other.test\r\nhost: locked.test"),
    ] {
        env.received.lock().await.clear();
        get(host, path, "").await?;
        let received = String::from_utf8_lossy(&env.received.lock().await).to_ascii_lowercase();
        let reached_as_locked = received
            .lines()
            .any(|line| line.starts_with("host:") && line.contains("locked.test"));
        if reached_as_locked {
            let seen = received
                .lines()
                .find(|line| line.starts_with("host:"))
                .unwrap_or_default();
            problems.push(format!(
                "target `{path}` host `{}` reached the backend with `{seen}`",
                host.escape_debug()
            ));
        }
    }
    anyhow::ensure!(problems.is_empty(), "{}", problems.join("\n          "));
    Ok(())
}

pub async fn huge_headers() -> anyhow::Result<()> {
    let mut env = Env::new("huge-headers").await?;
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] }),
    )
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    env.received.lock().await.clear();
    let huge = format!("x-huge: {}\r\n", "a".repeat(2 * 1024 * 1024));
    let _refused = get("a.test", "/", &huge).await;
    let forwarded = env.received.lock().await.len();
    anyhow::ensure!(
        forwarded < 1024 * 1024,
        "a 2 MiB header was forwarded to the backend"
    );

    // The limit on a request head is 64 KiB. A head just under it still works.
    let big = |size: usize| format!("x-big: {}\r\n", "a".repeat(size));
    let under = get("a.test", "/", &big(60 * 1024)).await?;
    anyhow::ensure!(
        under.starts_with("HTTP/1.1 200"),
        "a 60 KiB head got `{}`",
        under.lines().next().unwrap_or("nothing")
    );
    // The backend answers after its first read, so let the rest of that request arrive first.
    tokio::time::sleep(Duration::from_millis(500)).await;
    env.received.lock().await.clear();
    let over = get("a.test", "/", &big(66 * 1024))
        .await
        .unwrap_or_default();
    anyhow::ensure!(
        over.starts_with("HTTP/1.1 400") && env.received.lock().await.is_empty(),
        "a 66 KiB head got `{}` and {} bytes reached the backend",
        over.lines().next().unwrap_or("nothing"),
        env.received.lock().await.len()
    );
    env.expect(3, "a.test", "/", "backend user=").await
}

pub async fn slowloris() -> anyhow::Result<()> {
    let mut env = Env::new("slowloris").await?;
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] }),
    )
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let mut idle = Vec::new();
    for _ in 0..800 {
        let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
        stream
            .write_all(b"GET / HTTP/1.1\r\nhost: a.test\r\nx-slow: ")
            .await?;
        idle.push(stream);
    }
    env.expect(3, "a.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("800 half-sent requests stopped ksbh answering"))?;

    // A client that keeps a header unfinished should be cut off, even if it sends a byte now and then.
    let started = tokio::time::Instant::now();
    while started.elapsed() < Duration::from_secs(100) {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let mut open = Vec::new();
        for mut stream in idle {
            let mut byte = [0u8; 1];
            let closed = matches!(
                tokio::time::timeout(Duration::from_millis(1), stream.read(&mut byte)).await,
                Ok(Ok(_) | Err(_))
            );
            if !closed && stream.write_all(b"a").await.is_ok() {
                open.push(stream);
            }
        }
        idle = open;
        if idle.is_empty() {
            return Ok(());
        }
    }
    anyhow::bail!(
        "{} of 800 connections that never finished their headers were still open after 100s",
        idle.len()
    )
}
