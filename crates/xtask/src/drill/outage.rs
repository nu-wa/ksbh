//! What happens to everyone else when one thing goes wrong.

use ::std::time::Duration;

use serde_json::json;
use xshell::{Shell, cmd};

use super::env::Env;
use crate::REPO_ROOT;

pub async fn backend_down() -> anyhow::Result<()> {
    let mut env = Env::new("backend-down").await?;
    let mut dead = Env::site("dead.test", &[]);
    if let Some(port) = dead.pointer_mut("/paths/0/target/service/port") {
        *port = json!(super::env::port(19));
    }
    env.start(&json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[]), dead] }))
        .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;
    // Enough failures for the backend to be marked down, which it has to come back from.
    for _ in 0..6 {
        env.expect(5, "dead.test", "/", "HTTP/1.1 50").await?;
    }
    env.expect(3, "a.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("a dead backend on one site affected another site"))?;

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", super::env::port(19))).await?;
    let revived = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                while let Ok(1..) = stream.read(&mut buffer).await {
                    let response = b"HTTP/1.1 200 OK\r\ncontent-length: 7\r\n\r\nrevived";
                    if stream.write_all(response).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    let result = env.expect(30, "dead.test", "/", "revived").await;
    revived.abort();
    result.map_err(|error| error.context("the backend came back and ksbh did not start using it"))
}

pub async fn slow_backend() -> anyhow::Result<()> {
    let mut env = Env::new("slow-backend").await?;
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] }),
    )
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let mut waiting = tokio::task::JoinSet::new();
    for _ in 0..500 {
        waiting.spawn(async {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut stream =
                tokio::net::TcpStream::connect(("127.0.0.1", super::env::port(10))).await?;
            stream
                .write_all(b"GET /slow HTTP/1.1\r\nhost: a.test\r\nconnection: close\r\n\r\n")
                .await?;
            let mut byte = [0u8; 1];
            stream.read(&mut byte).await
        });
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    env.expect(2, "a.test", "/", "backend user=")
        .await
        .map_err(|error| {
            error.context("500 requests waiting on a slow page stopped fast pages from answering")
        })
}

pub async fn restart_during_requests() -> anyhow::Result<()> {
    let mut env = Env::new("restart-during-requests").await?;
    // Stop the way Kubernetes and systemd do: SIGTERM, with a grace period configured.
    env.grace_seconds = 15;
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] }),
    )
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let request = tokio::spawn(async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream =
            tokio::net::TcpStream::connect(("127.0.0.1", super::env::port(10))).await?;
        stream
            .write_all(b"GET /slow HTTP/1.1\r\nhost: a.test\r\nconnection: close\r\n\r\n")
            .await?;
        let mut response = vec![0u8; 512];
        let read =
            tokio::time::timeout(Duration::from_secs(20), stream.read(&mut response)).await??;
        response.truncate(read);
        anyhow::Ok(String::from_utf8_lossy(&response).into_owned())
    });
    tokio::time::sleep(Duration::from_secs(2)).await;
    let Some(pid) = env.pid() else {
        anyhow::bail!("setup: ksbh is not running");
    };
    let pid = pid.to_string();
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    cmd!(shell, "kill -TERM {pid}").run()?;

    let response = request.await??;
    anyhow::ensure!(
        response.starts_with("HTTP/1.1 200"),
        "a request that was in flight during SIGTERM got `{}` and not its response",
        response.lines().next().unwrap_or("a closed connection")
    );
    for _ in 0..300 {
        if env.exited()? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    anyhow::bail!("ksbh was still running 30s after SIGTERM")
}

pub async fn backend_drops_packets() -> anyhow::Result<()> {
    let mut env = Env::new("backend-drops-packets").await?;

    // A listener that never accepts, with its queue already full: Linux then drops new SYNs, which
    // is what a dead machine or a firewall looks like from here.
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.bind(format!("127.0.0.1:{}", super::env::port(18)).parse()?)?;
    let _listener = socket.listen(0)?;
    let mut queued = Vec::new();
    while let Ok(Ok(stream)) = tokio::time::timeout(
        Duration::from_millis(500),
        tokio::net::TcpStream::connect(("127.0.0.1", super::env::port(18))),
    )
    .await
    {
        queued.push(stream);
        anyhow::ensure!(queued.len() < 16, "setup: the listen queue never filled up");
    }

    let mut dead = Env::site("dead.test", &[]);
    if let Some(port) = dead.pointer_mut("/paths/0/target/service/port") {
        *port = json!(super::env::port(18));
    }
    env.start(&json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[]), dead] }))
        .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let started = tokio::time::Instant::now();
    let answer = tokio::time::timeout(Duration::from_secs(20), async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream =
            tokio::net::TcpStream::connect(("127.0.0.1", super::env::port(10))).await?;
        stream
            .write_all(b"GET / HTTP/1.1\r\nhost: dead.test\r\nconnection: close\r\n\r\n")
            .await?;
        let mut head = [0u8; 12];
        stream.read_exact(&mut head).await?;
        anyhow::Ok(String::from_utf8_lossy(&head).into_owned())
    })
    .await;
    let Ok(answer) = answer else {
        anyhow::bail!("the backend drops packets, and after 20s ksbh still had not answered");
    };
    let answer = answer?;
    anyhow::ensure!(
        answer.starts_with("HTTP/1.1 50"),
        "expected a 50x after {:?}, got `{answer}`",
        started.elapsed()
    );
    env.expect(3, "a.test", "/", "backend user=").await
}
