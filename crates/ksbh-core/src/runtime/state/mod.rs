use ::std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use tokio::sync::{Mutex, Semaphore};

use arc_swap::ArcSwap;

use crate::{
    certs::{Certificate, CertificateError, CertificateId},
    modules::wasm::{CompiledModule, ModuleRuntime, ModuleRuntimeError},
    routing::{
        HostMatch, ModuleDefinition, PathType, RouteConditions, RouteDefinition, RoutingError,
    },
};

use super::{FallbackDefinition, RuntimeUpdate, SourceDefinition, SourceId};

mod apply;
mod build;
mod certificates;

#[derive(Debug, thiserror::Error)]
pub enum RuntimeStateError {
    #[error("routing error {0}")]
    Routing(#[from] RoutingError),
    #[error("certificate error {0}")]
    Certificate(#[from] CertificateError),
    #[error("module runtime error {0}")]
    ModuleRuntime(#[from] ModuleRuntimeError),
}

pub struct RuntimeState {
    inner: Mutex<RuntimeStateInner>,
    module_runtime: Arc<ModuleRuntime>,
    snapshots: Arc<ArcSwap<crate::runtime::RuntimeSnapshot>>,
}

#[derive(Default, Clone)]
struct RuntimeStateInner {
    sources: HashMap<SourceId, AcceptedSource>,
    certificate_definitions: HashMap<CertificateId, AcceptedCertificateDefinition>,
    certificates: HashMap<CertificateId, Arc<Certificate>>,
    module_definitions: HashMap<String, ModuleDefinition>,
    components: HashMap<String, Arc<CompiledModule>>,
    /// Modules whose definition failed validation and that had no valid one to keep. They stay
    /// in their chains without a component, so their failure policy applies.
    rejected_modules: HashSet<String>,
    /// One per module name, kept across snapshots so a reload does not reset it.
    call_limits: HashMap<String, Arc<Semaphore>>,
}

#[derive(Clone)]
struct AcceptedSource {
    order: u64,
    routes: Vec<RouteDefinition>,
    fallback: Option<FallbackDefinition>,
}

#[derive(Clone)]
struct AcceptedCertificateDefinition {
    source_order: u64,
    hosts: Vec<HostMatch>,
}

impl RuntimeState {
    pub fn new(module_runtime: Arc<ModuleRuntime>) -> Self {
        Self {
            inner: Mutex::new(RuntimeStateInner::default()),
            module_runtime,
            snapshots: Arc::new(ArcSwap::new(Arc::new(
                crate::runtime::RuntimeSnapshot::default(),
            ))),
        }
    }

    pub fn snapshots(&self) -> Arc<ArcSwap<crate::runtime::RuntimeSnapshot>> {
        Arc::clone(&self.snapshots)
    }

    pub async fn apply(&self, updates: Vec<RuntimeUpdate>) -> Result<(), RuntimeStateError> {
        let mut replaced_module_names = Vec::new();
        let mut replaced_component_types = Vec::new();
        let mut replaced_source_ids = HashSet::new();

        for update in &updates {
            match update {
                RuntimeUpdate::ReplaceSource(source) => {
                    replaced_source_ids.insert(source.id.clone());
                }
                RuntimeUpdate::ReplaceModule(definition) => {
                    replaced_module_names.push(definition.name.clone());
                }
                RuntimeUpdate::ReplaceComponent(component) => {
                    replaced_component_types.push(component.metadata.mod_type.clone());
                }
                _ => {}
            }
        }

        let mut inner = self.inner.lock().await;
        let mut candidate = inner.clone();

        candidate.apply_updates(updates)?;
        candidate.validate_replaced_source_routes(&replaced_source_ids)?;

        let changed: Vec<ModuleDefinition> = candidate
            .module_definitions
            .values()
            .filter(|definition| {
                replaced_module_names.contains(&definition.name)
                    || replaced_component_types.contains(&definition.mod_type)
            })
            .cloned()
            .collect();

        for definition in changed {
            let name = definition.name;
            let Some(component) = candidate.components.get(&definition.mod_type) else {
                candidate.rejected_modules.remove(&name);
                // Logged here, once per change, and not by every route that uses the module. An
                // empty type is a module its provider already reported.
                if !definition.mod_type.is_empty() {
                    tracing::warn!(module = name, mod_type = %definition.mod_type, "module type is not loaded, the module is unavailable");
                }
                continue;
            };

            let Err(error) = self
                .module_runtime
                .validate_configuration(
                    component,
                    &definition.configuration,
                    &definition.capabilities,
                )
                .await
            else {
                candidate.rejected_modules.remove(&name);
                continue;
            };

            // A new build of a component that breaks a working module is refused as a whole.
            if !replaced_module_names.contains(&name)
                && inner.components.contains_key(&definition.mod_type)
                && !inner.rejected_modules.contains(&name)
            {
                return Err(error.into());
            }

            if let Some(previous) = inner.module_definitions.get(&name)
                && let Some(component) = candidate.components.get(&previous.mod_type)
                && self
                    .module_runtime
                    .validate_configuration(
                        component,
                        &previous.configuration,
                        &previous.capabilities,
                    )
                    .await
                    .is_ok()
            {
                tracing::error!(module = name, %error, "invalid module configuration, keeping the previous one");
                candidate.rejected_modules.remove(&name);
                candidate.module_definitions.insert(name, previous.clone());
            } else {
                tracing::error!(module = name, %error, "invalid module configuration, the module is unavailable");
                candidate.rejected_modules.insert(name);
            }
        }
        candidate
            .rejected_modules
            .retain(|name| candidate.module_definitions.contains_key(name));

        // A quarter of the instance slots, so the rest stay available to other modules.
        let calls_per_module =
            (self.module_runtime.config.wasm.pooling.max_instances.get() as usize / 4).max(1);
        candidate
            .call_limits
            .retain(|name, _| candidate.module_definitions.contains_key(name));
        for name in candidate.module_definitions.keys() {
            candidate
                .call_limits
                .entry(name.clone())
                .or_insert_with(|| Arc::new(Semaphore::new(calls_per_module)));
        }

        let previous = self.snapshots.load_full();
        let next_snapshot = candidate.build_snapshot(&previous)?;

        *inner = candidate;
        self.snapshots.store(Arc::new(next_snapshot));

        Ok(())
    }
}

impl TryFrom<SourceDefinition> for AcceptedSource {
    type Error = RoutingError;

    fn try_from(value: SourceDefinition) -> Result<Self, Self::Error> {
        let mut routes: HashSet<(HostMatch, String, PathType, RouteConditions)> = HashSet::new();
        let mut route_definitions = Vec::new();

        for raw_route in value.routes {
            let route = raw_route.normalize()?;

            let id = (
                route.host.clone(),
                route.path.clone(),
                route.path_type.clone(),
                route.conditions.clone(),
            );

            if !routes.insert(id) {
                return Err(RoutingError::RouteConflict(Box::new(route)));
            }

            route_definitions.push(route);
        }

        let fallback = match value.fallback {
            Some(mut f) => {
                f.target = f.target.normalize()?;

                Some(f)
            }
            None => None,
        };

        Ok(AcceptedSource {
            order: value.order,
            routes: route_definitions,
            fallback,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::{ModuleSelection, RouteScheme, RouteTargetDefinition};

    fn source(conditions: [RouteConditions; 2]) -> SourceDefinition {
        let routes = conditions
            .into_iter()
            .map(|conditions| RouteDefinition {
                host: HostMatch::Exact("a.example.com".to_string()),
                path: "/".to_string(),
                path_type: PathType::Prefix,
                scheme: RouteScheme::Any,
                conditions,
                target: RouteTargetDefinition::Static {
                    list_directory: None,
                },
                modules: ModuleSelection::default(),
                filters: crate::routing::RouteFilters::default(),
            })
            .collect();

        SourceDefinition {
            id: SourceId::new("test".to_string()),
            order: 0,
            routes,
            fallback: None,
        }
    }

    #[test]
    fn routes_on_one_path_conflict_only_with_the_same_conditions() {
        let by_query = RouteConditions {
            query: vec![("variant".to_string(), "b".to_string())],
            ..Default::default()
        };

        assert!(
            AcceptedSource::try_from(source([by_query, RouteConditions::default()]))
                .ok()
                .is_some()
        );
        assert!(
            AcceptedSource::try_from(source([
                RouteConditions::default(),
                RouteConditions::default()
            ]))
            .is_err()
        );
    }
}
