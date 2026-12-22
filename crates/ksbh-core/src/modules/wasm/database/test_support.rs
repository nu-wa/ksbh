//! A Postgres in Docker, with KSBH's account set up the way an operator would: able to create
//! roles and owning its database, but no superuser.

use ::std::time::Duration;

use tokio_postgres::Client;

use ksbh_modules_runtime::ksbh::module::types::DbValue;

use crate::{
    configuration::ModuleDatabaseConfig,
    storage::{
        Storage,
        test_support::{PostgresServer, TestResult, raw_connection},
    },
};

use super::DatabaseStore;

pub struct Fixture {
    _server: PostgresServer,
    url: String,
    /// A superuser connection to KSBH's database, to look at what happened.
    pub admin: Client,
}

impl Fixture {
    pub async fn start() -> Result<Self, Box<dyn ::std::error::Error>> {
        let server = PostgresServer::start().await?;
        let setup = raw_connection(&server.url).await?;
        setup
            .batch_execute("CREATE ROLE ksbh LOGIN PASSWORD 'k' CREATEROLE")
            .await?;
        setup
            .batch_execute("CREATE DATABASE ksbh OWNER ksbh")
            .await?;
        let superuser = format!("{}/ksbh", server.url.trim_end_matches("/postgres"));
        let url = superuser.replace("postgres:test@", "ksbh:k@");
        let admin = raw_connection(&superuser).await?;
        Ok(Self {
            _server: server,
            url,
            admin,
        })
    }

    /// A store as one KSBH instance has it.
    pub async fn store(
        &self,
        change: impl FnOnce(&mut ModuleDatabaseConfig),
    ) -> Result<DatabaseStore, Box<dyn ::std::error::Error>> {
        let mut config = ModuleDatabaseConfig {
            timeout: Duration::from_millis(500),
            ..ModuleDatabaseConfig::default()
        };
        change(&mut config);
        let storage = Storage::new(Some(&self.url), Duration::from_secs(5), 4).await?;
        Ok(DatabaseStore::new(storage, config))
    }

    pub async fn count(&self, sql: &str) -> Result<i64, Box<dyn ::std::error::Error>> {
        Ok(self.admin.query_one(sql, &[]).await?.try_get(0)?)
    }
}

pub fn text(value: &str) -> DbValue {
    DbValue::Text(value.to_string())
}

/// Runs statements that must all succeed.
pub async fn run(store: &DatabaseStore, module: &str, statements: &[&str]) -> TestResult {
    for sql in statements {
        store.execute(module, (*sql).to_string(), vec![]).await?;
    }
    Ok(())
}
