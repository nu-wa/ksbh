use crate::HostModuleCtxHandle;
use ksbh_modules_abi::{
    functions::{HostFnStorageDelete, HostFnStorageGet, HostFnStorageSet},
    prelude::{KSBHBytes, KSBHHostFnReturn, KSBHStorageScope},
};

pub struct StorageHandle {
    pub(crate) ctx_handle: HostModuleCtxHandle,
    pub(crate) module_name: String,
    get_fn: HostFnStorageGet,
    set_fn: HostFnStorageSet,
    delete_fn: HostFnStorageDelete,
}

impl StorageHandle {
    pub(crate) fn from_ffi(
        ctx_handle: HostModuleCtxHandle,
        module_name: String,
        get_fn: HostFnStorageGet,
        set_fn: HostFnStorageSet,
        delete_fn: HostFnStorageDelete,
    ) -> Self {
        Self {
            ctx_handle,
            module_name,
            get_fn,
            set_fn,
            delete_fn,
        }
    }

    pub fn module(&self) -> ScopedStorage<'_> {
        ScopedStorage {
            handle: self,
            scope: KSBHStorageScope::ModuleSession,
        }
    }

    pub fn shared(&self) -> ScopedStorage<'_> {
        ScopedStorage {
            handle: self,
            scope: KSBHStorageScope::SharedSession,
        }
    }

    pub fn global(&self) -> ScopedStorage<'_> {
        ScopedStorage {
            handle: self,
            scope: KSBHStorageScope::Global,
        }
    }
}

pub struct ScopedStorage<'a> {
    handle: &'a StorageHandle,
    scope: KSBHStorageScope,
}

impl ScopedStorage<'_> {
    pub fn get(&self, key: &str) -> Result<Option<Vec<u8>>, crate::ModuleError> {
        let key_bytes = KSBHBytes::from_slice(key.as_bytes());
        let mod_name = KSBHBytes::from_slice(self.handle.module_name.as_bytes());

        let mut buf: Vec<u8> = vec![0u8; 4096];
        let mut out = KSBHBytes {
            ptr: buf.as_mut_ptr(),
            len: buf.len(),
        };

        let result = unsafe {
            (self.handle.get_fn)(
                ksbh_modules_abi::types::KSBHHostCtxHandle {
                    inner: self.handle.ctx_handle,
                },
                self.scope,
                mod_name,
                key_bytes,
                &mut out,
            )
        };

        match result {
            KSBHHostFnReturn::Success => {
                unsafe {
                    buf.set_len(out.len);
                }
                Ok(Some(buf))
            }
            KSBHHostFnReturn::NotFound => Ok(None),
            KSBHHostFnReturn::HostFailure => {
                let needed = out.len;
                buf.resize(needed, 0);
                out = KSBHBytes {
                    ptr: buf.as_mut_ptr(),
                    len: buf.len(),
                };
                let mod_name = KSBHBytes::from_slice(self.handle.module_name.as_bytes());
                let key_bytes = KSBHBytes::from_slice(key.as_bytes());
                let r2 = unsafe {
                    (self.handle.get_fn)(
                        ksbh_modules_abi::types::KSBHHostCtxHandle {
                            inner: self.handle.ctx_handle,
                        },
                        self.scope,
                        mod_name,
                        key_bytes,
                        &mut out,
                    )
                };
                if r2 == KSBHHostFnReturn::Success {
                    unsafe {
                        buf.set_len(out.len);
                    }
                    Ok(Some(buf))
                } else {
                    Err(crate::ModuleError::host("failed to read storage"))
                }
            }
            _ => Err(crate::ModuleError::host("storage get failed")),
        }
    }

    pub fn set(&self, key: &str, value: &[u8], ttl: Option<u64>) -> Result<(), crate::ModuleError> {
        let key_bytes = KSBHBytes::from_slice(key.as_bytes());
        let val_bytes = KSBHBytes::from_slice(value);
        let mod_name = KSBHBytes::from_slice(self.handle.module_name.as_bytes());
        let ttl = ttl.unwrap_or(0);

        let result = unsafe {
            (self.handle.set_fn)(
                ksbh_modules_abi::types::KSBHHostCtxHandle {
                    inner: self.handle.ctx_handle,
                },
                self.scope,
                mod_name,
                key_bytes,
                val_bytes,
                ttl,
            )
        };

        match result {
            KSBHHostFnReturn::Success => Ok(()),
            _ => Err(crate::ModuleError::host("storage set failed")),
        }
    }

    pub fn delete(&self, key: &str) -> Result<(), crate::ModuleError> {
        let key_bytes = KSBHBytes::from_slice(key.as_bytes());
        let mod_name = KSBHBytes::from_slice(self.handle.module_name.as_bytes());

        let result = unsafe {
            (self.handle.delete_fn)(
                ksbh_modules_abi::types::KSBHHostCtxHandle {
                    inner: self.handle.ctx_handle,
                },
                self.scope,
                mod_name,
                key_bytes,
            )
        };

        match result {
            KSBHHostFnReturn::Success => Ok(()),
            _ => Err(crate::ModuleError::host("storage delete failed")),
        }
    }
}
