use ::std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use tokio::sync::Mutex;

use arc_swap::ArcSwap;

use ksbh_modules_runtime::CompiledModule;

use crate::{
    certs::{
        Certificate, CertificateDefinition, CertificateError, CertificateId, CertificateMaterial,
        Certificates,
    },
    routing::{
        ConfiguredModule, HostMatch, MatchedRoute, ModuleChain, ModuleDefinition, ModuleSelection,
        PathType, Route, RouteDefinition, RouteTable, RouteTarget, RouteTargetDefinition,
        RoutingError, ServiceTarget,
    },
};

use super::{FallbackDefinition, RuntimeSnapshot, RuntimeUpdate, SourceDefinition, SourceId};

#[derive(Debug, thiserror::Error)]
pub enum RuntimeStateError {
    #[error("routing error {0}")]
    Routing(#[from] RoutingError),
    #[error("certificate error {0}")]
    Certificate(#[from] CertificateError),
}

pub struct RuntimeState {
    inner: Mutex<RuntimeStateInner>,
    snapshots: Arc<ArcSwap<RuntimeSnapshot>>,
}

#[derive(Default, Clone)]
struct RuntimeStateInner {
    sources: HashMap<SourceId, AcceptedSource>,
    certificate_definitions: HashMap<CertificateId, AcceptedCertificateDefinition>,
    certificates: HashMap<CertificateId, Arc<Certificate>>,
    module_definitions: HashMap<String, ModuleDefinition>,
    components: HashMap<String, Arc<CompiledModule>>,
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
    material: CertificateMaterial,
}

impl RuntimeState {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(RuntimeStateInner::default()),
            snapshots: Arc::new(ArcSwap::new(Arc::new(RuntimeSnapshot::default()))),
        }
    }

    pub fn snapshots(&self) -> Arc<ArcSwap<RuntimeSnapshot>> {
        Arc::clone(&self.snapshots)
    }

    pub async fn apply(&self, updates: Vec<RuntimeUpdate>) -> Result<(), RuntimeStateError> {
        let mut inner = self.inner.lock().await;

        let mut candidate = inner.clone();

        candidate.apply_updates(updates)?;

        let previous = self.snapshots.load_full();

        let next_snapshot = candidate.build_snapshot(&previous)?;

        *inner = candidate;
        self.snapshots.store(Arc::new(next_snapshot));

        Ok(())
    }
}

impl RuntimeStateInner {
    fn build_snapshot(
        &self,
        previous: &RuntimeSnapshot,
    ) -> Result<RuntimeSnapshot, RuntimeStateError> {
        let global_modules = self.resolve_module_chain(&ModuleSelection::default());
        let certificates = self.resolve_certificates()?;
        let mut new_service_targets: Vec<Arc<ServiceTarget>> = Vec::new();
        let mut route_entries: Vec<(HostMatch, Route)> = Vec::new();
        let mut fallback = None;
        let mut seen_routes: HashSet<(HostMatch, String, PathType)> = HashSet::new();
        let mut sources: Vec<(&SourceId, &AcceptedSource)> = self
            .sources
            .iter()
            .map(|(id, source)| (id, source))
            .collect();

        sources.sort_by(|(left_id, left), (right_id, right)| {
            left.order
                .cmp(&right.order)
                .then_with(|| left_id.cmp(&right_id))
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
                });
                fallback = Some(matched_route);
            }
        }

        Ok(RuntimeSnapshot {
            routes: RouteTable::new(route_entries, fallback),
            modules: global_modules,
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
            RouteTargetDefinition::Static => RouteTarget::Static,
            RouteTargetDefinition::Service { host, port } => {
                let port = port.to_owned();

                if let Some(service) = new_service_targets
                    .iter()
                    .find(|e| e.has_endpoint(host, port))
                {
                    return RouteTarget::Service(service.clone());
                }

                if let Some(service) = previous
                    .service_targets
                    .iter()
                    .find(|e| e.has_endpoint(host, port))
                {
                    new_service_targets.push(service.clone());

                    return RouteTarget::Service(service.clone());
                }

                let service_target = Arc::new(ServiceTarget::new(host.to_string(), port));

                new_service_targets.push(service_target.clone());

                RouteTarget::Service(service_target)
            }
        }
    }

    fn apply_updates(&mut self, updates: Vec<RuntimeUpdate>) -> Result<(), RuntimeStateError> {
        for update in updates {
            match update {
                RuntimeUpdate::ReplaceSource(source) => {
                    self.sources
                        .insert(source.id.clone(), AcceptedSource::try_from(source)?);
                }
                RuntimeUpdate::RemoveSource(source_id) => {
                    self.sources.remove(&source_id);
                }
                RuntimeUpdate::ReplaceCertificate(cert) => {
                    let cert_id = cert.id.clone();
                    let normalized = match AcceptedCertificateDefinition::try_from(cert) {
                        Ok(cert) => cert,
                        Err(e) => {
                            tracing::warn!(?e, ?cert_id, "failed to normalize certificate");
                            continue;
                        }
                    };

                    // If available and valid => store
                    // If available and invalid => do not store
                    // If TemporarilyUnavailable and working cert exists => do not store
                    // If TemporarilyUnavailable and new => store only definition
                    // If ConfirmedAbsent => store only definition and remove parsed if exists

                    match &normalized.material {
                        CertificateMaterial::Available {
                            private_key_pem,
                            certificate_chain_pem,
                        } => {
                            let parsed_cert =
                                match Certificate::new(&private_key_pem, &certificate_chain_pem) {
                                    Ok(parsed) => parsed,
                                    Err(e) => {
                                        tracing::warn!(?e, ?cert_id, "failed to parse certificate");
                                        continue;
                                    }
                                };

                            if let Some(host) =
                                normalized.hosts.iter().find(|h| !parsed_cert.can_serve(h))
                            {
                                tracing::warn!(
                                    ?cert_id,
                                    "cert cannot serve specified host match {:?}",
                                    host
                                );
                                continue;
                            }

                            let _ = self
                                .certificate_definitions
                                .insert(cert_id.clone(), normalized);
                            let _ = self.certificates.insert(cert_id, Arc::new(parsed_cert));
                        }
                        CertificateMaterial::TemporarilyUnavailable => {
                            if self.certificates.contains_key(&cert_id) {
                                continue;
                            }

                            self.certificate_definitions.insert(cert_id, normalized);
                        }
                        CertificateMaterial::ConfirmedAbsent => {
                            self.certificates.remove(&cert_id);
                            self.certificate_definitions.insert(cert_id, normalized);
                        }
                    };
                }
                RuntimeUpdate::RemoveCertificate(cert_id) => {
                    self.certificate_definitions.remove(&cert_id);
                    self.certificates.remove(&cert_id);
                }
                RuntimeUpdate::ReplaceModule(module) => {
                    self.module_definitions.insert(module.name.clone(), module);
                }
                RuntimeUpdate::RemoveModule { name } => {
                    self.module_definitions.remove(&name);
                }
                RuntimeUpdate::ReplaceComponent(component) => {
                    self.components
                        .insert(component.metadata.mod_type.clone(), component);
                }
                RuntimeUpdate::RemoveComponent { mod_type } => {
                    self.components.remove(&mod_type);
                }
            }
        }

        Ok(())
    }

    fn resolve_module_chain(&self, selection: &ModuleSelection) -> ModuleChain {
        let mut modules = vec![];

        for def in self.module_definitions.values() {
            if selection.disabled.contains(&def.name) {
                continue;
            }

            if def.global || selection.enabled.contains(&def.name) {
                let Some(component) = self.components.get(&def.mod_type) else {
                    tracing::warn!(?def.mod_type, "tried to resolve mod_type component but it's not loaded");
                    continue;
                };
                modules.push((def.clone(), component.clone()));
            }
        }

        modules.sort_by(|(a, _), (b, _)| b.weight.cmp(&a.weight).then_with(|| a.name.cmp(&b.name)));

        ModuleChain::new(
            modules
                .into_iter()
                .map(|(def, component)| {
                    Arc::new(ConfiguredModule {
                        name: def.name.clone(),
                        component,
                        configuration: def.configuration.clone().into(),
                    })
                })
                .collect(),
        )
    }

    fn resolve_certificates(&self) -> Result<Certificates, CertificateError> {
        let mut certs: Vec<_> = self
            .certificate_definitions
            .iter()
            .filter_map(|(cert_id, def)| {
                self.certificates
                    .get(cert_id)
                    .map(|cert| (cert_id, cert, def))
            })
            .collect();

        certs.sort_by(|(left_id, _, left_def), (right_id, _, right_def)| {
            left_def
                .source_order
                .cmp(&right_def.source_order)
                .then_with(|| left_id.cmp(&right_id))
        });

        Certificates::new(
            certs
                .into_iter()
                .map(|(_, cert, def)| (Arc::clone(cert), def.hosts.clone()))
                .collect(),
        )
    }
}

impl TryFrom<SourceDefinition> for AcceptedSource {
    type Error = RoutingError;

    fn try_from(value: SourceDefinition) -> Result<Self, Self::Error> {
        let mut routes: HashSet<(HostMatch, String, PathType)> = HashSet::new();
        let mut route_definitions = Vec::new();

        for raw_route in value.routes {
            let route = raw_route.normalize()?;

            let id = (
                route.host.clone(),
                route.path.clone(),
                route.path_type.clone(),
            );

            if !routes.insert(id) {
                return Err(RoutingError::RouteConflict(route));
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

impl TryFrom<CertificateDefinition> for AcceptedCertificateDefinition {
    type Error = RuntimeStateError;

    fn try_from(value: CertificateDefinition) -> Result<Self, Self::Error> {
        let mut hosts = Vec::new();

        for host in value.hosts {
            let host = host.normalize()?;

            if host == HostMatch::Any {
                return Err(CertificateError::InvalidHostBinding.into());
            }

            hosts.push(host);
        }

        Ok(AcceptedCertificateDefinition {
            source_order: value.source_order,
            hosts,
            material: value.material,
        })
    }
}
