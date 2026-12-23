//! The `database` and `database-write` interfaces modules import.

use ksbh_modules_runtime::{
    ksbh::module::{
        database as wit_database, database_write as wit_database_write,
        types::{DatabaseError as WitDatabaseError, DbValue},
    },
    prelude::Capability,
};

use crate::modules::wasm::database::DatabaseError;

use super::ModuleStoreState;

impl From<DatabaseError> for WitDatabaseError {
    fn from(error: DatabaseError) -> Self {
        match error {
            DatabaseError::InvalidStatement(message) => Self::InvalidStatement(message),
            DatabaseError::Denied => Self::Denied,
            DatabaseError::TooLarge => Self::TooLarge,
            DatabaseError::Timeout => Self::Timeout,
            DatabaseError::Full => Self::Full,
            DatabaseError::Constraint => Self::Constraint,
            DatabaseError::HostFailure => Self::HostFailure,
        }
    }
}

impl wit_database::Host for ModuleStoreState {
    async fn query(
        &mut self,
        sql: String,
        params: Vec<DbValue>,
    ) -> wasmtime::Result<Result<Vec<Vec<DbValue>>, WitDatabaseError>> {
        let module = self
            .require_call(&[Capability::Database])?
            .configured_module_name
            .clone();
        let rows = self.database.query(&module, sql, params).await;
        Ok(rows.map_err(Into::into))
    }
}

impl wit_database_write::Host for ModuleStoreState {
    async fn execute(
        &mut self,
        sql: String,
        params: Vec<DbValue>,
    ) -> wasmtime::Result<Result<u64, WitDatabaseError>> {
        let module = self
            .require_call(&[Capability::DatabaseWrite])?
            .configured_module_name
            .clone();
        let changed = self.database.execute(&module, sql, params).await;
        Ok(changed.map_err(Into::into))
    }
}
