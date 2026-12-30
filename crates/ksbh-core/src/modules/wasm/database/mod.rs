//! The database of a module with the `database` capability: a Postgres schema and login role of
//! its own, named after the module.
//!
//! A module only sends statements. KSBH runs each one on a connection logged in as the module's
//! role, so Postgres keeps the module inside its schema, in a transaction of its own under a
//! deadline. The connection is wiped before the next call uses it.

mod cache;
mod provision;
mod values;

use ::std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tokio::sync::Semaphore;
use tokio_postgres::{Client, error::SqlState};

use ksbh_modules_runtime::ksbh::module::types::DbValue;

use crate::{
    configuration::ModuleDatabaseConfig,
    storage::{Storage, StorageError},
};

pub(super) use values::convert;

use cache::QueryCache;

#[cfg(test)]
mod sandbox_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DatabaseError {
    #[error("the statement was not accepted: {0}")]
    InvalidStatement(String),
    #[error("the statement does something modules may not")]
    Denied,
    #[error("the answer is larger than a module may read")]
    TooLarge,
    #[error("the statement ran too long")]
    Timeout,
    #[error("the database has no room left")]
    Full,
    #[error("a constraint of the table was violated")]
    Constraint,
    #[error("the database could not be used")]
    HostFailure,
}

/// A connection waiting for its module's next call.
struct Idle {
    role: String,
    client: Client,
    used: Instant,
}

pub struct DatabaseStore {
    storage: Storage,
    config: ModuleDatabaseConfig,
    /// The role and password of each module that was set up since KSBH started.
    roles: Mutex<HashMap<String, (String, String)>>,
    idle: Mutex<Vec<Idle>>,
    cache: QueryCache,
    /// One per connection in use.
    permits: Arc<Semaphore>,
}

impl DatabaseStore {
    pub fn new(storage: Storage, config: ModuleDatabaseConfig) -> Self {
        Self {
            permits: Arc::new(Semaphore::new(config.max_connections.get())),
            storage,
            config,
            roles: Mutex::new(HashMap::new()),
            idle: Mutex::new(Vec::new()),
            cache: QueryCache::default(),
        }
    }

    /// Rows of a statement that changes nothing: it runs in a read-only transaction.
    pub async fn query(
        &self,
        module: &str,
        sql: String,
        params: Vec<DbValue>,
    ) -> Result<Vec<Vec<DbValue>>, DatabaseError> {
        self.run(module, async |client, role| {
            self.begin(client, role, "BEGIN READ ONLY").await?;
            values::rows(client, &sql, params, &self.config).await
        })
        .await
    }

    /// Like `query`, but an answer is reused for up to `max_age`, by every call of the module. A
    /// change the module makes through `execute` drops its answers on this instance at once.
    pub async fn query_cached(
        &self,
        module: &str,
        sql: String,
        params: Vec<DbValue>,
        max_age: Duration,
    ) -> Result<Vec<Vec<DbValue>>, DatabaseError> {
        if let Some(rows) = self.cache.get(module, &sql, &params) {
            return Ok(rows);
        }
        let rows = self.query(module, sql.clone(), params.clone()).await?;
        self.cache.put(module, &sql, &params, rows.clone(), max_age);
        Ok(rows)
    }

    /// Runs a statement that may change the database and returns how many rows it changed.
    pub async fn execute(
        &self,
        module: &str,
        sql: String,
        params: Vec<DbValue>,
    ) -> Result<u64, DatabaseError> {
        let result = self
            .run(module, async |client, role| {
                self.begin(client, role, "BEGIN").await?;
                let statement = client.prepare(&sql).await.map_err(convert)?;
                if !statement.columns().is_empty() {
                    return Err(DatabaseError::InvalidStatement(
                        "a statement that returns rows belongs in `query`".into(),
                    ));
                }
                let before = size(client, role).await?;
                let changed = client
                    .execute_raw(&statement, values::params(params))
                    .await
                    .map_err(convert)?;
                let after = size(client, role).await?;
                // Only growth is refused, so a full schema can still be emptied.
                if after > before && after > self.config.max_bytes.get() as u64 {
                    return Err(DatabaseError::Full);
                }
                client.batch_execute("COMMIT").await.map_err(convert)?;
                Ok(changed)
            })
            .await;
        self.cache.forget(module);
        result
    }

    /// Closes what nobody used for `idle`. Called about once a second.
    pub fn expire(&self) {
        self.cache.expire();
        if let Ok(mut idle) = self.idle.lock() {
            let limit = self.config.idle;
            idle.retain(|connection| connection.used.elapsed() < limit);
        }
    }

    /// Opens a transaction with the limits every statement runs under. They are set each time,
    /// so nothing a module changed about its role or session lasts.
    async fn begin(&self, client: &Client, role: &str, begin: &str) -> Result<(), DatabaseError> {
        let timeout = self.config.timeout.as_millis();
        client
            .batch_execute(&format!(
                "{begin}; SET LOCAL statement_timeout = {timeout}; \
                 SET LOCAL lock_timeout = {timeout}; SET LOCAL search_path = \"{role}\"; \
                 SET LOCAL client_min_messages = error"
            ))
            .await
            .map_err(convert)
    }

    /// Runs `work` on a connection of the module's own, then wipes it.
    async fn run<T>(
        &self,
        module: &str,
        work: impl AsyncFnOnce(&Client, &str) -> Result<T, DatabaseError>,
    ) -> Result<T, DatabaseError> {
        let _permit = tokio::time::timeout(self.config.timeout, self.permits.acquire())
            .await
            .map_err(|_elapsed| DatabaseError::Timeout)?
            .map_err(|_closed| DatabaseError::HostFailure)?;
        let (client, role) = self.client(module).await?;

        // The server stops a statement itself. A module can switch that off from inside a
        // statement, so KSBH keeps a clock of its own.
        let deadline = self
            .config
            .timeout
            .saturating_add(Duration::from_millis(500));
        let Ok(result) = tokio::time::timeout(deadline, work(&client, &role)).await else {
            self.storage.cancel(client.cancel_token()).await;
            return Err(DatabaseError::Timeout);
        };

        // Sent together, in this order. `DISCARD ALL` cannot run inside a transaction.
        let wiped = tokio::time::timeout(deadline, async {
            tokio::join!(
                client.batch_execute("ROLLBACK"),
                client.batch_execute("DISCARD ALL")
            )
        })
        .await;
        if matches!(wiped, Ok((Ok(()), Ok(()))))
            && let Ok(mut idle) = self.idle.lock()
        {
            idle.push(Idle {
                role,
                client,
                used: Instant::now(),
            });
        }
        result
    }

    /// An idle connection of the module, or a new one. The caller holds a permit.
    async fn client(&self, module: &str) -> Result<(Client, String), DatabaseError> {
        let known = self
            .roles
            .lock()
            .map_err(|_error| DatabaseError::HostFailure)?
            .get(module)
            .cloned();
        {
            let mut idle = self
                .idle
                .lock()
                .map_err(|_error| DatabaseError::HostFailure)?;
            idle.retain(|connection| !connection.client.is_closed());
            if let Some((role, _password)) = &known
                && let Some(index) = idle.iter().position(|connection| &connection.role == role)
            {
                return Ok((idle.swap_remove(index).client, role.clone()));
            }
            // A new connection is needed. Close the oldest idle ones until it fits the limit.
            let in_use = self.config.max_connections.get() - self.permits.available_permits();
            while !idle.is_empty() && idle.len() + in_use > self.config.max_connections.get() {
                idle.remove(0);
            }
        }
        if let Some((role, password)) = known
            && let Ok(client) = self.storage.connect_as(&role, &password).await
        {
            return Ok((client, role));
        }

        // Not set up yet, or the role changed since: a module can change its own password.
        let (role, password) = provision::role(&self.storage, module).await?;
        let client = self
            .storage
            .connect_as(&role, &password)
            .await
            .map_err(failed)?;
        self.roles
            .lock()
            .map_err(|_error| DatabaseError::HostFailure)?
            .insert(module.to_string(), (role.clone(), password));
        Ok((client, role))
    }
}

/// Bytes the tables and indexes of the schema take, counting what is not committed yet.
async fn size(client: &Client, schema: &str) -> Result<u64, DatabaseError> {
    let row = client
        .query_one(
            "SELECT coalesce(sum(pg_total_relation_size(oid)), 0)::bigint FROM pg_class \
             WHERE relnamespace = to_regnamespace($1)::oid AND relkind IN ('r', 'm', 'S')",
            &[&schema],
        )
        .await
        .map_err(convert)?;
    let bytes: i64 = row.try_get(0).map_err(convert)?;
    Ok(bytes.unsigned_abs())
}

/// A failure that is KSBH's or the server's, not the module's.
fn failed(error: StorageError) -> DatabaseError {
    tracing::warn!(%error, "module database failed");
    DatabaseError::HostFailure
}

/// What went wrong with a module's statement.
fn statement_error(code: &SqlState, message: &str) -> DatabaseError {
    if message.contains(values::TOO_LARGE) {
        return DatabaseError::TooLarge;
    }
    match code.code() {
        "42501" | "25006" => DatabaseError::Denied,
        "57014" | "55P03" => DatabaseError::Timeout,
        "53100" => DatabaseError::Full,
        class if class.starts_with("23") => DatabaseError::Constraint,
        class
            if ["0A", "22", "25", "26", "2D", "42"]
                .iter()
                .any(|c| class.starts_with(c)) =>
        {
            DatabaseError::InvalidStatement(message.to_string())
        }
        _ => {
            tracing::warn!(code = code.code(), message, "module database failed");
            DatabaseError::HostFailure
        }
    }
}
