//! A module that hangs, eats memory or crashes must cost its own site a 5xx and nobody else
//! anything.

use ::std::time::Duration;

use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    task::JoinSet,
};

use super::env::{Env, get, port};

/// Each module gets its own copy of the request. A module without `request-body` must not see the
/// body an earlier one was given, a module that does not list a request part gets none of it, and
/// a module after a header change must see the change.
pub async fn chain() -> anyhow::Result<()> {
    let module = |name: &str| {
        json!({
            "name": name, "type": "misbehave", "weight": 0, "capabilities": ["logging", "storage"],
            "config": { "mode": { "literal": name } },
        })
    };
    let mut env = Env::new("module-chain").await?;
    env.start(&json!({
        "certificates": [],
        "modules": [{
            "name": "wants-body", "type": "misbehave-body", "weight": 0, "global": true,
            "capabilities": ["logging", "storage", "request-body"],
            "config": { "mode": { "literal": "wants-body" } },
        }, {
            "name": "blind", "type": "misbehave-body", "weight": 0, "global": true,
            "capabilities": ["logging", "storage", "request-body"],
            "config": { "mode": { "literal": "blind" } },
        }, module("sees-parts"), module("no-body"), module("tag"), module("tagged")],
        "ingresses": [Env::site("chain.test", &["sees-parts", "no-body", "tag", "tagged"])],
    }))
    .await?;

    let started = tokio::time::Instant::now();
    loop {
        let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
        stream
            .write_all(b"POST /?a=1 HTTP/1.1\r\nhost: chain.test\r\ncookie: a=b\r\ncontent-length: 6\r\nconnection: close\r\n\r\nsecret")
            .await?;
        let mut response = [0u8; 512];
        let read = tokio::time::timeout(Duration::from_secs(20), stream.read(&mut response))
            .await
            .unwrap_or(Ok(0))?;
        let response = String::from_utf8_lossy(response.get(..read).unwrap_or_default());
        if response.starts_with("HTTP/1.1 200") {
            break;
        }
        anyhow::ensure!(
            started.elapsed() < Duration::from_secs(60),
            "the chain answered `{}`, see ksbh.log for which module refused",
            response.lines().next().unwrap_or("nothing")
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    let received = env.received.lock().await;
    anyhow::ensure!(
        String::from_utf8_lossy(&received)
            .to_ascii_lowercase()
            .contains("x-tag: yes"),
        "the backend did not get the header a module set"
    );
    Ok(())
}

/// A module on `on-response` stamps the responses of the backend and the ones KSBH writes itself.
/// A module that does anything else to a response costs that request a 5xx.
pub async fn response_modules() -> anyhow::Result<()> {
    let module = |mode: &str| {
        json!({
            "name": "stamp", "type": "misbehave-response", "weight": 0, "global": true,
            "capabilities": ["logging", "storage"], "config": { "mode": { "literal": mode } },
        })
    };
    let mut env = Env::new("response-modules").await?;
    env.start(&json!({
        "certificates": [], "modules": [module("stamp")],
        "ingresses": [Env::site("up.test", &[])],
    }))
    .await?;
    env.expect(60, "up.test", "/", "backend user=").await?;
    let mut wrong = Vec::new();
    for (host, status) in [("up.test", "200"), ("nobody.test", "404")] {
        let response = get(host, "/", "").await?.to_ascii_lowercase();
        let mut lines = response.lines();
        if !lines.next().unwrap_or_default().contains(status) {
            wrong.push(format!("{host} did not answer {status}: `{response}`"));
        }
        for line in ["x-stamped: yes", &format!("x-seen-status: {status}")] {
            if !response.contains(line) {
                wrong.push(format!("{host} answered without `{line}`: `{response}`"));
            }
        }
    }
    anyhow::ensure!(wrong.is_empty(), "{}", wrong.join("\n          "));
    drop(env);

    // A forbidden header, and an answer a response cannot be replaced by.
    for mode in ["forbidden", "replace"] {
        let mut env = Env::new("response-modules-misuse").await?;
        env.start(&json!({
            "certificates": [], "modules": [module(mode)],
            "ingresses": [Env::site("up.test", &[])],
        }))
        .await?;
        env.expect(60, "up.test", "/", "HTTP/1.1 500")
            .await
            .map_err(|error| error.context(format!("on-response module in mode `{mode}`")))?;
    }
    Ok(())
}

pub async fn infinite_loop() -> anyhow::Result<()> {
    misbehaving("loop").await
}

pub async fn memory_hog() -> anyhow::Result<()> {
    misbehaving("hog").await
}

pub async fn panics() -> anyhow::Result<()> {
    misbehaving("panic").await
}

pub async fn clock_without_permission() -> anyhow::Result<()> {
    misbehaving("clock").await
}

async fn misbehaving(mode: &str) -> anyhow::Result<()> {
    let mut env = Env::new(&format!("module-{mode}")).await?;
    env.start(&json!({
        "certificates": [],
        "modules": [{
            "name": "bad", "type": "misbehave", "weight": 0, "capabilities": ["logging", "storage"],
            "config": { "mode": { "literal": mode } },
        }, {
            "name": "fine", "type": "misbehave", "weight": 0, "capabilities": ["logging", "storage"],
        }],
        "ingresses": [Env::site("bad.test", &["bad"]), Env::site("fine.test", &["fine"])],
    }))
    .await?;
    env.expect(60, "fine.test", "/", "backend user=").await?;

    let mut victims = JoinSet::new();
    for _ in 0..64 {
        victims.spawn(get("bad.test", "/", ""));
    }
    tokio::time::sleep(Duration::from_millis(500)).await;

    // While those are running, a healthy site with a module has to keep answering.
    let mut slowest = Duration::ZERO;
    for _ in 0..10 {
        let started = tokio::time::Instant::now();
        let answer = tokio::time::timeout(Duration::from_secs(30), get("fine.test", "/", "")).await;
        slowest = slowest.max(started.elapsed());
        let answer = answer
            .map_err(|_elapsed| anyhow::anyhow!("another site stopped answering for over 30s"))??;
        anyhow::ensure!(
            answer.contains("backend user="),
            "another site answered `{}`",
            answer.lines().next().unwrap_or("nothing")
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    victims.abort_all();
    while victims.join_next().await.is_some() {}
    anyhow::ensure!(
        slowest < Duration::from_secs(3),
        "64 requests to the misbehaving module made another site take {slowest:.1?} to answer"
    );

    // Its own site fails closed.
    env.expect(30, "bad.test", "/", "HTTP/1.1 500").await?;

    if mode == "hog" {
        let pid = env.pid().unwrap_or_default();
        let status = ::std::fs::read_to_string(format!("/proc/{pid}/status"))?;
        // The peak since the start. 64 calls at once, each stopped at 16 MiB, stay far below this.
        let peak = status
            .lines()
            .find_map(|line| line.strip_prefix("VmHWM:"))
            .and_then(|value| value.split_whitespace().next()?.parse::<u64>().ok())
            .map(|kib| kib / 1024)
            .ok_or_else(|| anyhow::anyhow!("no memory figure for ksbh"))?;
        anyhow::ensure!(peak < 2048, "memory reached {peak} MiB");
    }
    Ok(())
}
