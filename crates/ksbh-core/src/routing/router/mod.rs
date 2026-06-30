#[cfg(test)]
pub mod tests;

use ksbh_types::{KsbhHashMap, KsbhHeapStr, KsbhMap};

#[derive(Debug, Clone)]
pub struct ModuleInnerConfig {
    pub spec: crate::KsbhArc<crate::modules::ModuleConfigurationSpec>,
    pub config_blob: crate::KsbhArc<crate::KsbhVec<u8>>,
}

#[derive(Debug, Clone, Default)]
pub struct IngressModuleConfig {
    pub modules: crate::KsbhVec<crate::KsbhArc<str>>,
    pub excluded_modules: crate::KsbhVec<crate::KsbhArc<str>>,
}

#[derive(Debug, Clone)]
pub struct RuntimeIngressSnapshot {
    pub ingress_name: KsbhHeapStr,
    pub host: KsbhHeapStr,
    pub attached_modules: crate::KsbhVec<KsbhHeapStr>,
    pub merged_modules: crate::KsbhVec<KsbhHeapStr>,
}

#[derive(Debug, Clone)]
pub struct RuntimeModuleSnapshot {
    pub name: KsbhHeapStr,
    pub module_type: KsbhHeapStr,
    pub global: bool,
    pub config_key_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct RuntimeStateSnapshot {
    pub ingresses: crate::KsbhVec<RuntimeIngressSnapshot>,
    pub modules: crate::KsbhVec<RuntimeModuleSnapshot>,
}

#[derive(Debug)]
pub struct Router {
    hosts: KsbhMap<ksbh_types::KsbhStr, crate::KsbhArc<Host>>,
    module_registry: KsbhMap<ksbh_types::KsbhStr, crate::KsbhArc<ModuleInnerConfig>>,
    global_module_registry: KsbhMap<ksbh_types::KsbhStr, crate::KsbhArc<ModuleInnerConfig>>,
    ingress_module_config: KsbhMap<crate::KsbhArc<str>, IngressModuleConfig>,
    /// Labels of the ksbh's own namespace, used to evaluate
    /// `ModuleConfiguration.namespace_selector` against.
    /// Stored under a single sentinel key (empty string) for interior
    /// mutability matching the existing `KsbhMap` pattern.
    ksbh_namespace_labels: KsbhMap<ksbh_types::KsbhStr, KsbhHashMap<ksbh_types::KsbhStr, ksbh_types::KsbhStr>>,
}

#[derive(Debug, Clone)]
struct HostEntry {
    ingress: crate::KsbhArc<super::ingress::Ingress>,
    paths: super::HostPaths,
}

#[derive(Debug, Clone)]
struct Contribution {
    paths: super::HostPaths,
    ingress: crate::KsbhArc<super::ingress::Ingress>,
}

#[derive(Debug)]
pub struct Host {
    merged_paths: super::HostPaths,
    contributions: KsbhMap<ksbh_types::KsbhStr, Contribution>,
    entries: crate::KsbhVec<HostEntry>,
}

impl Clone for Host {
    fn clone(&self) -> Self {
        Self {
            merged_paths: self.merged_paths.clone(),
            contributions: {
                let c = KsbhMap::new();
                for entry in self.contributions.iter() {
                    c.insert(entry.key().clone(), entry.value().clone());
                }
                c
            },
            entries: self.entries.clone(),
        }
    }
}

impl Router {
    fn compare_request_match_modules(
        a: &super::request_match::RequestMatchModule,
        b: &super::request_match::RequestMatchModule,
    ) -> ::std::cmp::Ordering {
        b.mod_spec
            .weight
            .cmp(&a.mod_spec.weight)
            .then_with(|| a.name.as_ref().cmp(b.name.as_ref()))
    }

    fn sort_request_match_modules(modules: &mut [super::request_match::RequestMatchModule]) {
        modules.sort_by(Self::compare_request_match_modules);
    }

    fn build_merged_ingress_modules(
        &self,
        ingress_name: &crate::KsbhArc<str>,
        module_config: &IngressModuleConfig,
        global_modules: &[super::request_match::RequestMatchModule],
        module_definitions: &KsbhHashMap<ksbh_types::KsbhStr, crate::KsbhArc<ModuleInnerConfig>>,
    ) -> crate::KsbhVec<super::request_match::RequestMatchModule> {
        let excluded = module_config.excluded_modules.clone();
        let route_module_names: crate::KsbhVec<&str> =
            module_config.modules.iter().map(|s| s.as_ref()).collect();

        let mut result: crate::KsbhVec<super::request_match::RequestMatchModule> = global_modules
            .iter()
            .filter(|m| {
                let name = m.name.as_ref();
                if excluded.iter().any(|e| &**e == name) {
                    if self
                        .global_module_registry
                        .get(&ksbh_types::KsbhStr::from(name))
                        .is_none()
                    {
                        tracing::warn!(
                            "Excluded module '{}' not found in global modules for ingress '{:?}'",
                            name,
                            ingress_name
                        );
                    }
                    false
                } else {
                    !route_module_names.iter().any(|n| *n == name)
                }
            })
            .cloned()
            .collect();

        let mut ingress_modules = Vec::new();

        for module_name in &module_config.modules {
            let key = ksbh_types::KsbhStr::from(&**module_name);

            if let Some(def) = module_definitions.get(&key) {
                ingress_modules.push(super::request_match::RequestMatchModule {
                    name: crate::KsbhArc::new(key.clone()),
                    mod_spec: def.spec.clone(),
                    config_blob: def.config_blob.clone(),
                });
            }
        }

        Self::sort_request_match_modules(&mut ingress_modules);
        result.extend(ingress_modules);

        result
    }

    /// Creates a new RouterRead/RouterWrite pair for concurrent access.
    pub fn create() -> (
        crate::KsbhArc<dyn crate::traits::RouterRead>,
        crate::KsbhArc<dyn crate::traits::RouterWrite>,
    ) {
        let shared_router: crate::KsbhArc<Router> = crate::KsbhArc::new(Router::default());

        let inner = shared_router.into_inner();
        let read: std::sync::Arc<dyn crate::traits::RouterRead> = inner.clone();
        let write: std::sync::Arc<dyn crate::traits::RouterWrite> = inner;
        (crate::KsbhArc::from(read), crate::KsbhArc::from(write))
    }

    fn find_route(
        &self,
        request: &ksbh_types::requests::http_request::HttpRequest,
    ) -> Option<super::request_match::RequestMatch> {
        let path = if request.query.path.len() > 1 && request.query.path.ends_with('/') {
            request.query.path.trim_end_matches('/')
        } else {
            request.query.path.as_ref()
        };
        let key = ksbh_types::KsbhStr::from(request.host.as_ref());

        self.hosts.get(&key).and_then(|guard| {
            let host = guard.value();
            for entry in host.contributions.iter() {
                if let Some(backend) = entry.value().paths.find(path) {
                    return Some(super::RequestMatch {
                        destination: backend.clone(),
                        modules: entry.value().ingress.merged_modules.clone(),
                        peer_options: entry.value().ingress.peer_options.clone(),
                    });
                }
            }
            None
        })
    }

    fn upsert_module(
        &self,
        name: &str,
        global: bool,
        config: crate::modules::ModuleConfigurationValues,
        spec: crate::modules::ModuleConfigurationSpec,
    ) {
        let key = ksbh_types::KsbhStr::from(name);
        let pairs: crate::KsbhVec<(&str, &str)> = config
            .iter()
            .map(|(k, v)| (k.as_ref(), v.as_ref()))
            .collect();
        let blob = ksbh_modules_abi::convert::encode_config_blob(&pairs);
        let inner = crate::KsbhArc::new(ModuleInnerConfig {
            spec: crate::KsbhArc::new(spec),
            config_blob: crate::KsbhArc::new(crate::KsbhVec::from(blob)),
        });

        if global {
            self.global_module_registry.insert(key, inner);
        } else {
            self.module_registry.insert(key, inner);
        }

        self.record_runtime_state_update("module", "upsert");
        self.reload_ingresses();
    }

    fn delete_module_config(&self, name: &str) {
        let key = ksbh_types::KsbhStr::from(name);

        self.module_registry.remove(&key);
        self.global_module_registry.remove(&key);

        self.record_runtime_state_update("module", "delete");
        self.reload_ingresses();
    }

    fn insert_ingress(
        &self,
        ingress_name: &str,
        namespace: &str,
        hosts: crate::KsbhVec<(crate::KsbhArc<str>, super::HostPaths)>,
        module_config: IngressModuleConfig,
        peer_options: Option<ksbh_types::providers::proxy::peer_options::PeerOptions>,
    ) {
        let ingress_name: crate::KsbhArc<str> =
            crate::KsbhArc::from(std::sync::Arc::from(ingress_name));
        let namespace: crate::KsbhArc<str> =
            crate::KsbhArc::from(std::sync::Arc::from(namespace));

        self.ingress_module_config
            .insert(ingress_name.clone(), module_config);

        let merged_modules = self.get_ingress_modules(&ingress_name);
        let ingress = crate::KsbhArc::new(super::ingress::Ingress {
            name: ingress_name.clone(),
            namespace: namespace.clone(),
            merged_modules,
            peer_options,
        });

        for (host_name, new_paths) in hosts {
            let host_key = ksbh_types::KsbhStr::from(&*host_name);

            let (merged_paths, entries) = self
                .hosts
                .get(&host_key)
                .map(|guard| {
                    let host = guard.value();
                    (host.merged_paths.clone(), host.entries.clone())
                })
                .unwrap_or_else(|| (super::HostPaths::default(), crate::KsbhVec::new()));

            let ingress_name_str = (&*ingress_name).to_string();

            let new_entry = HostEntry {
                ingress: ingress.clone(),
                paths: new_paths.clone(),
            };

            let mut new_entries: crate::KsbhVec<HostEntry> = entries
                .into_iter()
                .filter(|e| e.ingress.name != ingress_name)
                .collect();
            new_entries.push(new_entry);

            let contribution = Contribution {
                paths: new_paths,
                ingress: ingress.clone(),
            };

            let mut updated_merged = merged_paths;
            Self::merge_paths_into(
                &mut updated_merged,
                &contribution.paths,
                &ingress_name_str,
                &host_key,
            );

            let mut new_contributions: KsbhMap<ksbh_types::KsbhStr, Contribution> =
                KsbhMap::new();

            if let Some(existing) = self.hosts.get(&host_key) {
                for entry in existing.contributions.iter() {
                    if entry.key().as_ref() != ingress_name_str {
                        new_contributions.insert(entry.key().clone(), entry.value().clone());
                    }
                }
            }

            new_contributions.insert(
                ksbh_types::KsbhStr::from(&*ingress_name),
                contribution,
            );

            self.hosts.insert(
                host_key,
                crate::KsbhArc::new(Host {
                    merged_paths: updated_merged,
                    contributions: new_contributions,
                    entries: new_entries,
                }),
            );
        }

        self.record_runtime_state_update("ingress", "upsert");
        self.refresh_runtime_metrics();
    }

    fn merge_paths_into(
        merged: &mut super::HostPaths,
        new_paths: &super::HostPaths,
        ingress_name: &str,
        host_key: &ksbh_types::KsbhStr,
    ) {
        for (path, new_dest) in new_paths.exact.iter() {
            if let Some(existing_dest) = merged.exact.get(path) {
                if existing_dest != new_dest {
                    tracing::warn!(
                        ingress = ingress_name,
                        host = host_key.as_ref(),
                        path = path.as_ref(),
                        existing_backend = ?existing_dest,
                        new_backend = ?new_dest,
                        "conflicting exact path from ingress '{}' on host '{}', new ingress wins",
                        ingress_name,
                        host_key.as_ref()
                    );
                }
            }
            merged.exact.insert(path.clone(), new_dest.clone());
        }

        for (path, new_dest) in new_paths.prefix.iter().cloned() {
            merged.prefix.push((path.clone(), new_dest));
        }

        for (path, new_dest) in new_paths.implementation_specific.iter().cloned() {
            merged.implementation_specific.push((path.clone(), new_dest));
        }
    }

    fn delete_ingress(&self, ingress_name: &str) {
        let ingress_name_arc = crate::KsbhArc::from(std::sync::Arc::from(ingress_name));

        self.ingress_module_config.remove(&ingress_name_arc);

        let mut keys: crate::KsbhVec<ksbh_types::KsbhStr> = crate::KsbhVec::new();

        for entry in self.hosts.iter() {
            keys.push(entry.key().clone());
        }

        for key in keys {
            // Hold the read guard only for the iteration; iterate
            // host.contributions by reference to avoid KsbhMap::clone()
            // (KsbhMap's Clone impl panics). The guard is dropped at
            // the end of this scope so the self.hosts.insert/remove
            // below is not blocked by a borrow conflict.
            let (new_contributions, new_entries, new_merged) = {
                let Some(host_guard) = self.hosts.get(&key) else { continue };
                let host = host_guard.value();

                if !host.contributions.contains_key(&*ingress_name_arc) {
                    continue;
                }

                let entries = host.entries.clone();
                let new_entries: crate::KsbhVec<_> = entries
                    .into_iter()
                    .filter(|e| e.ingress.name != ingress_name_arc)
                    .collect();

                let mut new_contributions: KsbhMap<ksbh_types::KsbhStr, Contribution> =
                    KsbhMap::new();
                for entry in host.contributions.iter() {
                    if entry.key().as_ref() != &*ingress_name_arc {
                        new_contributions.insert(entry.key().clone(), entry.value().clone());
                    }
                }

                let mut new_merged = super::HostPaths::default();
                for c in new_contributions.iter() {
                    Self::merge_paths_into(
                        &mut new_merged,
                        &c.value().paths,
                        c.key().as_ref(),
                        &key,
                    );
                }

                (new_contributions, new_entries, new_merged)
            };
            // host_guard dropped here; safe to insert/remove.

            if new_contributions.is_empty() {
                self.hosts.remove(&key);
            } else {
                self.hosts.insert(
                    key,
                    crate::KsbhArc::new(Host {
                        merged_paths: new_merged,
                        contributions: new_contributions,
                        entries: new_entries,
                    }),
                );
            }
        }

        self.record_runtime_state_update("ingress", "delete");
        self.refresh_runtime_metrics();
    }

    fn get_ingress_modules(
        &self,
        ingress_name: &crate::KsbhArc<str>,
    ) -> super::request_match::RequestMatchModules {
        let module_config = self
            .ingress_module_config
            .get(ingress_name)
            .map(|guard| guard.value().clone())
            .unwrap_or_default();

        let global_modules = self.get_global_modules();
        let mut module_definitions: KsbhHashMap<
            ksbh_types::KsbhStr,
            crate::KsbhArc<ModuleInnerConfig>,
        > = KsbhHashMap::new();

        for entry in self.module_registry.iter() {
            module_definitions.insert(entry.key().clone(), entry.value().clone());
        }

        crate::KsbhArc::from(std::sync::Arc::from(
            self.build_merged_ingress_modules(
                ingress_name,
                &module_config,
                &global_modules,
                &module_definitions,
            )
            .into_inner(),
        ))
    }

    fn reload_ingresses(&self) {
        let global_modules = self.get_global_modules();

        let mut module_definitions: KsbhHashMap<
            ksbh_types::KsbhStr,
            crate::KsbhArc<ModuleInnerConfig>,
        > = KsbhHashMap::new();

        for entry in self.module_registry.iter() {
            module_definitions.insert(entry.key().clone(), entry.value().clone());
        }

        let mut ingress_configs: crate::KsbhVec<(crate::KsbhArc<str>, IngressModuleConfig)> =
            crate::KsbhVec::new();

        for entry in self.ingress_module_config.iter() {
            ingress_configs.push((entry.key().clone(), entry.value().clone()));
        }

        let mut ingress_modules: KsbhHashMap<
            crate::KsbhArc<str>,
            super::request_match::RequestMatchModules,
        > = KsbhHashMap::new();

        for (ingress_name, module_config) in ingress_configs {
            let list = self.build_merged_ingress_modules(
                &ingress_name,
                &module_config,
                &global_modules,
                &module_definitions,
            );

            ingress_modules.insert(
                ingress_name,
                crate::KsbhArc::from(std::sync::Arc::from(list.into_inner())),
            );
        }

        let mut host_keys: crate::KsbhVec<ksbh_types::KsbhStr> = crate::KsbhVec::new();

        for entry in self.hosts.iter() {
            host_keys.push(entry.key().clone());
        }

        for key in host_keys {
            // Hold the read guard only for the iteration; iterate
            // host.contributions by reference to avoid KsbhMap::clone()
            // (KsbhMap's Clone impl panics). The guard is dropped at
            // the end of this scope so the self.hosts.insert below is
            // not blocked by a borrow conflict.
            let (new_contributions, new_merged, new_entries) = {
                let Some(host_guard) = self.hosts.get(&key) else { continue };
                let host = host_guard.value();

                let mut new_contributions: KsbhMap<ksbh_types::KsbhStr, Contribution> =
                    KsbhMap::new();
                let mut new_merged = super::HostPaths::default();

                for entry in host.contributions.iter() {
                    let ingress_name_arc = entry.value().ingress.name.clone();
                    let contrib = entry.value();
                    let merged = ingress_modules
                        .get(&ingress_name_arc)
                        .cloned()
                        .unwrap_or_else(|| {
                            crate::KsbhArc::from(std::sync::Arc::from(
                                global_modules.clone().into_inner(),
                            ))
                        });

                    let updated_ingress = crate::KsbhArc::new(super::ingress::Ingress {
                        name: contrib.ingress.name.clone(),
                        namespace: contrib.ingress.namespace.clone(),
                        merged_modules: merged,
                        peer_options: contrib.ingress.peer_options.clone(),
                    });

                    let updated_contrib = Contribution {
                        paths: contrib.paths.clone(),
                        ingress: updated_ingress,
                    };

                    Self::merge_paths_into(
                        &mut new_merged,
                        &contrib.paths,
                        ingress_name_arc.as_ref(),
                        &key,
                    );

                    new_contributions.insert(ksbh_types::KsbhStr::from(&*ingress_name_arc), updated_contrib);
                }

                let entries = host.entries.clone();
                let new_entries: crate::KsbhVec<HostEntry> = entries
                    .into_iter()
                    .map(|entry| {
                        let merged = ingress_modules
                            .get(&entry.ingress.name)
                            .cloned()
                            .unwrap_or_else(|| {
                                crate::KsbhArc::from(std::sync::Arc::from(
                                    global_modules.clone().into_inner(),
                                ))
                            });

                        HostEntry {
                            ingress: crate::KsbhArc::new(super::ingress::Ingress {
                                name: entry.ingress.name.clone(),
                                namespace: entry.ingress.namespace.clone(),
                                merged_modules: merged,
                                peer_options: entry.ingress.peer_options.clone(),
                            }),
                            paths: entry.paths,
                        }
                    })
                    .collect();

                (new_contributions, new_merged, new_entries)
            };
            // host_guard dropped here; safe to insert.

            self.hosts.insert(
                key,
                crate::KsbhArc::new(Host {
                    merged_paths: new_merged,
                    contributions: new_contributions,
                    entries: new_entries,
                }),
            );
        }

        self.record_runtime_state_update("ingress", "reload");
        self.refresh_runtime_metrics();
    }

    fn labels_match_selector(
        labels: &KsbhHashMap<ksbh_types::KsbhStr, ksbh_types::KsbhStr>,
        selector: &k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector,
    ) -> bool {
        if let Some(match_labels) = &selector.match_labels {
            for (key, value) in match_labels {
                let key_str = key.as_str();
                let value_str = value.as_str();
                match labels.get(&ksbh_types::KsbhStr::from(key_str)) {
                    Some(v) if v.as_str() == value_str => {}
                    _ => return false,
                }
            }
        }

        if let Some(match_expressions) = &selector.match_expressions {
            for req in match_expressions {
                let key_str = req.key.as_str();
                let label_value = labels.get(&ksbh_types::KsbhStr::from(key_str));

                match req.operator.as_str() {
                    "In" => {
                        let values = req.values.as_ref();
                        let Some(values) = values else {
                            return false;
                        };
                        let Some(lv) = label_value else {
                            return false;
                        };
                        if !values.iter().any(|v| v.as_str() == lv.as_str()) {
                            return false;
                        }
                    }
                    "NotIn" => {
                        let values = req.values.as_ref();
                        let Some(values) = values else {
                            return false;
                        };
                        let Some(lv) = label_value else {
                            continue;
                        };
                        if values.iter().any(|v| v.as_str() == lv.as_str()) {
                            return false;
                        }
                    }
                    "Exists" => {
                        if label_value.is_none() {
                            return false;
                        }
                    }
                    "DoesNotExist" => {
                        if label_value.is_some() {
                            return false;
                        }
                    }
                    _ => {}
                }
            }
        }

        true
    }

    fn get_global_modules(
        &self,
    ) -> crate::KsbhVec<super::request_match::RequestMatchModule> {
        let mut result = crate::KsbhVec::new();

        for entry in self.global_module_registry.iter() {
            let inner = entry.value();
            if let Some(selector) = &inner.spec.namespace_selector {
                let labels = self
                    .ksbh_namespace_labels
                    .iter()
                    .next()
                    .map(|entry| entry.value().clone())
                    .unwrap_or_default();
                if !Self::labels_match_selector(&labels, selector) {
                    continue;
                }
            }
            result.push(super::request_match::RequestMatchModule {
                name: crate::KsbhArc::new(entry.key().clone()),
                mod_spec: inner.spec.clone(),
                config_blob: inner.config_blob.clone(),
            });
        }

        Self::sort_request_match_modules(&mut result);

        result
    }

    /// Replace the ksbh's own namespace labels, used to evaluate
    /// `ModuleConfiguration.namespace_selector` against. Triggers a full
    /// reload of ingresses so existing host contributions pick up the new
    /// global-module chain.
    pub fn update_ksbh_namespace_labels(
        &self,
        labels: KsbhHashMap<ksbh_types::KsbhStr, ksbh_types::KsbhStr>,
    ) {
        // Replace the entire map (snapshot, not merge — labels are absolute).
        self.ksbh_namespace_labels.clear();
        // Insert with sentinel key "".
        self.ksbh_namespace_labels.insert(
            ksbh_types::KsbhStr::from(""),
            labels,
        );
        // CRITICAL: re-merge global modules into all host contributions,
        // since Ingress::merged_modules is captured at insert_ingress time
        // and only refreshed by reload_ingresses. Without this, label
        // changes leave existing ingresses with stale global-module chains.
        self.reload_ingresses();
    }

    fn get_all_global_modules(&self) -> crate::KsbhVec<super::request_match::RequestMatchModule> {
        let mut result = crate::KsbhVec::new();
        for entry in self.global_module_registry.iter() {
            let inner = entry.value();
            result.push(super::request_match::RequestMatchModule {
                name: crate::KsbhArc::new(entry.key().clone()),
                mod_spec: inner.spec.clone(),
                config_blob: inner.config_blob.clone(),
            });
        }
        Self::sort_request_match_modules(&mut result);
        result
    }

    fn snapshot_runtime_state(&self) -> RuntimeStateSnapshot {
        let mut snapshot = RuntimeStateSnapshot::default();

        for entry in self.global_module_registry.iter() {
            let inner = entry.value();
            snapshot.modules.push(RuntimeModuleSnapshot {
                name: entry.key().to_string().into(),
                module_type: inner.spec.r#type.clone().into(),
                global: true,
                config_key_count: ksbh_modules_abi::convert::config_blob_entry_count(
                    &inner.config_blob,
                ),
            });
        }

        for entry in self.module_registry.iter() {
            let inner = entry.value();
            snapshot.modules.push(RuntimeModuleSnapshot {
                name: entry.key().to_string().into(),
                module_type: inner.spec.r#type.clone().into(),
                global: false,
                config_key_count: ksbh_modules_abi::convert::config_blob_entry_count(
                    &inner.config_blob,
                ),
            });
        }

        for entry in self.hosts.iter() {
            let host_name = entry.key().to_string();
            let host = entry.value();

            for entry_item in &host.entries {
                let ingress_name = entry_item.ingress.name.to_string();
                let ingress_config = self
                    .ingress_module_config
                    .get(&entry_item.ingress.name)
                    .map(|guard| guard.value().clone())
                    .unwrap_or_default();

                snapshot.ingresses.push(RuntimeIngressSnapshot {
                    ingress_name: ingress_name.into(),
                    host: host_name.clone().into(),
                    attached_modules: ingress_config
                        .modules
                        .iter()
                        .map(|name: &crate::KsbhArc<str>| name.to_string().into())
                        .collect(),
                    merged_modules: entry_item
                        .ingress
                        .merged_modules
                        .iter()
                        .map(|module| module.name.to_string().into())
                        .collect(),
                });
            }
        }

        snapshot
    }

    fn record_runtime_state_update(&self, kind: &str, action: &str) {
        crate::metrics::prom::RUNTIME_STATE_UPDATES_TOTAL
            .with_label_values(&[kind, action])
            .inc();
    }

    fn refresh_runtime_metrics(&self) {
        crate::metrics::runtime_state::observe_runtime_snapshot(&self.snapshot_runtime_state());
    }
}

impl Default for Router {
    fn default() -> Self {
        Self {
            hosts: KsbhMap::new(),
            module_registry: KsbhMap::new(),
            global_module_registry: KsbhMap::new(),
            ingress_module_config: KsbhMap::new(),
            ksbh_namespace_labels: KsbhMap::new(),
        }
    }
}

impl crate::traits::RouterRead for Router {
    fn find_route(
        &self,
        request: &ksbh_types::requests::http_request::HttpRequest,
    ) -> Option<super::request_match::RequestMatch> {
        self.find_route(request)
    }

    fn get_global_modules_configs(
        &self,
    ) -> crate::KsbhVec<super::request_match::RequestMatchModule> {
        self.get_all_global_modules()
    }

    fn snapshot_runtime_state(&self) -> RuntimeStateSnapshot {
        self.snapshot_runtime_state()
    }
}

impl crate::traits::RouterWrite for Router {
    fn upsert_module(
        &self,
        name: &str,
        global: bool,
        config: crate::modules::ModuleConfigurationValues,
        spec: crate::modules::ModuleConfigurationSpec,
    ) {
        self.upsert_module(name, global, config, spec);
    }

    fn delete_module_config(&self, name: &str) {
        self.delete_module_config(name);
    }

    fn insert_ingress(
        &self,
        ingress_name: &str,
        namespace: &str,
        hosts: crate::KsbhVec<(crate::KsbhArc<str>, super::HostPaths)>,
        module_config: IngressModuleConfig,
        peer_options: Option<ksbh_types::providers::proxy::peer_options::PeerOptions>,
    ) {
        self.insert_ingress(ingress_name, namespace, hosts, module_config, peer_options);
    }

    fn delete_ingress(&self, ingress_name: &str) {
        self.delete_ingress(ingress_name);
    }

    fn reload_ingresses(&self) {
        self.reload_ingresses();
    }

    fn update_ksbh_namespace_labels(
        &self,
        labels: KsbhHashMap<ksbh_types::KsbhStr, ksbh_types::KsbhStr>,
    ) {
        self.update_ksbh_namespace_labels(labels);
    }
}
