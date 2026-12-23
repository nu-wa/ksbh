use ::std::sync::Arc;

use wasmtime::{
    Engine, PoolingAllocationConfig, Store, StoreLimits, StoreLimitsBuilder,
    component::{self, Component, Linker},
};

use ksbh_modules_runtime::{
    KsbhModule, KsbhModulePre,
    prelude::{Capability, ModuleConfig},
};

use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Duration, Instant},
};

use crate::{
    clients::Clients,
    configuration::Configuration,
    storage::{StorageKey, StorageMap},
};

use super::{
    CompiledModule, ModuleRuntimeError,
    state::{ModuleCallContext, ModuleStoreState},
};

mod cache;
mod call;
mod imports;

const EPOCH_TICK_INTERVAL: Duration = Duration::from_millis(10);

/// Files that modules read are checked for idle ones this often, in epoch ticks: about a second.
const EXPIRE_FILES_EVERY_TICKS: u32 = 100;

/// Core instances one module call can hold at once. Measured with the bundled guests: a single
/// call needs about four, so a pool sized for fewer makes calls fail.
const CORE_INSTANCES_PER_CALL: u32 = 8;

/// Linear memories and tables one module call can hold at once. Measured: a single call hit the
/// table limit at two per slot, so both use the same multiplier as core instances.
const MEMORIES_PER_CALL: u32 = 8;
const TABLES_PER_CALL: u32 = 8;

fn cli_view(state: &mut ModuleStoreState) -> wasmtime_wasi::cli::WasiCliCtxView<'_> {
    wasmtime_wasi::cli::WasiCliCtxView {
        ctx: &mut state.cli,
        table: &mut state.table,
    }
}

pub struct ModuleRuntime {
    engine: Engine,
    linker: Linker<ModuleStoreState>,
    limits: StoreLimits,
    pub(crate) config: Arc<Configuration>,
    storage: Arc<StorageMap<StorageKey, Vec<u8>>>,
    clients: Arc<Clients>,
    files: Arc<super::files::FileStore>,
    database: Arc<super::database::DatabaseStore>,
    /// One permit per pool slot. `None` when the pooling allocator is off.
    instance_slots: Option<Arc<Semaphore>>,
}

impl ModuleRuntime {
    pub fn new(
        cfg: Arc<Configuration>,
        storage: Arc<StorageMap<StorageKey, Vec<u8>>>,
        clients: Arc<Clients>,
    ) -> Result<Self, ModuleRuntimeError> {
        let mut config = wasmtime::Config::new();
        config.wasm_component_model_async(true);
        config.wasm_component_model(true);
        config.epoch_interruption(true);
        // Compile the guests one at a time: parallel compilation peaks at several times the
        // memory of a single compile, and every module is compiled at startup.
        config.parallel_compilation(false);
        config.cache(cache::open(cfg.wasm.cache_directory.clone()));

        let instance_slots = if cfg.wasm.pooling.enabled {
            // The semaphore limits whole calls. A call holds several core instances, memories and
            // tables, so the pool's limits for those are multiples of the call limit.
            let instances = cfg.wasm.pooling.max_instances.get();
            let mut pool = PoolingAllocationConfig::new();
            pool.total_component_instances(instances)
                .total_core_instances(instances.saturating_mul(CORE_INSTANCES_PER_CALL))
                .total_memories(instances.saturating_mul(MEMORIES_PER_CALL))
                .total_tables(instances.saturating_mul(TABLES_PER_CALL))
                .total_stacks(instances)
                .max_memory_size(cfg.wasm.memory_size)
                .table_elements(cfg.wasm.table_size);
            // Keeping the first pages of each slot resident avoids a page fault per touched page
            // on the next call that uses the slot.
            let keep_resident = (cfg.wasm.pooling.keep_resident_kib as usize).saturating_mul(1024);
            pool.linear_memory_keep_resident(keep_resident)
                .table_keep_resident(keep_resident);
            // The default reservation is 4 GiB per memory, which makes a pool of hundreds of
            // slots reserve about a terabyte of address space. Guests cannot grow past the limit.
            config.memory_reservation(cfg.wasm.memory_size as u64);
            config.allocation_strategy(pool);
            Some(Arc::new(Semaphore::new(instances as usize)))
        } else {
            None
        };

        for capability in [Capability::FilesWrite, Capability::DatabaseWrite] {
            if cfg.wasm.allowed_capabilities.contains(&capability) {
                tracing::warn!(?capability, "modules may change their files and database");
            }
        }

        let engine = Engine::new(&config)?;
        let mut linker = Linker::new(&engine);

        KsbhModule::add_to_linker::<_, component::HasSelf<_>>(&mut linker, |state| state)?;
        wasmtime_wasi::p2::bindings::random::random::add_to_linker::<_, component::HasSelf<_>>(
            &mut linker,
            |state| state,
        )?;
        wasmtime_wasi::p2::bindings::random::insecure_seed::add_to_linker::<
            _,
            component::HasSelf<_>,
        >(&mut linker, |state| state)?;
        wasmtime_wasi::p2::bindings::clocks::wall_clock::add_to_linker::<_, component::HasSelf<_>>(
            &mut linker,
            |state| state,
        )?;

        wasmtime_wasi::p2::bindings::clocks::monotonic_clock::add_to_linker::<
            _,
            component::HasSelf<_>,
        >(&mut linker, |state| state)?;

        use wasmtime_wasi::p2::bindings::cli;
        cli::exit::add_to_linker::<_, wasmtime_wasi::cli::WasiCli>(&mut linker, cli_view)?;
        cli::environment::add_to_linker::<_, wasmtime_wasi::cli::WasiCli>(&mut linker, cli_view)?;
        cli::stdin::add_to_linker::<_, wasmtime_wasi::cli::WasiCli>(&mut linker, cli_view)?;
        cli::stdout::add_to_linker::<_, wasmtime_wasi::cli::WasiCli>(&mut linker, cli_view)?;
        cli::stderr::add_to_linker::<_, wasmtime_wasi::cli::WasiCli>(&mut linker, cli_view)?;
        cli::terminal_input::add_to_linker::<_, wasmtime_wasi::cli::WasiCli>(
            &mut linker,
            cli_view,
        )?;
        cli::terminal_output::add_to_linker::<_, wasmtime_wasi::cli::WasiCli>(
            &mut linker,
            cli_view,
        )?;
        cli::terminal_stdin::add_to_linker::<_, wasmtime_wasi::cli::WasiCli>(
            &mut linker,
            cli_view,
        )?;
        cli::terminal_stdout::add_to_linker::<_, wasmtime_wasi::cli::WasiCli>(
            &mut linker,
            cli_view,
        )?;
        cli::terminal_stderr::add_to_linker::<_, wasmtime_wasi::cli::WasiCli>(
            &mut linker,
            cli_view,
        )?;

        wasmtime_wasi_io::add_to_linker_async(&mut linker)?;

        let database = Arc::new(super::database::DatabaseStore::new(
            storage.backend().clone(),
            cfg.modules.database.clone(),
        ));

        Ok(Self {
            engine,
            linker,
            storage,
            files: Arc::new(super::files::FileStore::new(
                cfg.modules.data_directory.clone(),
                cfg.modules.files.clone(),
            )),
            database,
            config: cfg.clone(),
            clients,
            limits: StoreLimitsBuilder::new()
                .memory_size(cfg.wasm.memory_size)
                .table_elements(cfg.wasm.table_size)
                .memories(1)
                .tables(64)
                .instances(64)
                .build(),
            instance_slots,
        })
    }

    /// Takes a pool slot for one guest instance, or returns `None` when pooling is off. The caller
    /// keeps the permit until its store is dropped, because the store owns the instance's memory.
    async fn acquire_slot(&self) -> Result<Option<OwnedSemaphorePermit>, ModuleRuntimeError> {
        let Some(slots) = &self.instance_slots else {
            return Ok(None);
        };
        let permit =
            tokio::time::timeout(self.config.wasm.timeout, Arc::clone(slots).acquire_owned())
                .await
                .map_err(|_error| ModuleRuntimeError::Timeout)?
                .map_err(|_error| {
                    ModuleRuntimeError::WasmtimeError(wasmtime::Error::msg(
                        "module instance pool is closed",
                    ))
                })?;
        Ok(Some(permit))
    }

    pub async fn validate_configuration(
        &self,
        compiled_module: &CompiledModule,
        config: &[ModuleConfig],
        granted_capabilities: &[Capability],
    ) -> Result<(), ModuleRuntimeError> {
        if let Some(capability) = compiled_module
            .metadata
            .capabilities
            .iter()
            .find(|capability| !granted_capabilities.contains(capability))
        {
            return Err(ModuleRuntimeError::MissingCapabilityGrant(*capability));
        }

        if let Some(capability) = granted_capabilities
            .iter()
            .find(|capability| !self.config.wasm.allowed_capabilities.contains(capability))
        {
            return Err(ModuleRuntimeError::CapabilityNotAllowed(*capability));
        }

        // Declared before the store, so the store is dropped first and the slot is freed after it.
        let _slot = self.acquire_slot().await?;
        let mut store = self.create_store(vec![], None);

        tokio::time::timeout(self.config.wasm.timeout, async {
            let instantiated_module = compiled_module
                .pre_instantiation_module_plan
                .instantiate_async(&mut store)
                .await?;

            instantiated_module
                .ksbh_module_module()
                .call_validate_config(&mut store, config)
                .await
        })
        .await
        .map_err(|_error| ModuleRuntimeError::Timeout)??
        .map_err(ModuleRuntimeError::ModuleError)
    }

    pub async fn load_module(
        &self,
        path: impl AsRef<::std::path::Path>,
    ) -> Result<CompiledModule, ModuleRuntimeError> {
        let path = path.as_ref();

        let component = Component::from_file(&self.engine, path)?;
        let mut capabilities = Vec::new();

        for (import, _) in component.component_type().imports(&self.engine) {
            let import_without_version = import
                .split_once('@')
                .map_or(import, |(interface, _)| interface);

            let capability = imports::capability_of(import_without_version)
                .ok_or_else(|| ModuleRuntimeError::UnsupportedImport(import.to_string()))?;

            let Some(capability) = capability else {
                continue;
            };

            if !capabilities.contains(&capability) {
                capabilities.push(capability);
            }
        }

        let pre_instantiation_module_plan = self.linker.instantiate_pre(&component)?;

        let mut store = self.create_store(vec![], None);

        let pre = KsbhModulePre::new(pre_instantiation_module_plan)?;

        let metadata = tokio::time::timeout(self.config.wasm.timeout, async {
            let module = pre.instantiate_async(&mut store).await?;
            module.ksbh_module_module().call_metadata(&mut store).await
        })
        .await
        .map_err(|_error| ModuleRuntimeError::Timeout)??;

        if metadata.mod_type.is_empty() {
            return Err(ModuleRuntimeError::InvalidMetadata(
                "mod-type cannot be empty".to_string(),
            ));
        }

        if metadata.events.is_empty() {
            return Err(ModuleRuntimeError::InvalidMetadata(
                "events cannot be empty".to_string(),
            ));
        }

        fn has_duplicates<T: PartialEq>(items: &[T]) -> bool {
            items
                .iter()
                .enumerate()
                .any(|(index, item)| items.iter().take(index).any(|seen| seen == item))
        }

        if has_duplicates(&metadata.events) {
            return Err(ModuleRuntimeError::InvalidMetadata(
                "events contains duplicates".to_string(),
            ));
        }

        if has_duplicates(&metadata.capabilities) {
            return Err(ModuleRuntimeError::InvalidMetadata(
                "capabilities contains duplicates".to_string(),
            ));
        }

        if has_duplicates(&metadata.reads) {
            return Err(ModuleRuntimeError::InvalidMetadata(
                "reads contains duplicates".to_string(),
            ));
        }

        let wants_database = metadata
            .capabilities
            .iter()
            .any(|cap| matches!(cap, Capability::Database | Capability::DatabaseWrite));
        if wants_database && self.storage.backend().is_memory_only() {
            return Err(ModuleRuntimeError::NoDatabase);
        }

        for cap in capabilities {
            if !metadata.capabilities.contains(&cap) {
                return Err(ModuleRuntimeError::UndeclaredCapability(cap));
            }
        }

        Ok(CompiledModule::new(path, pre, metadata))
    }

    pub async fn run_epoch_timer(&self) {
        let start = Instant::now() + EPOCH_TICK_INTERVAL;
        let mut timer = tokio::time::interval_at(start, EPOCH_TICK_INTERVAL);

        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut ticks = 0u32;
        loop {
            timer.tick().await;
            self.engine.increment_epoch();
            ticks = ticks.wrapping_add(1);
            if ticks.is_multiple_of(EXPIRE_FILES_EVERY_TICKS) {
                self.files.expire();
                self.database.expire();
            }
        }
    }

    fn create_store(
        &self,
        capabilities: Vec<Capability>,
        module_call_context: Option<ModuleCallContext>,
    ) -> Store<ModuleStoreState> {
        let mut store = Store::new(
            &self.engine,
            ModuleStoreState {
                limits: self.limits.clone(),
                config: self.config.clone(),
                storage: self.storage.clone(),
                clients: self.clients.clone(),
                files: self.files.clone(),
                database: self.database.clone(),
                call: module_call_context,
                capabilities,
                table: wasmtime::component::ResourceTable::new(),
                clocks: wasmtime_wasi::clocks::WasiClocksCtx::default(),
                random: wasmtime_wasi::random::WasiRandomCtx::default(),
                cli: wasmtime_wasi::cli::WasiCliCtx::default(),
            },
        );

        store.limiter(|state| &mut state.limits);
        // The guest yields to the runtime on every tick, so one that loops shares its worker
        // thread with other requests. Callers bound the whole call with `wasm.timeout`.
        store.set_epoch_deadline(1);
        store.epoch_deadline_async_yield_and_update(1);

        store
    }
}
