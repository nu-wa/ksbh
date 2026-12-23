//! robots.txt serving module.
//!
//! Serves the `content` configuration value for `GET /robots.txt`.
//! Every other request continues unchanged.

use ksbh_modules_sdk::{
    Call, Method, Module, ModuleConfig, ModuleError, ModuleMetadata, Outcome, config_value,
    continue_request, module_metadata, request_call, respond,
};

pub struct RobotsTxt;

impl Module for RobotsTxt {
    fn metadata() -> ModuleMetadata {
        module_metadata! {
            mod_type: "robots-dot-txt",
            events: [BeforeRouting],
            capabilities: [Logging],
            reads: [],
        }
    }

    fn validate_config(_configuration: &[ModuleConfig]) -> Result<(), ModuleError> {
        Ok(())
    }

    fn handle(call: Call) -> Result<Outcome, ModuleError> {
        let call = request_call(&call);
        let path = call
            .request
            .path_and_query
            .split('?')
            .next()
            .unwrap_or_default();

        let is_get = matches!(call.request.method, Method::Get);

        match config_value(&call.configuration, "content") {
            Some(content) if should_serve(is_get, path) => Ok(respond!(200, text: content)),
            _ => Ok(continue_request()),
        }
    }
}

/// Returns true only for a GET request to `/robots.txt`.
pub fn should_serve(is_get: bool, path: &str) -> bool {
    is_get && path == "/robots.txt"
}

ksbh_modules_sdk::export_module!(RobotsTxt);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_robots_txt_for_get() {
        assert!(should_serve(true, "/robots.txt"));
    }

    #[test]
    fn does_not_serve_for_post() {
        assert!(!should_serve(false, "/robots.txt"));
    }

    #[test]
    fn does_not_serve_for_wrong_path() {
        assert!(!should_serve(true, "/other.txt"));
    }
}
