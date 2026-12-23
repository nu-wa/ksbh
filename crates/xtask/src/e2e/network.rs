//! Reaching test containers from a CI job that runs in a container itself. Docker publishes ports
//! on its host, which is not the loopback address of such a job.

use testcontainers::{ContainerAsync, GenericImage};
use tokio::net::{TcpListener, TcpStream};

/// The id of the container this process runs in, `None` outside of one.
pub fn job_container() -> anyhow::Result<Option<String>> {
    if !::std::path::Path::new("/.dockerenv").exists() {
        return Ok(None);
    }
    let id = ::std::fs::read_to_string("/etc/hostname")?;
    Ok(Some(id.trim().to_string()))
}

/// The port of Docker's host to publish the fixed `port` on. CI jobs run at the same time on one
/// host, so each gets its own. The last digit stays, which keeps the ports of one job apart.
pub fn published(port: u16) -> anyhow::Result<u16> {
    let Some(id) = job_container()? else {
        return Ok(port);
    };
    let digits: String = id.chars().take(4).collect();
    Ok(port + u16::from_str_radix(&digits, 16)? % 1000 * 10)
}

/// Makes `127.0.0.1:{port}` lead to the port that `container` publishes as `published`, for as long
/// as the runtime lives. Outside of a container the two are the same and nothing is needed.
pub async fn on_loopback(
    container: &ContainerAsync<GenericImage>,
    port: u16,
    published: u16,
) -> anyhow::Result<()> {
    if job_container()?.is_none() {
        return Ok(());
    }
    let host = container.get_host().await?.to_string();
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let host = host.clone();
            tokio::spawn(async move {
                // When the container is down, the client sees its connection close.
                if let Ok(mut server) = TcpStream::connect((host, published)).await {
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "either side may hang up at any time"
                    )]
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                }
            });
        }
    });
    Ok(())
}
