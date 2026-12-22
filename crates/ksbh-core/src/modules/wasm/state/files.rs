//! The `files` and `data` interfaces modules import.

use ksbh_modules_runtime::{
    ksbh::module::{
        data as wit_data, files as wit_files, files_write as wit_files_write,
        types::FileError as WitFileError,
    },
    prelude::Capability,
};

use crate::modules::wasm::files::FileError;

use super::ModuleStoreState;

impl From<FileError> for WitFileError {
    fn from(error: FileError) -> Self {
        match error {
            FileError::NotFound => Self::NotFound,
            FileError::TooLarge => Self::TooLarge,
            FileError::InvalidName => Self::InvalidName,
            FileError::InvalidFormat => Self::InvalidFormat,
            FileError::Full => Self::Full,
            FileError::HostFailure => Self::HostFailure,
        }
    }
}

impl wit_files::Host for ModuleStoreState {
    async fn read(&mut self, name: String) -> wasmtime::Result<Result<Vec<u8>, WitFileError>> {
        let module = self
            .require_call(&[Capability::Files])?
            .configured_module_name
            .clone();
        let read = self.files.read(&module, &name).await;
        Ok(read.map(|bytes| bytes.to_vec()).map_err(Into::into))
    }

    async fn names(&mut self) -> wasmtime::Result<Result<Vec<String>, WitFileError>> {
        let module = self
            .require_call(&[Capability::Files])?
            .configured_module_name
            .clone();
        Ok(self.files.list(&module).await.map_err(Into::into))
    }
}

impl wit_data::Host for ModuleStoreState {
    async fn match_ip(
        &mut self,
        file: String,
        address: String,
    ) -> wasmtime::Result<Result<Option<String>, WitFileError>> {
        let module = self
            .require_call(&[Capability::Files])?
            .configured_module_name
            .clone();
        let Ok(address) = address.parse() else {
            return Ok(Err(WitFileError::InvalidFormat));
        };
        let found = self.files.match_ip(&module, &file, address).await;
        Ok(found.map_err(Into::into))
    }

    async fn get(
        &mut self,
        file: String,
        key: String,
    ) -> wasmtime::Result<Result<Option<String>, WitFileError>> {
        let module = self
            .require_call(&[Capability::Files])?
            .configured_module_name
            .clone();
        Ok(self
            .files
            .get(&module, &file, &key)
            .await
            .map_err(Into::into))
    }
}

impl wit_files_write::Host for ModuleStoreState {
    async fn write(
        &mut self,
        name: String,
        bytes: Vec<u8>,
    ) -> wasmtime::Result<Result<(), WitFileError>> {
        let module = self
            .require_call(&[Capability::FilesWrite])?
            .configured_module_name
            .clone();
        Ok(self
            .files
            .write(&module, &name, bytes)
            .await
            .map_err(Into::into))
    }

    async fn delete(&mut self, name: String) -> wasmtime::Result<Result<(), WitFileError>> {
        let module = self
            .require_call(&[Capability::FilesWrite])?
            .configured_module_name
            .clone();
        Ok(self.files.delete(&module, &name).await.map_err(Into::into))
    }
}
