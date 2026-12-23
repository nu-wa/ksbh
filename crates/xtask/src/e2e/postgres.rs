use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};

const IMAGE: &str = "postgres";
const TAG: &str = "17-alpine";
const PORT: u16 = 5432;

/// Starts a Postgres container and returns it with its host port. Dropping the container stops it.
pub async fn start() -> anyhow::Result<(ContainerAsync<GenericImage>, u16)> {
    let container = GenericImage::new(IMAGE, TAG)
        .with_exposed_port(PORT.tcp())
        // The server the image uses to set itself up logs to stdout, the real one to stderr.
        .with_wait_for(WaitFor::message_on_stderr("ready to accept connections"))
        .with_env_var("POSTGRES_PASSWORD", "e2e")
        .start()
        .await?;
    let host_port = container.get_host_port_ipv4(PORT.tcp()).await?;
    super::network::on_loopback(&container, host_port, host_port).await?;
    Ok((container, host_port))
}
