use ::std::future::Future;

use deadpool_postgres::{Hook, HookError, Manager, ManagerConfig, Object, Pool, RecyclingMethod};
use postgres_openssl::MakeTlsConnector;
use tokio::time::Duration;
use tokio_postgres::{Row, types::ToSql};

pub mod map;
pub mod module_key;

pub use map::{StorageMap, StorageMapError};
pub use module_key::StorageKey;

#[cfg(test)]
mod concurrency_tests;
#[cfg(test)]
mod hot_cache_tests;
#[cfg(test)]
mod postgres_failure_tests;
#[cfg(test)]
mod postgres_replica_tests;
#[cfg(test)]
mod postgres_tests;
#[cfg(test)]
pub(crate) mod test_support;
pub const CONNECTION_RETRIES: u8 = 5;
/// Run on every new connection, so a server that lost its data gets the table again. The lock
/// keeps instances starting together from racing to create it.
const SCHEMA: &str = "BEGIN;
    SET LOCAL client_min_messages = warning;
    SELECT pg_advisory_xact_lock(hashtext('ksbh_storage'));
    CREATE TABLE IF NOT EXISTS ksbh_storage (
        key bytea PRIMARY KEY, value bytea NOT NULL, expires_at timestamptz NOT NULL);
    CREATE INDEX IF NOT EXISTS ksbh_storage_expires_at ON ksbh_storage (expires_at);
    COMMIT;";
/// The value and the milliseconds it has left. Expiry is judged by the database's clock.
const READ: &str = "SELECT value, (extract(epoch FROM expires_at - now()) * 1000)::bigint \
    FROM ksbh_storage WHERE key = $1 AND expires_at > now()";
/// `$3` is the lifetime in milliseconds.
const WRITE: &str = "INSERT INTO ksbh_storage (key, value, expires_at) \
    VALUES ($1, $2, now() + $3::bigint * interval '1 millisecond') \
    ON CONFLICT (key) DO UPDATE SET value = excluded.value, expires_at = excluded.expires_at";
const REMOVE: &str = "DELETE FROM ksbh_storage WHERE key = $1";
/// Removes the row and returns it, so only one caller ever gets a value.
const TAKE: &str = "DELETE FROM ksbh_storage WHERE key = $1 RETURNING value, expires_at > now()";
const REMOVE_EXPIRED: &str = "DELETE FROM ksbh_storage WHERE expires_at <= now()";

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("postgres error {0}")]
    Postgres(#[from] tokio_postgres::Error),
    #[error("postgres connection error {0}")]
    Pool(#[from] deadpool_postgres::PoolError),
    #[error("postgres did not answer in time")]
    Timeout,
    #[error("cannot set up postgres: {0}")]
    Setup(String),
    #[error("no postgres connection in memory mode")]
    MemoryMode,
}

#[derive(Clone)]
pub struct Storage {
    pool: Option<Pool>,
    /// What it takes to open a connection as somebody else, for module databases.
    server: Option<(tokio_postgres::Config, MakeTlsConnector)>,
    command_timeout: Duration,
}

impl Storage {
    pub async fn new(
        postgres_url: Option<&str>,
        command_timeout: Duration,
        max_connections: usize,
    ) -> Result<Self, StorageError> {
        let Some(postgres_url) = postgres_url else {
            tracing::info!("storage mode: memory only (no postgres_url configured)");
            return Ok(Self {
                pool: None,
                server: None,
                command_timeout,
            });
        };

        let mut config: tokio_postgres::Config = postgres_url.parse()?;
        // Gives up on a connection whose peer stopped answering.
        config.tcp_user_timeout(command_timeout);
        // Log the hosts only: the URL may hold a password.
        let endpoint = format!("{:?}", config.get_hosts());
        let tls = openssl::ssl::SslConnector::builder(openssl::ssl::SslMethod::tls())
            .map_err(|error| StorageError::Setup(error.to_string()))?;
        let tls = MakeTlsConnector::new(tls.build());
        let server = Some((config.clone(), tls.clone()));
        let manager = Manager::from_config(
            config,
            tls,
            ManagerConfig {
                recycling_method: RecyclingMethod::Fast,
            },
        );
        let storage = Self {
            pool: Some(
                Pool::builder(manager)
                    .max_size(max_connections)
                    .post_create(Hook::async_fn(|client, _metrics| {
                        Box::pin(async move {
                            client
                                .batch_execute(SCHEMA)
                                .await
                                .map_err(HookError::Backend)
                        })
                    }))
                    .build()
                    .map_err(|error| StorageError::Setup(error.to_string()))?,
            ),
            server,
            command_timeout,
        };

        let mut attempt = 0;
        loop {
            attempt += 1;
            match storage.connection().await {
                Ok(_client) => {
                    tracing::info!(endpoint, "storage mode: postgres connected");
                    return Ok(storage);
                }
                Err(error) if attempt >= CONNECTION_RETRIES => return Err(error),
                Err(error) => {
                    tracing::error!(
                        endpoint,
                        attempt,
                        retries = CONNECTION_RETRIES,
                        %error,
                        "could not reach postgres, retrying in 5s"
                    );
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    }

    /// True when no Postgres is configured, so the hot map is the only copy.
    pub fn is_memory_only(&self) -> bool {
        self.pool.is_none()
    }

    /// Opens a connection of its own, logged in as `user`. It closes when the client is dropped.
    pub(crate) async fn connect_as(
        &self,
        user: &str,
        password: &str,
    ) -> Result<tokio_postgres::Client, StorageError> {
        let Some((config, tls)) = &self.server else {
            return Err(StorageError::MemoryMode);
        };
        let mut config = config.clone();
        config.user(user).password(password);
        let (client, connection) =
            tokio::time::timeout(self.command_timeout, config.connect(tls.clone()))
                .await
                .map_err(|_elapsed| StorageError::Timeout)??;
        tokio::spawn(async move {
            if let Err(error) = connection.await {
                tracing::debug!(%error, "module database connection ended");
            }
        });
        Ok(client)
    }

    /// Asks the server to stop whatever the connection behind `token` is running.
    pub(crate) async fn cancel(&self, token: tokio_postgres::CancelToken) {
        let Some((_config, tls)) = &self.server else {
            return;
        };
        match tokio::time::timeout(self.command_timeout, token.cancel_query(tls.clone())).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "could not cancel a module statement"),
            Err(_elapsed) => tracing::warn!("could not cancel a module statement in time"),
        }
    }

    pub(crate) async fn connection(&self) -> Result<Object, StorageError> {
        let Some(pool) = &self.pool else {
            return Err(StorageError::MemoryMode);
        };
        tokio::time::timeout(self.command_timeout, pool.get())
            .await
            .map_err(|_elapsed| StorageError::Timeout)?
            .map_err(Into::into)
    }

    /// Bounds one command. A timeout is returned as a failed command, so callers take their
    /// existing failure path.
    async fn bounded<T>(
        &self,
        command: impl Future<Output = Result<T, tokio_postgres::Error>>,
    ) -> Result<T, StorageError> {
        tokio::time::timeout(self.command_timeout, command)
            .await
            .map_err(|_elapsed| StorageError::Timeout)?
            .map_err(Into::into)
    }

    /// Runs one statement and returns how many rows it changed.
    pub(crate) async fn execute(
        &self,
        client: &Object,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, StorageError> {
        self.bounded(async {
            let statement = client.prepare_cached(sql).await?;
            client.execute(&statement, params).await
        })
        .await
    }

    /// Runs one statement that returns at most one row.
    pub(crate) async fn query_opt(
        &self,
        client: &Object,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Row>, StorageError> {
        self.bounded(async {
            let statement = client.prepare_cached(sql).await?;
            client.query_opt(&statement, params).await
        })
        .await
    }

    /// Asks Postgres for an answer. Returns `true` when it is not configured.
    pub async fn ping(&self) -> bool {
        if self.pool.is_none() {
            return true;
        }
        match self.connection().await {
            Ok(client) => self.query_opt(&client, "SELECT 1", &[]).await.is_ok(),
            Err(_error) => false,
        }
    }
}
