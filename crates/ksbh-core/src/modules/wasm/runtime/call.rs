use ksbh_modules_runtime::prelude::{Call, Outcome};

use super::{
    super::{
        CompiledModule, ModuleRuntimeError,
        outbound::OutboundHttpPolicy,
        state::{ModuleCallContext, ModuleSession},
        warm::WarmInstance,
    },
    ModuleRuntime,
};

impl ModuleRuntime {
    pub async fn call_module(
        &self,
        compiled_module: &CompiledModule,
        input: &Call,
        configured_module_name: &str,
        call_limit: &tokio::sync::Semaphore,
        session: &mut ModuleSession,
        client_keys: crate::clients::ClientKeys,
    ) -> Result<Outcome, ModuleRuntimeError> {
        let _permit = tokio::time::timeout(self.config.wasm.timeout, call_limit.acquire())
            .await
            .map_err(|_error| ModuleRuntimeError::Timeout)?
            .map_err(|_error| {
                ModuleRuntimeError::WasmtimeError(wasmtime::Error::msg(
                    "module call limit is closed",
                ))
            })?;

        let capabilities = &compiled_module.metadata.capabilities;

        let configuration = match input {
            Call::BeforeRouting(call) | Call::MatchedRequest(call) | Call::OnResponse(call) => {
                &call.configuration
            }
        };
        let setting = |name: &str| {
            configuration
                .iter()
                .find(|item| item.name == name)
                .map(|item| item.value.as_str())
        };
        let outbound_http = OutboundHttpPolicy {
            allowed_hosts: setting("allowed-hosts")
                .unwrap_or_default()
                .split(',')
                .map(|host| host.trim().to_ascii_lowercase())
                .filter(|host| !host.is_empty())
                .collect(),
            allow_private_networks: setting("allow-private-networks") == Some("true"),
        };

        let call_context = ModuleCallContext {
            configured_module_name: configured_module_name.to_string(),
            session: *session,
            client_keys,
            outbound_http,
        };
        let reuse = &self.config.wasm.reuse;
        let idle = if reuse.enabled {
            compiled_module.idle.take()
        } else {
            None
        };
        let mut warm = match idle {
            Some(mut warm) => {
                warm.store.data_mut().call = Some(call_context);
                warm.store.set_epoch_deadline(1);
                warm
            }
            None => {
                let slot = self.acquire_slot().await?;
                WarmInstance {
                    store: self.create_store(capabilities.clone(), Some(call_context)),
                    module: None,
                    calls: 0,
                    _slot: slot,
                }
            }
        };

        // Until the call returns normally, assume it stored something before it failed.
        session.may_be_stored = true;
        let result = tokio::time::timeout(self.config.wasm.timeout, async {
            let module = match warm.module.take() {
                Some(module) => module,
                None => {
                    compiled_module
                        .pre_instantiation_module_plan
                        .instantiate_async(&mut warm.store)
                        .await?
                }
            };
            let outcome = module
                .ksbh_module_module()
                .call_handle(&mut warm.store, input)
                .await;
            warm.module = Some(module);
            outcome
        })
        .await
        .map_err(|_error| ModuleRuntimeError::Timeout)?;

        // A trap or timeout can leave the guest half way through a call, so only an instance whose
        // call returned normally is kept. The guest may still have returned its own error.
        let outcome = result?;
        // The module may have renewed the session. A call that failed does not change it.
        if outcome.is_ok()
            && let Some(call) = &warm.store.data().call
        {
            *session = call.session;
        }
        warm.calls = warm.calls.saturating_add(1);
        let pool_has_room = match &self.instance_slots {
            Some(slots) => {
                slots.available_permits()
                    >= self.config.wasm.pooling.max_instances.get() as usize / 2
            }
            None => true,
        };
        if reuse.enabled && warm.calls < reuse.max_calls.get() && pool_has_room {
            // A full list drops the instance, which frees its slot.
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a full idle list hands the instance back, and dropping it is the point"
            )]
            let _ = compiled_module
                .idle
                .give(warm, reuse.max_idle.get() as usize);
        }

        outcome.map_err(ModuleRuntimeError::ModuleError)
    }
}
