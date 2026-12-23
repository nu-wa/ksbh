use ::std::{collections::HashSet, sync::Arc};

use crate::{
    routing::{
        ConfiguredModule, HostMatch, MatchedRoute, ModuleChain, ModuleSelection, PathType, Route,
        RouteTable, RouteTarget, RouteTargetDefinition, ServiceTarget,
        modules::{ModuleDefinition, ModuleScope},
    },
    runtime::RuntimeSnapshot,
};

use super::{AcceptedSource, RuntimeStateError, RuntimeStateInner};

impl RuntimeStateInner {
    pub(super) fn build_snapshot(
        &self,
        previous: &RuntimeSnapshot,
    ) -> Result<RuntimeSnapshot, RuntimeStateError> {
        let global_modules = self.resolve_module_chain(&ModuleSelection::default());
        let mut all_modules: Vec<String> = self.module_definitions.keys().cloned().collect();
        all_modules.sort();
        let callback_modules = self.resolve_module_chain(&ModuleSelection {
            enabled: all_modules,
            disabled: Vec::new(),
        });
        let certificates = self.resolve_certificates()?;
        let mut new_service_targets: Vec<Arc<ServiceTarget>> = Vec::new();
        let mut route_entries: Vec<(HostMatch, Route)> = Vec::new();
        let mut fallback = None;
        let mut seen_routes: HashSet<(HostMatch, String, PathType)> = HashSet::new();
        let mut sources: Vec<(&crate::runtime::SourceId, &AcceptedSource)> =
            self.sources.iter().collect();

        sources.sort_by(|(left_id, left), (right_id, right)| {
            left.order
                .cmp(&right.order)
                .then_with(|| left_id.cmp(right_id))
        });

        for (id, source) in sources {
            for route in source.routes.iter() {
                if !seen_routes.insert((
                    route.host.clone(),
                    route.path.clone(),
                    route.path_type.clone(),
                )) {
                    tracing::warn!("duplicate route {:?}", route);
                    continue;
                }

                let target =
                    Self::resolve_route_target(&route.target, previous, &mut new_service_targets);

                let matched_route = Arc::new(MatchedRoute {
                    target,
                    module_chain: self.resolve_module_chain(&route.modules),
                    https_redirect: route.modules.builtin(crate::constants::KSBH_HTTPS_REDIRECT),
                    compression: route.modules.builtin(crate::constants::KSBH_COMPRESSION),
                });

                route_entries.push((
                    route.host.clone(),
                    Route {
                        matched_route,
                        path_type: route.path_type.clone(),
                        path: route.path.clone(),
                    },
                ));
            }

            if let Some(fb) = &source.fallback {
                if fallback.is_some() {
                    tracing::warn!(?id, "fallback ignored, one was already defined");
                    continue;
                }
                let target =
                    Self::resolve_route_target(&fb.target, previous, &mut new_service_targets);
                let matched_route = Arc::new(MatchedRoute {
                    target,
                    module_chain: self.resolve_module_chain(&fb.modules),
                    https_redirect: fb.modules.builtin(crate::constants::KSBH_HTTPS_REDIRECT),
                    compression: fb.modules.builtin(crate::constants::KSBH_COMPRESSION),
                });
                fallback = Some(matched_route);
            }
        }

        Ok(RuntimeSnapshot {
            routes: RouteTable::new(route_entries, fallback),
            modules: global_modules,
            callback_modules,
            service_targets: new_service_targets.into(),
            certificates,
        })
    }

    fn resolve_route_target(
        def: &RouteTargetDefinition,
        previous: &RuntimeSnapshot,
        new_service_targets: &mut Vec<Arc<ServiceTarget>>,
    ) -> RouteTarget {
        match def {
            RouteTargetDefinition::Static { list_directory } => RouteTarget::Static {
                list_directory: *list_directory,
            },
            RouteTargetDefinition::Service(def) => {
                if let Some(service) = new_service_targets
                    .iter()
                    .find(|e| e.matches_definition(def))
                {
                    return RouteTarget::Service(service.clone());
                }

                if let Some(service) = previous
                    .service_targets
                    .iter()
                    .find(|e| e.matches_definition(def))
                {
                    new_service_targets.push(service.clone());

                    return RouteTarget::Service(service.clone());
                }

                let service_target = Arc::new(ServiceTarget::new(def.clone()));

                new_service_targets.push(service_target.clone());

                RouteTarget::Service(service_target)
            }
        }
    }

    pub(super) fn resolve_module_chain(&self, selection: &ModuleSelection) -> ModuleChain {
        let mut modules = vec![];

        for def in self.module_definitions.values() {
            // A module that is both enabled and excluded runs.
            if selection.disabled.contains(&def.name)
                && !selection.enabled.contains(&def.name)
                && !def.enforced
            {
                continue;
            }

            if def.global || selection.enabled.contains(&def.name) {
                let component = match self.rejected_modules.contains(&def.name) {
                    true => None,
                    false => self.components.get(&def.mod_type).cloned(),
                };
                modules.push((def.clone(), component));
            }
        }

        // A name without a definition is a typo or a definition that was never valid. It stays in
        // the chain without a component, so the failure policy decides instead of the route
        // silently running without it.
        for name in selection.enabled.iter() {
            if self.module_definitions.contains_key(name)
                || name == crate::constants::KSBH_HTTPS_REDIRECT
                || name == crate::constants::KSBH_COMPRESSION
                || modules.iter().any(|(def, _)| def.name == *name)
            {
                continue;
            }

            tracing::warn!(
                module_name = name,
                "route uses a module that is not defined"
            );
            modules.push((
                ModuleDefinition {
                    name: name.clone(),
                    mod_type: String::new(),
                    weight: 0,
                    global: false,
                    enforced: false,
                    configuration: Vec::new(),
                    capabilities: Vec::new(),
                    failure_policy: None,
                },
                None,
            ));
        }

        // Global modules always run before route modules. Within a scope, higher weight first,
        // then the order of the route's module list, then name.
        modules.sort_by_cached_key(|(def, _)| {
            let position = selection.enabled.iter().position(|name| *name == def.name);
            (
                !def.global,
                ::std::cmp::Reverse(def.weight),
                position,
                def.name.clone(),
            )
        });

        ModuleChain::new(
            modules
                .into_iter()
                .map(|(def, component)| {
                    Arc::new(ConfiguredModule {
                        name: def.name.clone(),
                        mod_type: def.mod_type.clone(),
                        component,
                        configuration: def.configuration.clone().into(),
                        scope: match def.global {
                            true => ModuleScope::Global,
                            false => ModuleScope::Route,
                        },
                        failure_policy: def.failure_policy,
                        // A name without a definition has no component and is never called.
                        call_limit: self
                            .call_limits
                            .get(&def.name)
                            .cloned()
                            .unwrap_or_else(|| Arc::new(tokio::sync::Semaphore::new(1))),
                    })
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_both_enabled_and_excluded_runs() {
        let mut state = RuntimeStateInner::default();
        state.module_definitions.insert(
            "guard".to_string(),
            ModuleDefinition {
                name: "guard".to_string(),
                mod_type: "guard".to_string(),
                weight: 0,
                global: false,
                enforced: false,
                configuration: Vec::new(),
                capabilities: Vec::new(),
                failure_policy: None,
            },
        );
        let both = |name: &str| ModuleSelection {
            enabled: vec![name.to_string()],
            disabled: vec![name.to_string()],
        };

        assert_eq!(
            state.resolve_module_chain(&both("guard")).as_slice().len(),
            1
        );
        // Also when it has no definition, so the failure policy still applies.
        assert_eq!(
            state
                .resolve_module_chain(&both("missing"))
                .as_slice()
                .len(),
            1
        );
    }
}
