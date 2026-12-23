//! Helpers for the storage tests. The Postgres tests start a real Postgres with testcontainers, so Docker
//! must be running.

use ::std::{error::Error, process::Command, sync::Arc};

use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::time::Duration;
use tokio_postgres::{Client, NoTls};

use super::{Storage, StorageKey, StorageMap, map::EncodeKey};

pub type TestResult = Result<(), Box<dyn Error>>;

pub const LOGICAL_TTL: Duration = Duration::from_secs(60);
pub const HOT_TTL: Duration = Duration::from_millis(100);
/// Longer than `HOT_TTL`, so every hot entry has gone cold before the expiry pass runs.
pub const SETTLE: Duration = Duration::from_millis(200);

const POSTGRES_PORT: u16 = 5432;

/// A Postgres container. Dropping it stops the container.
pub struct PostgresServer {
    container: ContainerAsync<GenericImage>,
    pub url: String,
}

impl PostgresServer {
    pub async fn start() -> Result<Self, Box<dyn Error>> {
        let container = GenericImage::new("postgres", "17-alpine")
            .with_exposed_port(POSTGRES_PORT.tcp())
            // The server the image uses to set itself up logs to stdout, the real one to stderr.
            .with_wait_for(WaitFor::message_on_stderr("ready to accept connections"))
            .with_env_var("POSTGRES_PASSWORD", "test")
            .start()
            .await?;
        let port = container.get_host_port_ipv4(POSTGRES_PORT.tcp()).await?;
        // In CI the tests run in a container, and Docker's host is not `localhost`. The port is
        // only published on IPv4 under this number, and `localhost` may be tried as IPv6.
        let host = container.get_host().await?.to_string();
        let host = host.replace("localhost", "127.0.0.1");
        Ok(Self {
            container,
            url: format!("postgres://postgres:test@{host}:{port}/postgres"),
        })
    }

    /// Freezes the server without closing connections, so every command times out until `resume`.
    pub fn pause(&self) -> Result<(), Box<dyn Error>> {
        docker("pause", self.container.id())
    }

    pub fn resume(&self) -> Result<(), Box<dyn Error>> {
        docker("unpause", self.container.id())
    }
}

fn docker(action: &str, id: &str) -> Result<(), Box<dyn Error>> {
    let status = Command::new("docker").arg(action).arg(id).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("docker {action} failed for {id}").into())
    }
}

pub async fn map_with(
    url: &str,
    hot_ttl: Duration,
    max_ttl: Duration,
    command_timeout: Duration,
) -> Result<StorageMap<StorageKey, Vec<u8>>, Box<dyn Error>> {
    let storage = Storage::new(Some(url), command_timeout, 16).await?;
    Ok(StorageMap::new(
        hot_ttl,
        LOGICAL_TTL,
        max_ttl,
        100_000,
        usize::MAX,
        storage,
        Duration::from_secs(2),
    ))
}

pub async fn map_on(
    url: &str,
    hot_ttl: Duration,
) -> Result<StorageMap<StorageKey, Vec<u8>>, Box<dyn Error>> {
    map_with(url, hot_ttl, LOGICAL_TTL, Duration::from_secs(5)).await
}

pub async fn raw_connection(url: &str) -> Result<Client, Box<dyn Error>> {
    let (client, connection) = tokio_postgres::connect(url, NoTls).await?;
    tokio::spawn(connection);
    Ok(client)
}

/// Remaining milliseconds of the key in Postgres: positive while live, -2 once gone or expired.
pub async fn stored_ttl(conn: &mut Client, key: &StorageKey) -> Result<i64, Box<dyn Error>> {
    let row = conn
        .query_opt(
            "SELECT (extract(epoch FROM expires_at - now()) * 1000)::bigint \
             FROM ksbh_storage WHERE key = $1 AND expires_at > now()",
            &[&key.encode()?],
        )
        .await?;
    match row {
        Some(row) => Ok(row.try_get(0)?),
        None => Ok(-2),
    }
}

/// Whether Postgres holds a row for the key, expired or not.
pub async fn stored(conn: &mut Client, key: &StorageKey) -> Result<bool, Box<dyn Error>> {
    let row = conn
        .query_opt(
            "SELECT 1 FROM ksbh_storage WHERE key = $1",
            &[&key.encode()?],
        )
        .await?;
    Ok(row.is_some())
}

pub fn key(id: u8) -> StorageKey {
    counter_key([id; 32])
}

pub fn counter_key(identity: [u8; 32]) -> StorageKey {
    StorageKey::ModuleShared {
        module_name: "test".to_string(),
        key: format!("{identity:?}"),
    }
}

/// A counter kept with `StorageMap::update`, for tests of concurrent read-modify-write.
pub struct Counter(Arc<StorageMap<StorageKey, Vec<u8>>>);

impl Counter {
    pub fn new(map: Arc<StorageMap<StorageKey, Vec<u8>>>) -> Self {
        Self(map)
    }

    pub async fn observe(&self, identity: [u8; 32], delta: u64) {
        let change = |current: Option<&Vec<u8>>| {
            let bytes = current.and_then(|value| <[u8; 8]>::try_from(value.as_slice()).ok());
            let count = bytes.map_or(0, u64::from_le_bytes);
            Some(count.saturating_add(delta).to_le_bytes().to_vec())
        };
        // A failed update shows up as a wrong count in the calling test.
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a failed update shows up as a wrong count in the calling test"
        )]
        let _ = self.0.update(counter_key(identity), None, change).await;
    }

    pub async fn score(&self, identity: [u8; 32]) -> u64 {
        let value = self.0.get(&counter_key(identity)).await;
        let bytes = value.and_then(|value| <[u8; 8]>::try_from(value.as_slice()).ok());
        bytes.map_or(0, u64::from_le_bytes)
    }
}
