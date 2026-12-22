//! Allows or denies clients by address, from network lists kept in files next to ksbh.
//!
//! A list is a text file with one network per line (`10.0.0.0/8`, `2001:db8::/32` or a bare
//! address), optionally followed by a label. Blank lines and lines starting with `#` are ignored.
//! The operator edits the files, ksbh notices the change and reloads them.
//!
//! Configuration:
//! - `deny`: file name of a list. A client in it gets a 403.
//! - `allow`: file name of a list. When set, a client that is not in it gets a 403.
//! - `on_error`: `open` or `closed`. What to do when a list cannot be read, for example because
//!   the file is missing. Required, so the choice is always deliberate.
//!
//! At least one of `deny` and `allow` is required. `deny` wins over `allow`.

use ksbh_modules_sdk::{
    Call, Module, ModuleConfig, ModuleError, ModuleMetadata, Outcome, config_value,
    continue_request, data, log_warn, module_metadata, request_call, respond_text,
};

pub struct IpFilter;

impl Module for IpFilter {
    fn metadata() -> ModuleMetadata {
        module_metadata! {
            mod_type: "ip-filter",
            events: [BeforeRouting],
            capabilities: [Files, Logging],
            reads: [],
        }
    }

    fn validate_config(configuration: &[ModuleConfig]) -> Result<(), ModuleError> {
        if config_value(configuration, "deny").is_none()
            && config_value(configuration, "allow").is_none()
        {
            return Err(ModuleError::InvalidConfiguration(
                "set `deny`, `allow` or both".into(),
            ));
        }

        if !matches!(
            config_value(configuration, "on_error"),
            Some("open" | "closed")
        ) {
            return Err(ModuleError::InvalidConfiguration(
                "on_error must be `open` or `closed`".into(),
            ));
        }

        Ok(())
    }

    fn handle(call: Call) -> Result<Outcome, ModuleError> {
        let call = request_call(&call);
        let address = &call.request.client_ip;
        let closed = config_value(&call.configuration, "on_error") != Some("open");

        let listed = |key: &str| -> Result<bool, ()> {
            let Some(file) = config_value(&call.configuration, key) else {
                return Ok(false);
            };
            match data::match_ip(file, address) {
                Ok(found) => Ok(found.is_some()),
                Err(error) => {
                    log_warn!("ip-filter: cannot use {file}: {error:?}");
                    Err(())
                }
            }
        };

        let denied = listed("deny");
        let allowed = listed("allow");
        let has_allow = config_value(&call.configuration, "allow").is_some();

        Ok(match (denied, allowed) {
            (Ok(true), _) => respond_text(403, "forbidden"),
            (Ok(false), Ok(true)) => continue_request(),
            (Ok(false), Ok(false)) if !has_allow => continue_request(),
            (Ok(false), Ok(false)) => respond_text(403, "forbidden"),
            _ if closed => respond_text(403, "forbidden"),
            _ => continue_request(),
        })
    }
}

ksbh_modules_sdk::export_module!(IpFilter);
