use std::sync::Arc;

use ksbh_types::{KsbhHeapStr, KsbhMap, KsbhPathBuf, KsbhVec};

use crate::storage::{
    reputation_store::ReputationStore,
    session_store::{GlobalStore, SessionStore},
};

use ksbh_modules_abi::{
    convert::build_kv_entries,
    prelude::{
        KSBHBytes, KSBHModuleDecision, KSBHSliceKVStrings, KSBHString, ModuleContext,
        ModuleResponse, RequestInfo,
    },
    types::{KSBHHostCtxHandle, KSBHKVString, SessionID},
};

use super::active_call::ActiveModuleCall;
use super::host_functions::{
    bytes_to_string, host_fn_log, host_fn_reputation_get_score, host_fn_reputation_good_boy,
    host_fn_signal_get, host_fn_storage_delete, host_fn_storage_get, host_fn_storage_set,
};
use super::{HeaderModifications, ModuleCallInput, ModuleCallOutcome};

#[derive(Debug, thiserror::Error)]
pub enum ModuleHostError {
    #[error("module not found")]
    ModuleNotFound,
    #[error("{0}")]
    ModuleError(String),
    #[error("{0}")]
    InternalError(String),
}

pub struct ModuleHost {
    modules: KsbhMap<KsbhHeapStr, super::module_instance::ModuleInstance>,
    pub module_paths: KsbhMap<KsbhPathBuf, KsbhHeapStr>,
    session_store: SessionStore,
    global_store: GlobalStore,
    reputation_store: ReputationStore,
    signals: crate::KsbhArc<dyn crate::metrics::runtime_signals::RuntimeSignalReader>,
}

impl ModuleHost {
    pub fn new(
        store: crate::KsbhArc<
            crate::storage::redis_hashmap::RedisHashMap<
                crate::storage::module_session_key::ModuleSessionKey,
                crate::KsbhVec<u8>,
            >,
        >,
        signals: crate::KsbhArc<dyn crate::metrics::runtime_signals::RuntimeSignalReader>,
    ) -> Self {
        Self {
            modules: KsbhMap::new(),
            module_paths: KsbhMap::new(),
            session_store: SessionStore::new(store.clone()),
            global_store: GlobalStore::new(store.clone()),
            reputation_store: ReputationStore::new(store),
            signals,
        }
    }

    pub fn reputation_observe(
        &self,
        reputation_key: [u8; 32],
        client_ip: Option<std::net::IpAddr>,
        delta: u64,
    ) {
        self.reputation_store
            .observe(reputation_key, client_ip, delta);
    }

    pub fn reputation_good_boy(&self, reputation_key: [u8; 32]) {
        self.reputation_store.good_boy(reputation_key);
    }

    pub fn reputation_get_score(
        &self,
        reputation_key: [u8; 32],
        client_ip: Option<std::net::IpAddr>,
    ) -> u64 {
        self.reputation_store.get_score(reputation_key, client_ip)
    }
}

impl ModuleHost {
    pub fn load_module<P: AsRef<::std::path::Path>>(
        &self,
        path: P,
    ) -> Result<(), super::module_instance::ModuleInstanceError> {
        let module_instance = super::module_instance::ModuleInstance::load(&path)?;
        let mod_type = module_instance.mod_type.clone();
        let path_buf = path.as_ref().to_path_buf();

        let old = self
            .modules
            .insert(mod_type.clone().into(), module_instance);

        if let Some(old_instance) = old {
            tracing::info!(
                "Reloaded module type {:?} (old: {:?}, new: {})",
                mod_type,
                old_instance.file_name,
                path_buf.display(),
            );
        } else {
            tracing::info!(
                "Loaded module type {:?} from {}",
                mod_type,
                path_buf.display()
            );
        }

        self.module_paths.insert(path_buf.into(), mod_type.into());

        Ok(())
    }

    pub fn unload_module(&self, mod_type: &KsbhHeapStr) {
        if let Some((_, instance)) = self.modules.remove(mod_type) {
            tracing::info!(
                "Unloaded module type {:?} (was: {:?})",
                mod_type,
                instance.file_name
            );
        }
        for entry in self.module_paths.iter() {
            if entry.value() == mod_type {
                self.module_paths.remove(entry.key());
            }
        }
    }

    pub fn module_type_for_path(&self, path: &std::path::Path) -> Option<KsbhHeapStr> {
        let path_key = KsbhPathBuf::from(path.to_path_buf());
        self.module_paths
            .get(&path_key)
            .map(|entry| entry.value().clone())
    }

    pub fn call_module(
        &self,
        input: ModuleCallInput<'_>,
    ) -> Result<ModuleCallOutcome, ModuleHostError> {
        let module_type_key = KsbhHeapStr::from(input.module_type.as_str());
        let module = match self.modules.get(&module_type_key) {
            Some(module) => module,
            None => return Err(ModuleHostError::ModuleNotFound),
        };
        let module = module.value();

        let active_call = Arc::new(ActiveModuleCall::new(
            input.module_name.to_owned(),
            input.observed.session_id,
            input.observed.client.reputation_key,
            Some(input.observed.client.ip),
            self.session_store.clone(),
            self.global_store.clone(),
            self.signals.clone(),
        ));
        let ctx_handle = Arc::as_ptr(&active_call) as *mut std::ffi::c_void;

        let query_params = build_kv_entries(
            input
                .observed
                .http_request
                .query
                .params
                .iter()
                .map(|(k, v)| (k.as_ref(), v.as_ref())),
        );
        let request_info = RequestInfo {
            uri: KSBHString::from_str(input.observed.http_request.uri.as_ref()),
            host: KSBHString::from_str(input.observed.http_request.host.as_ref()),
            method: KSBHString::from_str(input.observed.http_request.method.as_str()),
            path: KSBHString::from_str(input.observed.http_request.query.path.as_ref()),
            query_params: KSBHSliceKVStrings {
                ptr: query_params.as_ptr(),
                len: query_params.len(),
            },
            scheme: KSBHString::from_str(input.observed.http_request.scheme.as_str()),
            port: input.observed.http_request.port,
            is_ws_handshake: input.observed.is_websocket_handshake as u8,
        };

        let header_entries = build_header_entries(input.headers);
        let body = input.body.map_or(
            KSBHBytes {
                ptr: std::ptr::null(),
                len: 0,
            },
            bytes_from_bytes,
        );
        let cookie_header = input.headers.get(http::header::COOKIE).map_or(
            KSBHString {
                inner: KSBHBytes {
                    ptr: std::ptr::null(),
                    len: 0,
                },
            },
            |value| KSBHString {
                inner: KSBHBytes::from_slice(value.as_bytes()),
            },
        );

        let mut ctx = ModuleContext {
            host_ctx: KSBHHostCtxHandle { inner: ctx_handle },
            config_ptr: input.config_blob.as_ptr(),
            config_len: input.config_blob.len(),
            headers: KSBHSliceKVStrings {
                ptr: header_entries.as_ptr(),
                len: header_entries.len(),
            },
            request_info: &request_info,
            body,
            cookie_header,
            reputation_key: KSBHBytes::from_slice(&input.observed.client.reputation_key),
            internal_path: KSBHString::from_str(input.internal_path),
            session_id: SessionID {
                inner: *input.observed.session_id.as_bytes(),
            },
            response_status: 0,
            response_headers: KSBHSliceKVStrings {
                ptr: std::ptr::null(),
                len: 0,
            },
            h_log_fn: host_fn_log,
            h_reputation_good_boy_fn: host_fn_reputation_good_boy,
            h_reputation_get_score_fn: host_fn_reputation_get_score,
            h_signal_get_fn: host_fn_signal_get,
            h_storage_get_fn: host_fn_storage_get,
            h_storage_set_fn: host_fn_storage_set,
            h_storage_delete_fn: host_fn_storage_delete,
        };

        let response = module.call_request_filter(input.stage, &mut ctx);
        let parsed = if response.is_null() {
            Ok(ModuleCallOutcome::Pass)
        } else {
            let parsed = parse_module_response(input.module_name, unsafe { &*response });
            unsafe {
                module.free_response(
                    &mut ctx as *mut ModuleContext,
                    response as *mut ModuleResponse,
                );
            }
            parsed
        };

        drop(active_call);

        parsed
    }
}

fn build_header_entries(headers: &http::HeaderMap) -> crate::KsbhVec<KSBHKVString> {
    headers
        .iter()
        .map(|(name, value)| KSBHKVString {
            key: KSBHString::from_str(name.as_str()),
            value: bytes_to_string(value.as_bytes()),
        })
        .collect()
}

fn bytes_from_bytes(value: &bytes::Bytes) -> KSBHBytes {
    KSBHBytes {
        ptr: value.as_ptr(),
        len: value.len(),
    }
}

fn parse_module_response(
    module_name: &str,
    response: &ModuleResponse,
) -> Result<ModuleCallOutcome, ModuleHostError> {
    let body = if response.body.len == 0 {
        bytes::Bytes::new()
    } else if response.body.ptr.is_null() {
        return Err(ModuleHostError::InternalError(format!(
            "module {module_name} returned a response body with a null pointer"
        )));
    } else {
        unsafe {
            bytes::Bytes::copy_from_slice(::std::slice::from_raw_parts(
                response.body.ptr,
                response.body.len,
            ))
        }
    };

    match response.decision {
        KSBHModuleDecision::Pass => Ok(ModuleCallOutcome::Pass),

        KSBHModuleDecision::Stop => {
            let status = http::StatusCode::from_u16(response.status_code).map_err(|error| {
                ModuleHostError::InternalError(format!(
                    "module {module_name} returned invalid status code {}: {}",
                    response.status_code, error
                ))
            })?;
            let mut http_response = http::Response::builder().status(status);
            for entry in response_headers(response)? {
                http_response = http_response.header(entry.0, entry.1);
            }
            let response = http_response
                .body(body)
                .map_err(|error| ModuleHostError::InternalError(error.to_string()))?;
            Ok(ModuleCallOutcome::Stop(response))
        }

        KSBHModuleDecision::Error => {
            let message = if body.is_empty() {
                format!("module {module_name} returned an error")
            } else {
                String::from_utf8_lossy(&body).into_owned()
            };
            Ok(ModuleCallOutcome::Error(message))
        }

        KSBHModuleDecision::PassModified => {
            let set = response_headers(response)?;
            let remove =
                if response.removed_headers.ptr.is_null() || response.removed_headers.len == 0 {
                    KsbhVec::new()
                } else {
                    let removed = unsafe {
                        ::std::slice::from_raw_parts(
                            response.removed_headers.ptr,
                            response.removed_headers.len,
                        )
                    };
                    removed
                        .iter()
                        .filter_map(|h| http::HeaderName::from_bytes(h.inner.as_slice()).ok())
                        .collect()
                };
            let mod_body =
                if response.modified_body.len > 0 && !response.modified_body.ptr.is_null() {
                    Some(unsafe {
                        bytes::Bytes::copy_from_slice(::std::slice::from_raw_parts(
                            response.modified_body.ptr,
                            response.modified_body.len,
                        ))
                    })
                } else {
                    None
                };
            Ok(ModuleCallOutcome::PassModified(HeaderModifications {
                set,
                remove,
                body: mod_body,
            }))
        }
    }
}

fn response_headers(
    response: &ModuleResponse,
) -> Result<crate::KsbhVec<(http::HeaderName, http::HeaderValue)>, ModuleHostError> {
    if response.headers.ptr.is_null() || response.headers.len == 0 {
        return Ok(KsbhVec::new());
    }
    let headers =
        unsafe { ::std::slice::from_raw_parts(response.headers.ptr, response.headers.len) };
    let mut out = KsbhVec::with_capacity(headers.len());
    for header in headers {
        let Ok(name) = http::HeaderName::from_bytes(header.key.inner.as_slice()) else {
            continue;
        };
        let Ok(value) = http::HeaderValue::from_bytes(header.value.inner.as_slice()) else {
            continue;
        };
        out.push((name, value));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::runtime::host_functions::{
        host_fn_reputation_get_score, host_fn_reputation_good_boy, host_fn_signal_get,
    };
    use ksbh_modules_abi::functions::KSBHHostSignalKind;
    use ksbh_modules_abi::prelude::KSBHHostFnReturn;

    fn make_stores() -> (SessionStore, GlobalStore) {
        let map = crate::KsbhArc::new(crate::storage::redis_hashmap::RedisHashMap::new(
            None, None, None,
        ));
        let sessions = SessionStore::new(map.clone());
        let globals = GlobalStore::new(map);
        (sessions, globals)
    }

    fn make_signals() -> Arc<dyn crate::metrics::runtime_signals::RuntimeSignalReader> {
        Arc::new(crate::metrics::runtime_signals::RuntimeSignals::new())
    }

    #[test]
    fn reputation_callbacks_use_active_call_identity_and_ip_buckets() {
        let (sessions, globals) = make_stores();
        let signals = make_signals();
        let reputation_key = [11u8; 32];
        let client_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 12)));
        let repr = ReputationStore::new(sessions.map());
        let active_call = Arc::new(ActiveModuleCall::new(
            "test-module".to_string(),
            uuid::Uuid::nil(),
            reputation_key,
            client_ip,
            sessions,
            globals,
            crate::KsbhArc::from(signals.clone()),
        ));
        let ctx_handle = Arc::as_ptr(&active_call) as *mut std::ffi::c_void;
        repr.observe(reputation_key, client_ip, 25);

        let mut score = 0u64;
        let result = unsafe {
            host_fn_reputation_get_score(KSBHHostCtxHandle { inner: ctx_handle }, &mut score)
        };
        assert_eq!(result, KSBHHostFnReturn::Success);
        assert_eq!(score, 25);

        repr.observe(reputation_key, None, 40);
        let result =
            unsafe { host_fn_reputation_good_boy(KSBHHostCtxHandle { inner: ctx_handle }) };
        assert_eq!(result, KSBHHostFnReturn::Success);

        let result = unsafe {
            host_fn_reputation_get_score(KSBHHostCtxHandle { inner: ctx_handle }, &mut score)
        };
        assert_eq!(result, KSBHHostFnReturn::Success);
        assert_eq!(score, 25);
    }

    #[test]
    fn signal_callbacks_read_live_runtime_state() {
        let (store, globals) = make_stores();
        let signals = make_signals();
        let active_call = Arc::new(ActiveModuleCall::new(
            "test-module".to_string(),
            uuid::Uuid::nil(),
            [0u8; 32],
            None,
            store.clone(),
            globals,
            crate::KsbhArc::from(signals.clone()),
        ));
        let ctx_handle = Arc::as_ptr(&active_call) as *mut std::ffi::c_void;

        struct RuntimeSignalGuard<'a> {
            signals: &'a Arc<dyn crate::metrics::runtime_signals::RuntimeSignalReader>,
        }
        impl Drop for RuntimeSignalGuard<'_> {
            fn drop(&mut self) {
                self.signals.request_finished();
            }
        }

        signals.request_started();
        let _guard = RuntimeSignalGuard { signals: &signals };
        signals.observe_completion(http::StatusCode::INTERNAL_SERVER_ERROR);

        let mut signal = 0u64;
        let result = unsafe {
            host_fn_signal_get(
                KSBHHostCtxHandle { inner: ctx_handle },
                KSBHHostSignalKind::InFlightRequests,
                &mut signal,
            )
        };
        assert_eq!(result, KSBHHostFnReturn::Success);
        assert_eq!(signal, 1);

        let result = unsafe {
            host_fn_signal_get(
                KSBHHostCtxHandle { inner: ctx_handle },
                KSBHHostSignalKind::RecentErrorRateBps,
                &mut signal,
            )
        };
        assert_eq!(result, KSBHHostFnReturn::Success);
        assert_eq!(signal, 10_000);
    }
}
