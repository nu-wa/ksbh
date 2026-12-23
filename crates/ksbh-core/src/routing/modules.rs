use ::std::sync::Arc;

use ksbh_modules_runtime::prelude::{Capability, ModuleConfig};

use crate::{configuration::ModuleFailurePolicy, modules::wasm::CompiledModule};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleScope {
    Global,
    Route,
}

#[derive(Debug, Clone, Default)]
pub struct ModuleChain {
    modules: Arc<[Arc<ConfiguredModule>]>,
}

#[derive(Default, Debug, Clone)]
pub struct ModuleSelection {
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
}

impl ModuleSelection {
    /// What this selection says about the built-in feature `name` (`https-redirect`,
    /// `compression`): `Some(true)` when the route enables it, `Some(false)` when it excludes it,
    /// `None` when it says nothing. Enabling wins over excluding, as it does for modules.
    pub fn builtin(&self, name: &str) -> Option<bool> {
        if self.enabled.iter().any(|enabled| enabled == name) {
            Some(true)
        } else if self.disabled.iter().any(|disabled| disabled == name) {
            Some(false)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModuleDefinition {
    pub name: String,
    pub mod_type: String,
    pub weight: i32,
    pub global: bool,
    /// Always global, and not removed by a route's exclusions.
    pub enforced: bool,
    pub configuration: Vec<ModuleConfig>,
    pub capabilities: Vec<Capability>,
    /// Overrides the operator's default failure policy for this module only.
    pub failure_policy: Option<ModuleFailurePolicy>,
}

#[derive(Debug, Clone)]
pub struct ConfiguredModule {
    pub name: String,
    pub mod_type: String,
    /// `None` while the module's component is not loaded. The failure policy then decides
    /// whether a request is rejected or continues without the module.
    pub component: Option<Arc<CompiledModule>>,
    pub configuration: Arc<[ModuleConfig]>,
    pub scope: ModuleScope,
    pub failure_policy: Option<ModuleFailurePolicy>,
    /// How many calls to this module may be in flight. Shared by every route that uses it, so one
    /// module that hangs cannot take all the instance slots.
    pub call_limit: Arc<tokio::sync::Semaphore>,
}

impl ModuleChain {
    pub fn new(modules: Vec<Arc<ConfiguredModule>>) -> Self {
        Self {
            modules: modules.into(),
        }
    }

    pub fn as_slice(&self) -> &[Arc<ConfiguredModule>] {
        &self.modules
    }
}

pub fn parse_capabilities(values: &[String]) -> Result<Vec<Capability>, String> {
    let mut capabilities = Vec::new();

    for value in values {
        let capability = match value.to_ascii_lowercase().as_str() {
            "secure-random" => Capability::SecureRandom,
            "outbound-http" => Capability::OutboundHttp,
            "request-body" => Capability::RequestBody,
            "storage" => Capability::Storage,
            "clock" => Capability::Clock,
            "logging" => Capability::Logging,
            "client" => Capability::Client,
            "files" => Capability::Files,
            "files-write" => Capability::FilesWrite,
            "database" => Capability::Database,
            "database-write" => Capability::DatabaseWrite,
            _ => return Err(value.clone()),
        };

        if !capabilities.contains(&capability) {
            capabilities.push(capability);
        }
    }

    Ok(capabilities)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection(enabled: &[&str], disabled: &[&str]) -> ModuleSelection {
        let names = |list: &[&str]| list.iter().map(ToString::to_string).collect();
        ModuleSelection {
            enabled: names(enabled),
            disabled: names(disabled),
        }
    }

    #[test]
    fn a_route_that_does_not_name_the_redirect_has_no_opinion() {
        assert_eq!(
            selection(&["limit"], &["scan"]).builtin("https-redirect"),
            None
        );
    }

    #[test]
    fn built_in_features_are_told_apart_by_name() {
        let both = selection(&["compression"], &["https-redirect"]);
        assert_eq!(both.builtin("compression"), Some(true));
        assert_eq!(both.builtin("https-redirect"), Some(false));
    }

    #[test]
    fn a_route_can_enable_or_exclude_the_redirect() {
        assert_eq!(
            selection(&["https-redirect"], &[]).builtin("https-redirect"),
            Some(true)
        );
        assert_eq!(
            selection(&[], &["https-redirect"]).builtin("https-redirect"),
            Some(false)
        );
    }

    #[test]
    fn enabling_the_redirect_wins_over_excluding_it() {
        let both = selection(&["https-redirect"], &["https-redirect"]);
        assert_eq!(both.builtin("https-redirect"), Some(true));
    }
}
