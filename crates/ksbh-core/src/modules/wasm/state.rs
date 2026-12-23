use ::std::sync::Arc;

use ksbh_modules_runtime::{
    ksbh::module::storage as wit_storage, ksbh::module::types as wit_types, prelude::Capability,
};
use wasmtime::{
    StoreLimits,
    component::{Resource, ResourceTable},
};
use wasmtime_wasi::{
    cli::WasiCliCtx,
    clocks::{WasiClocksCtx, WasiClocksCtxView},
    p2::{
        DynPollable,
        bindings::{
            clocks::{monotonic_clock as wasi_monotonic_clock, wall_clock as wasi_wall_clock},
            random::{insecure_seed as wasi_insecure_seed, random as wasi_random},
        },
    },
    random::WasiRandomCtx,
};

use crate::{
    clients::{ClientKeys, Clients},
    configuration::Configuration,
    storage::{StorageKey, StorageMap},
};

use super::outbound::OutboundHttpPolicy;

mod client;
mod database;
mod files;
mod storage;

/// The session a module call stores data under.
#[derive(Clone, Copy)]
pub struct ModuleSession {
    pub id: uuid::Uuid,
    /// False while `id` was generated during this request and nothing has been stored under it,
    /// so reads can answer "nothing" without asking Postgres.
    pub may_be_stored: bool,
}

pub struct ModuleStoreState {
    pub(super) limits: StoreLimits,

    pub(super) config: Arc<Configuration>,
    pub(super) storage: Arc<StorageMap<StorageKey, Vec<u8>>>,
    pub(super) clients: Arc<Clients>,
    pub(super) files: Arc<super::files::FileStore>,
    pub(super) database: Arc<super::database::DatabaseStore>,
    pub(super) call: Option<ModuleCallContext>,
    pub(super) capabilities: Vec<Capability>,

    pub(super) table: ResourceTable,
    pub(super) clocks: WasiClocksCtx,
    pub(super) random: WasiRandomCtx,
    pub(super) cli: WasiCliCtx,
}

pub struct ModuleCallContext {
    pub(super) configured_module_name: String,
    pub(super) session: ModuleSession,
    pub(super) client_keys: ClientKeys,
    pub(super) outbound_http: OutboundHttpPolicy,
}

impl ModuleStoreState {
    pub(super) fn require_call(
        &self,
        required_capabilities: &[Capability],
    ) -> wasmtime::Result<&ModuleCallContext> {
        let call = match &self.call {
            Some(call) => call,
            None => {
                return Err(wasmtime::Error::msg("Call context is required"));
            }
        };

        for cap in required_capabilities.iter() {
            if !self.capabilities.contains(cap) {
                return Err(wasmtime::Error::msg("Module is missing Capability"));
            }
        }

        Ok(call)
    }

    fn validate_storage_key(&self, key: &str) -> Result<(), wit_storage::StorageError> {
        if key.is_empty() || key.len() > self.config.storage.max_key_size as usize {
            return Err(wit_storage::StorageError::InvalidKey);
        }

        Ok(())
    }

    fn validate_storage_value(&self, value: &[u8]) -> Result<(), wit_storage::StorageError> {
        if value.len() > self.config.storage.max_value_size as usize {
            return Err(wit_storage::StorageError::ValueTooLarge);
        }

        Ok(())
    }

    fn storage_ttl(
        ttl_milliseconds: Option<u64>,
    ) -> Result<Option<tokio::time::Duration>, wit_storage::StorageError> {
        match ttl_milliseconds {
            Some(0) => Err(wit_storage::StorageError::InvalidTtl),
            Some(milliseconds) => Ok(Some(tokio::time::Duration::from_millis(milliseconds))),
            None => Ok(None),
        }
    }

    fn module_session_key(&self, key: String) -> wasmtime::Result<StorageKey> {
        let call = self.require_call(&[Capability::Storage])?;

        Ok(StorageKey::ModuleSession {
            module_name: call.configured_module_name.clone(),
            session_id: call.session.id,
            key,
        })
    }

    fn module_shared_key(&self, key: String) -> wasmtime::Result<StorageKey> {
        let call = self.require_call(&[Capability::Storage])?;

        Ok(StorageKey::ModuleShared {
            module_name: call.configured_module_name.clone(),
            key,
        })
    }
}

impl wit_types::Host for ModuleStoreState {}

impl wasi_insecure_seed::Host for ModuleStoreState {
    fn insecure_seed(&mut self) -> wasmtime::Result<(u64, u64)> {
        <WasiRandomCtx as wasi_insecure_seed::Host>::insecure_seed(&mut self.random)
    }
}

impl wasi_random::Host for ModuleStoreState {
    fn get_random_bytes(&mut self, len: u64) -> wasmtime::Result<Vec<u8>> {
        self.require_call(&[Capability::SecureRandom])?;

        <WasiRandomCtx as wasi_random::Host>::get_random_bytes(&mut self.random, len)
    }

    fn get_random_u64(&mut self) -> wasmtime::Result<u64> {
        self.require_call(&[Capability::SecureRandom])?;

        <WasiRandomCtx as wasi_random::Host>::get_random_u64(&mut self.random)
    }
}

impl wasmtime_wasi_io::IoView for ModuleStoreState {
    fn table(&mut self) -> &mut ResourceTable {
        &mut self.table
    }
}

impl wasi_wall_clock::Host for ModuleStoreState {
    fn now(&mut self) -> wasmtime::Result<wasi_wall_clock::Datetime> {
        self.require_call(&[Capability::Clock])?;

        let mut view = WasiClocksCtxView {
            ctx: &mut self.clocks,
            table: &mut self.table,
        };

        <WasiClocksCtxView<'_> as wasi_wall_clock::Host>::now(&mut view)
    }

    fn resolution(&mut self) -> wasmtime::Result<wasi_wall_clock::Datetime> {
        self.require_call(&[Capability::Clock])?;

        let mut view = WasiClocksCtxView {
            ctx: &mut self.clocks,
            table: &mut self.table,
        };

        <WasiClocksCtxView<'_> as wasi_wall_clock::Host>::resolution(&mut view)
    }
}

impl wasi_monotonic_clock::Host for ModuleStoreState {
    fn now(&mut self) -> wasmtime::Result<wasi_monotonic_clock::Instant> {
        let mut view = WasiClocksCtxView {
            ctx: &mut self.clocks,
            table: &mut self.table,
        };

        <WasiClocksCtxView<'_> as wasi_monotonic_clock::Host>::now(&mut view)
    }

    fn resolution(&mut self) -> wasmtime::Result<wasi_monotonic_clock::Instant> {
        let mut view = WasiClocksCtxView {
            ctx: &mut self.clocks,
            table: &mut self.table,
        };

        <WasiClocksCtxView<'_> as wasi_monotonic_clock::Host>::resolution(&mut view)
    }

    fn subscribe_instant(
        &mut self,
        when: wasi_monotonic_clock::Instant,
    ) -> wasmtime::Result<Resource<DynPollable>> {
        let mut view = WasiClocksCtxView {
            ctx: &mut self.clocks,
            table: &mut self.table,
        };

        <WasiClocksCtxView<'_> as wasi_monotonic_clock::Host>::subscribe_instant(&mut view, when)
    }

    fn subscribe_duration(
        &mut self,
        duration: wasi_monotonic_clock::Duration,
    ) -> wasmtime::Result<Resource<DynPollable>> {
        let mut view = WasiClocksCtxView {
            ctx: &mut self.clocks,
            table: &mut self.table,
        };

        <WasiClocksCtxView<'_> as wasi_monotonic_clock::Host>::subscribe_duration(
            &mut view, duration,
        )
    }
}
