use ksbh_modules_runtime::{
    ksbh::module::{log as wit_log, types as wit_types},
    prelude::Capability,
};

use super::state::ModuleStoreState;

const MAX_LOG_MESSAGE_BYTES: usize = 4096;

impl wit_log::Host for ModuleStoreState {
    async fn log(&mut self, level: wit_types::LogLevel, message: String) -> wasmtime::Result<()> {
        let call = self.require_call(&[Capability::Logging])?;
        let module = call.configured_module_name.as_str();

        let mut end = message.len().min(MAX_LOG_MESSAGE_BYTES);
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        #[expect(
            clippy::string_slice,
            reason = "end was moved back to a char boundary above"
        )]
        let message = &message[..end];

        match level {
            wit_types::LogLevel::Error => tracing::error!(module, "{message}"),
            wit_types::LogLevel::Warn => tracing::warn!(module, "{message}"),
            wit_types::LogLevel::Info => tracing::info!(module, "{message}"),
            wit_types::LogLevel::Debug => tracing::debug!(module, "{message}"),
        }

        Ok(())
    }
}
