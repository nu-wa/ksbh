//! Rate limiting on the client counters KSBH records.
//!
//! A client with a session is limited by what its session does, so people who share an address do
//! not use up each other's budget, and by a higher limit on its address, so collecting cookies
//! does not buy more requests. A client without a session is limited by its address. The network
//! limit always applies, which catches traffic spread over many addresses.
//!
//! Limits are compared to request counts with a 10 second half-life: `limit: 300` allows a burst
//! of 300 requests, or about 20 requests per second sustained.
//!
//! Configuration: `limit` (default 300), `address_limit` (default 1000, or `limit` if that
//! is higher) and `network_limit` (default 3000).

use ksbh_modules_sdk::{
    Call, Header, Module, ModuleConfig, ModuleError, ModuleMetadata, Outcome, Response, client,
    config_value, continue_request, module_metadata, request_call,
};

pub struct RateLimit;

impl Module for RateLimit {
    fn metadata() -> ModuleMetadata {
        module_metadata! {
            mod_type: "rate-limit",
            events: [BeforeRouting],
            capabilities: [Client, Logging],
            reads: [],
        }
    }

    fn validate_config(configuration: &[ModuleConfig]) -> Result<(), ModuleError> {
        for name in ["limit", "address_limit", "network_limit"] {
            if let Some(value) = config_value(configuration, name)
                && !value.parse::<u32>().is_ok_and(|limit| limit > 0)
            {
                return Err(ModuleError::InvalidConfiguration(format!(
                    "{name} must be a whole number above 0"
                )));
            }
        }

        Ok(())
    }

    fn handle(call: Call) -> Result<Outcome, ModuleError> {
        let call = request_call(&call);
        let setting = |name: &str, default: u32| {
            let value =
                config_value(&call.configuration, name).and_then(|value| value.parse::<u32>().ok());
            f64::from(value.unwrap_or(default))
        };

        let session = client::get(client::Scope::Session);
        let address = client::get(client::Scope::Address);
        let network = client::get(client::Scope::Network);
        let address_limit = match session {
            Some(_) => match config_value(&call.configuration, "address_limit") {
                Some(_) => setting("address_limit", 1000),
                None => setting("limit", 300).max(1000.0),
            },
            None => setting("limit", 300),
        };
        let checks = [
            (session, setting("limit", 300)),
            (address, address_limit),
            (network, setting("network_limit", 3000)),
        ];

        let mut wait_seconds = 0u32;
        for (info, limit) in checks {
            let Some(info) = info else {
                continue;
            };
            // The count halves every 10 seconds, so this is how long until it is under the limit.
            let mut count = info.recent.requests;
            let mut wait = 0u32;
            while count > limit {
                count /= 2.0;
                wait += 10;
            }
            wait_seconds = wait_seconds.max(wait);
        }

        if wait_seconds == 0 {
            return Ok(continue_request());
        }

        Ok(Outcome::Respond(Response {
            status: 429,
            headers: vec![Header {
                name: "retry-after".to_string(),
                value: wait_seconds.to_string().into_bytes(),
            }],
            body: Vec::new(),
        }))
    }
}

ksbh_modules_sdk::export_module!(RateLimit);
