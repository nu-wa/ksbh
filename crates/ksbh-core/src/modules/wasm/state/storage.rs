//! The `storage` interface modules import.

use ksbh_modules_runtime::{ksbh::module::storage as wit_storage, prelude::Capability};

use crate::storage::StorageMapError;

use super::ModuleStoreState;

impl wit_storage::Host for ModuleStoreState {
    async fn session_get(
        &mut self,
        key: String,
    ) -> wasmtime::Result<Result<Option<Vec<u8>>, wit_storage::StorageError>> {
        if let Err(e) = self.validate_storage_key(&key) {
            return Ok(Err(e));
        }

        if !self
            .require_call(&[Capability::Storage])?
            .session
            .may_be_stored
        {
            return Ok(Ok(None));
        }

        let key = self.module_session_key(key)?;

        Ok(Ok(self.storage.get(&key).await))
    }

    async fn session_set(
        &mut self,
        key: String,
        value: Vec<u8>,
        ttl_milliseconds: Option<u64>,
    ) -> wasmtime::Result<Result<(), wit_storage::StorageError>> {
        if let Err(e) = self.validate_storage_key(&key) {
            return Ok(Err(e));
        }

        if let Err(e) = self.validate_storage_value(&value) {
            return Ok(Err(e));
        }

        let ttl = match Self::storage_ttl(ttl_milliseconds) {
            Ok(ttl) => ttl,
            Err(error) => return Ok(Err(error)),
        };

        let key = self.module_session_key(key)?;
        if let Some(call) = self.call.as_mut() {
            call.session.may_be_stored = true;
        }

        match self.storage.set(key, value, ttl).await {
            Ok(_) => Ok(Ok(())),
            Err(StorageMapError::InvalidTTL) => Ok(Err(wit_storage::StorageError::InvalidTtl)),
            Err(error) => {
                tracing::error!(?error, "module session storage set failed");
                Ok(Err(wit_storage::StorageError::HostFailure))
            }
        }
    }

    async fn session_delete(
        &mut self,
        key: String,
    ) -> wasmtime::Result<Result<(), wit_storage::StorageError>> {
        if let Err(e) = self.validate_storage_key(&key) {
            return Ok(Err(e));
        }

        if !self
            .require_call(&[Capability::Storage])?
            .session
            .may_be_stored
        {
            return Ok(Ok(()));
        }

        let key = self.module_session_key(key)?;

        self.storage.delete(&key).await;

        Ok(Ok(()))
    }

    async fn session_renew(&mut self) -> wasmtime::Result<Result<(), wit_storage::StorageError>> {
        self.require_call(&[Capability::Storage])?;

        if let Some(call) = self.call.as_mut() {
            call.session = super::ModuleSession {
                id: uuid::Uuid::new_v4(),
                may_be_stored: false,
            };
        }

        Ok(Ok(()))
    }

    async fn shared_get(
        &mut self,
        key: String,
    ) -> wasmtime::Result<Result<Option<Vec<u8>>, wit_storage::StorageError>> {
        if let Err(e) = self.validate_storage_key(&key) {
            return Ok(Err(e));
        }

        let key = self.module_shared_key(key)?;

        Ok(Ok(self.storage.get(&key).await))
    }

    async fn shared_set(
        &mut self,
        key: String,
        value: Vec<u8>,
        ttl_milliseconds: Option<u64>,
    ) -> wasmtime::Result<Result<(), wit_storage::StorageError>> {
        if let Err(e) = self.validate_storage_key(&key) {
            return Ok(Err(e));
        }

        if let Err(e) = self.validate_storage_value(&value) {
            return Ok(Err(e));
        }

        let ttl = match Self::storage_ttl(ttl_milliseconds) {
            Ok(ttl) => ttl,
            Err(error) => return Ok(Err(error)),
        };

        let key = self.module_shared_key(key)?;

        match self.storage.set(key, value, ttl).await {
            Ok(_) => Ok(Ok(())),
            Err(StorageMapError::InvalidTTL) => Ok(Err(wit_storage::StorageError::InvalidTtl)),
            Err(error) => {
                tracing::error!(?error, "module shared storage set failed");
                Ok(Err(wit_storage::StorageError::HostFailure))
            }
        }
    }

    async fn shared_delete(
        &mut self,
        key: String,
    ) -> wasmtime::Result<Result<(), wit_storage::StorageError>> {
        if let Err(e) = self.validate_storage_key(&key) {
            return Ok(Err(e));
        }

        let key = self.module_shared_key(key)?;

        self.storage.delete(&key).await;

        Ok(Ok(()))
    }

    async fn shared_insert(
        &mut self,
        key: String,
        value: Vec<u8>,
        ttl_milliseconds: Option<u64>,
    ) -> wasmtime::Result<Result<bool, wit_storage::StorageError>> {
        if let Err(e) = self
            .validate_storage_key(&key)
            .and_then(|()| self.validate_storage_value(&value))
        {
            return Ok(Err(e));
        }

        let ttl = match Self::storage_ttl(ttl_milliseconds) {
            Ok(ttl) => ttl,
            Err(error) => return Ok(Err(error)),
        };

        let key = self.module_shared_key(key)?;

        // `update` runs the closure while the entry is locked, so only one caller sees `None`.
        let mut inserted = false;
        let result = self
            .storage
            .update(key, ttl, |current| {
                inserted = current.is_none();
                inserted.then_some(value)
            })
            .await;

        match result {
            Ok(()) => Ok(Ok(inserted)),
            Err(StorageMapError::InvalidTTL) => Ok(Err(wit_storage::StorageError::InvalidTtl)),
            Err(error) => {
                tracing::error!(?error, "module shared storage insert failed");
                Ok(Err(wit_storage::StorageError::HostFailure))
            }
        }
    }

    async fn session_take(
        &mut self,
        key: String,
    ) -> wasmtime::Result<Result<Option<Vec<u8>>, wit_storage::StorageError>> {
        if let Err(e) = self.validate_storage_key(&key) {
            return Ok(Err(e));
        }
        if !self
            .require_call(&[Capability::Storage])?
            .session
            .may_be_stored
        {
            return Ok(Ok(None));
        }
        let key = self.module_session_key(key)?;

        match self.storage.take(&key).await {
            Ok(v) => Ok(Ok(v)),
            Err(error) => {
                tracing::error!(?error, "module session take failed");
                Ok(Err(wit_storage::StorageError::HostFailure))
            }
        }
    }
}
