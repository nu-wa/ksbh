use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// Binds a loopback listener on a free port and serves keep-alive connections until the returned
/// task is aborted. Every request gets a small 200, except `/status/404` and `/status/500`.
pub async fn spawn() -> anyhow::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut chunk = [0u8; 4096];
                let mut pending: Vec<u8> = Vec::new();
                loop {
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => {
                            pending.extend_from_slice(chunk.get(..read).unwrap_or_default())
                        }
                    }
                    while let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(pending.get(..end).unwrap_or_default());
                        let body = head
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        if pending.len() < end + 4 + body {
                            break;
                        }
                        let reply: &[u8] = if head.starts_with("GET /status/404 ") {
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nnot found"
                        } else if head.starts_with("GET /status/500 ") {
                            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 5\r\n\r\nerror"
                        } else {
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"
                        };
                        pending.drain(..end + 4 + body);
                        if stream.write_all(reply).await.is_err() {
                            return;
                        }
                    }
                }
            });
        }
    });
    Ok((port, task))
}
