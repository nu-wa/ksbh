//! Connections that stay open: WebSockets, streamed responses and uploads that never finish.

use ::std::time::Duration;

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use super::env::{Env, port};

pub async fn websocket_across_reload() -> anyhow::Result<()> {
    let mut env = Env::new("websocket-across-reload").await?;
    let listener = TcpListener::bind(("127.0.0.1", port(17))).await?;
    let backend = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                let mut upgraded = false;
                while let Ok(read @ 1..) = stream.read(&mut buffer).await {
                    let reply = if upgraded {
                        buffer.get(..read).unwrap_or_default().to_vec()
                    } else {
                        upgraded = true;
                        b"HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: upgrade\r\n\r\n".to_vec()
                    };
                    if stream.write_all(&reply).await.is_err() {
                        break;
                    }
                }
            });
        }
    });

    let provider = |extra: &[Value]| {
        let mut ws = Env::site("ws.test", &["limit"]);
        if let Some(port) = ws.pointer_mut("/paths/0/target/service/port") {
            *port = json!(super::env::port(17));
        }
        let mut sites = vec![ws, Env::site("a.test", &[])];
        sites.extend_from_slice(extra);
        json!({ "certificates": [], "ingresses": sites, "modules": [{
            "name": "limit", "type": "rate-limit", "weight": 0, "capabilities": ["client", "logging"],
        }]})
    };
    env.start(&provider(&[])).await?;
    env.expect(30, "a.test", "/", "backend user=").await?;
    tokio::time::sleep(Duration::from_secs(3)).await;

    let mut socket = TcpStream::connect(("127.0.0.1", port(10))).await?;
    socket
        .write_all(b"GET / HTTP/1.1\r\nhost: ws.test\r\nupgrade: websocket\r\nconnection: upgrade\r\nsec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\nsec-websocket-version: 13\r\n\r\n")
        .await?;
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let byte = tokio::time::timeout(Duration::from_secs(5), socket.read_u8()).await??;
        head.push(byte);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    anyhow::ensure!(
        head.starts_with("HTTP/1.1 101"),
        "the upgrade through a module got `{}`",
        head.lines().next().unwrap_or_default()
    );

    for (message, when) in [(b"before", "before"), (b"after!", "after")] {
        if when == "after" {
            ::std::fs::write(
                env.dir.join("provider.yaml"),
                provider(&[Env::site("new.test", &[])]).to_string(),
            )?;
            env.expect(15, "new.test", "/", "backend user=").await?;
        }
        socket.write_all(message).await?;
        let mut echoed = [0u8; 6];
        tokio::time::timeout(Duration::from_secs(5), socket.read_exact(&mut echoed))
            .await
            .map_err(|_elapsed| anyhow::anyhow!("no echo {when} the reload"))?
            .map_err(|error| anyhow::anyhow!("the socket broke {when} the reload: {error}"))?;
        anyhow::ensure!(
            &echoed == message,
            "wrong bytes came back {when} the reload"
        );
    }
    backend.abort();
    Ok(())
}

pub async fn streaming_across_reload() -> anyhow::Result<()> {
    let mut env = Env::new("streaming-across-reload").await?;
    let listener = TcpListener::bind(("127.0.0.1", port(17))).await?;
    let backend = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                if !matches!(stream.read(&mut buffer).await, Ok(1..)) {
                    return;
                }
                let head = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
                if stream.write_all(head).await.is_err() {
                    return;
                }
                for _ in 0..30 {
                    if stream.write_all(b"6\r\nevent\n\r\n").await.is_err() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                if let Err(error) = stream.write_all(b"0\r\n\r\n").await {
                    eprintln!("streaming backend could not finish: {error}");
                }
            });
        }
    });

    let provider = |extra: &[Value]| {
        let mut feed = Env::site("feed.test", &[]);
        if let Some(port) = feed.pointer_mut("/paths/0/target/service/port") {
            *port = json!(super::env::port(17));
        }
        let mut sites = vec![feed, Env::site("a.test", &[])];
        sites.extend_from_slice(extra);
        json!({ "certificates": [], "modules": [], "ingresses": sites })
    };
    env.start(&provider(&[])).await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let mut client = TcpStream::connect(("127.0.0.1", port(10))).await?;
    client
        .write_all(b"GET / HTTP/1.1\r\nhost: feed.test\r\n\r\n")
        .await?;
    let started = tokio::time::Instant::now();
    let mut received = Vec::new();
    let mut first_event = None;
    let mut reloaded = false;
    let mut chunk = [0u8; 4096];
    while !received.ends_with(b"0\r\n\r\n") {
        let read = tokio::time::timeout(Duration::from_secs(10), client.read(&mut chunk))
            .await
            .map_err(|_elapsed| anyhow::anyhow!("the stream went silent for 10s"))??;
        anyhow::ensure!(
            read > 0,
            "the stream was cut after {:.1?}",
            started.elapsed()
        );
        received.extend_from_slice(chunk.get(..read).unwrap_or_default());
        if first_event.is_none() && String::from_utf8_lossy(&received).contains("event") {
            first_event = Some(started.elapsed());
        }
        if !reloaded && started.elapsed() > Duration::from_secs(4) {
            reloaded = true;
            ::std::fs::write(
                env.dir.join("provider.yaml"),
                provider(&[Env::site("new.test", &[])]).to_string(),
            )?;
        }
    }
    backend.abort();

    let events = String::from_utf8_lossy(&received)
        .matches("event\n")
        .count();
    anyhow::ensure!(
        events == 30,
        "the backend sent 30 events and {events} arrived"
    );
    anyhow::ensure!(
        first_event.is_some_and(|after| after < Duration::from_secs(3)),
        "the first event took {first_event:?} to arrive, so the response was buffered"
    );
    env.expect(3, "new.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("the reload during the stream was not applied"))
}

pub async fn stalled_uploads() -> anyhow::Result<()> {
    let mut env = Env::new("stalled-uploads").await?;
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] }),
    )
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let mut uploads = Vec::new();
    for _ in 0..500 {
        let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
        stream
            .write_all(b"POST / HTTP/1.1\r\nhost: a.test\r\ncontent-length: 100000\r\n\r\nstart")
            .await?;
        uploads.push(stream);
    }
    env.expect(3, "a.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("500 unfinished uploads stopped ksbh answering"))?;

    // They send nothing more. KSBH has to give up on them by itself.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(100);
    let mut open = 0;
    for mut stream in uploads {
        let closed = tokio::time::timeout_at(deadline, async {
            let mut buffer = [0u8; 4096];
            while let Ok(1..) = stream.read(&mut buffer).await {}
        })
        .await;
        open += usize::from(closed.is_err());
    }
    anyhow::ensure!(
        open == 0,
        "{open} of 500 uploads that sent 5 bytes and went silent were still open after 100s"
    );
    Ok(())
}
