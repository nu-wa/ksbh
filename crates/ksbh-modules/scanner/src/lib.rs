//! Blocks clients that probe for paths which do not exist.
//!
//! Adapted from threshold random walk scan detection (Jung et al., IEEE S&P 2004). Each different
//! path a client gets a 404 for is evidence that it is scanning, and each successful response is
//! evidence that it is not. The weights are the log-likelihood ratios for "scanners miss half the
//! time, people miss one time in twenty".
//!
//! A session is judged by what the session does, a client without one by its address. The address
//! is also judged at five times the threshold, so spreading a scan over many sessions does not
//! help. Counters have a 10 minute half-life, so a block lifts by itself.
//!
//! A request whose headers contradict its `User-Agent` (claims to be Chrome over HTTPS but sends no
//! `Sec-Fetch-Site`) is judged at half the threshold. Headers alone never block anyone.
//!
//! Configuration: `threshold` (default 14, about 7 missing paths with no successful requests).

use ksbh_modules_sdk::{
    Call, Module, ModuleConfig, ModuleError, ModuleMetadata, Outcome, Scheme, client, config_value,
    continue_request, header, module_metadata, request_call, respond,
};

const MISS_WEIGHT: f64 = 2.30;
const SUCCESS_WEIGHT: f64 = 0.64;
const DEFAULT_THRESHOLD: u32 = 14;
const ADDRESS_MULTIPLIER: f64 = 5.0;

pub struct Scanner;

impl Module for Scanner {
    fn metadata() -> ModuleMetadata {
        module_metadata! {
            mod_type: "scanner",
            events: [BeforeRouting],
            capabilities: [Client, Logging],
            reads: [Headers],
        }
    }

    fn validate_config(configuration: &[ModuleConfig]) -> Result<(), ModuleError> {
        if let Some(value) = config_value(configuration, "threshold")
            && !value.parse::<u32>().is_ok_and(|threshold| threshold > 0)
        {
            return Err(ModuleError::InvalidConfiguration(
                "threshold must be a whole number above 0".into(),
            ));
        }

        Ok(())
    }

    fn handle(call: Call) -> Result<Outcome, ModuleError> {
        let call = request_call(&call);
        let request = &call.request;

        let configured = config_value(&call.configuration, "threshold")
            .and_then(|value| value.parse::<u32>().ok());
        let mut threshold = f64::from(configured.unwrap_or(DEFAULT_THRESHOLD));
        let claims_chrome = header(request, "user-agent")
            .and_then(|value| ::core::str::from_utf8(value).ok())
            .is_some_and(|value| value.contains("Chrome/"));
        if claims_chrome
            && matches!(request.scheme, Scheme::Https)
            && header(request, "sec-fetch-site").is_none()
        {
            threshold /= 2.0;
        }

        let address = client::get(client::Scope::Address);
        let session = client::get(client::Scope::Session);
        let score = |info: &client::Info| {
            // Successes offset misses, but cannot be stored up to probe freely later.
            MISS_WEIGHT * info.history.missing_paths
                - (SUCCESS_WEIGHT * info.history.success).min(threshold)
        };

        let own = session.as_ref().or(address.as_ref()).map_or(0.0, score);
        let shared = address.as_ref().map_or(0.0, score);
        if own > threshold || shared > threshold * ADDRESS_MULTIPLIER {
            return Ok(respond!(403));
        }

        Ok(continue_request())
    }
}

ksbh_modules_sdk::export_module!(Scanner);
