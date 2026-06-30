use ksbh_modules_abi::{
    functions::KSBHHostSignalKind,
    prelude::{KSBHBytes, KSBHHostFnReturn, KSBHStorageScope, KSBHString},
    types::KSBHHostCtxHandle,
};

use super::active_call::ActiveModuleCall;

const MAX_STORAGE_DATA_SIZE: usize = 1024 * 1024;

fn resolve_call(handle: KSBHHostCtxHandle) -> &'static ActiveModuleCall {
    unsafe { &*(handle.inner as *const ActiveModuleCall) }
}

pub(crate) unsafe extern "C" fn host_fn_log(
    ctx_handle: KSBHHostCtxHandle,
    level: ksbh_modules_abi::types::LogLevel,
    message: KSBHBytes,
) -> KSBHHostFnReturn {
    let active_call = resolve_call(ctx_handle);
    let message = ::std::str::from_utf8(message.as_slice()).unwrap_or_default();
    let formatted = format!("[module: {}] {}", active_call.module_name, message);

    match level {
        ksbh_modules_abi::types::LogLevel::Error => tracing::error!("{}", formatted),
        ksbh_modules_abi::types::LogLevel::Warn => tracing::warn!("{}", formatted),
        ksbh_modules_abi::types::LogLevel::Info => tracing::info!("{}", formatted),
        ksbh_modules_abi::types::LogLevel::Debug => tracing::debug!("{}", formatted),
        ksbh_modules_abi::types::LogLevel::Trace => tracing::trace!("{}", formatted),
    }

    KSBHHostFnReturn::Success
}

pub(crate) unsafe extern "C" fn host_fn_reputation_good_boy(
    ctx_handle: KSBHHostCtxHandle,
) -> KSBHHostFnReturn {
    let active_call = resolve_call(ctx_handle);
    active_call
        .reputation_store
        .good_boy(active_call.reputation_key);
    KSBHHostFnReturn::Success
}

pub(crate) unsafe extern "C" fn host_fn_reputation_get_score(
    ctx_handle: KSBHHostCtxHandle,
    out: *mut u64,
) -> KSBHHostFnReturn {
    if out.is_null() {
        return KSBHHostFnReturn::BadArgument;
    }
    let active_call = resolve_call(ctx_handle);
    let score = active_call
        .reputation_store
        .get_score(active_call.reputation_key, active_call.client_ip);
    unsafe {
        *out = score;
    }
    KSBHHostFnReturn::Success
}

pub(crate) unsafe extern "C" fn host_fn_signal_get(
    ctx_handle: KSBHHostCtxHandle,
    kind: KSBHHostSignalKind,
    out: *mut u64,
) -> KSBHHostFnReturn {
    if out.is_null() {
        return KSBHHostFnReturn::BadArgument;
    }
    let active_call = resolve_call(ctx_handle);
    let signal = active_call.signals.get(kind);
    unsafe {
        *out = signal;
    }
    KSBHHostFnReturn::Success
}

pub(crate) unsafe extern "C" fn host_fn_storage_get(
    ctx_handle: KSBHHostCtxHandle,
    scope: KSBHStorageScope,
    module_name: KSBHBytes,
    key: KSBHBytes,
    out: *mut KSBHBytes,
) -> KSBHHostFnReturn {
    if out.is_null() {
        return KSBHHostFnReturn::BadArgument;
    }
    let active_call = resolve_call(ctx_handle);
    let key_str = match ::std::str::from_utf8(key.as_slice()) {
        Ok(s) => s,
        Err(_) => return KSBHHostFnReturn::BadArgument,
    };

    let data: Option<crate::KsbhVec<u8>> = match scope {
        KSBHStorageScope::ModuleSession => {
            let mod_name = match ::std::str::from_utf8(module_name.as_slice()) {
                Ok(s) => s,
                Err(_) => return KSBHHostFnReturn::BadArgument,
            };
            active_call
                .session_store
                .get(mod_name, active_call.session_id, key_str)
        }
        KSBHStorageScope::SharedSession => {
            active_call
                .session_store
                .get("__ksbh_shared__", active_call.session_id, key_str)
        }
        KSBHStorageScope::Global => active_call.global_store.get(key_str),
    };

    let Some(data) = data else {
        return KSBHHostFnReturn::NotFound;
    };

    if data.len() > MAX_STORAGE_DATA_SIZE {
        return KSBHHostFnReturn::HostFailure;
    }

    unsafe {
        let needed = data.len();
        let out_buf = &mut *out;
        if out_buf.len < needed {
            out_buf.len = needed;
            return KSBHHostFnReturn::HostFailure;
        }
        ::std::ptr::copy_nonoverlapping(data.as_ptr(), out_buf.ptr as *mut u8, needed);
        out_buf.len = needed;
    }

    KSBHHostFnReturn::Success
}

pub(crate) unsafe extern "C" fn host_fn_storage_set(
    ctx_handle: KSBHHostCtxHandle,
    scope: KSBHStorageScope,
    module_name: KSBHBytes,
    key: KSBHBytes,
    value: KSBHBytes,
    ttl: u64,
) -> KSBHHostFnReturn {
    let active_call = resolve_call(ctx_handle);
    let key_str = match ::std::str::from_utf8(key.as_slice()) {
        Ok(s) => s,
        Err(_) => return KSBHHostFnReturn::BadArgument,
    };
    let value_bytes = value.as_slice().to_vec();

    if value_bytes.len() > MAX_STORAGE_DATA_SIZE {
        return KSBHHostFnReturn::BadArgument;
    }

    let ttl_opt = if ttl == 0 { None } else { Some(ttl) };

    match scope {
        KSBHStorageScope::ModuleSession => {
            let mod_name = match ::std::str::from_utf8(module_name.as_slice()) {
                Ok(s) => s,
                Err(_) => return KSBHHostFnReturn::BadArgument,
            };
            active_call.session_store.set(
                mod_name,
                active_call.session_id,
                key_str,
                value_bytes.into(),
                ttl_opt,
            );
        }
        KSBHStorageScope::SharedSession => {
            active_call.session_store.set(
                "__ksbh_shared__",
                active_call.session_id,
                key_str,
                value_bytes.into(),
                ttl_opt,
            );
        }
        KSBHStorageScope::Global => {
            active_call
                .global_store
                .set(key_str, value_bytes.into(), ttl_opt);
        }
    }

    KSBHHostFnReturn::Success
}

pub(crate) unsafe extern "C" fn host_fn_storage_delete(
    ctx_handle: KSBHHostCtxHandle,
    scope: KSBHStorageScope,
    module_name: KSBHBytes,
    key: KSBHBytes,
) -> KSBHHostFnReturn {
    let active_call = resolve_call(ctx_handle);
    let key_str = match ::std::str::from_utf8(key.as_slice()) {
        Ok(s) => s,
        Err(_) => return KSBHHostFnReturn::BadArgument,
    };

    match scope {
        KSBHStorageScope::ModuleSession => {
            let mod_name = match ::std::str::from_utf8(module_name.as_slice()) {
                Ok(s) => s,
                Err(_) => return KSBHHostFnReturn::BadArgument,
            };
            active_call
                .session_store
                .delete(mod_name, active_call.session_id, key_str);
        }
        KSBHStorageScope::SharedSession => {
            active_call
                .session_store
                .delete("__ksbh_shared__", active_call.session_id, key_str);
        }
        KSBHStorageScope::Global => {
            active_call.global_store.delete(key_str);
        }
    }

    KSBHHostFnReturn::Success
}

pub(crate) fn bytes_to_string(value: &[u8]) -> KSBHString {
    KSBHString {
        inner: KSBHBytes::from_slice(value),
    }
}
