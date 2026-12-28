use ::std::{collections::HashSet, sync::Arc};

use crate::{
    certs::{Certificate, CertificateMaterial},
    routing::RoutingError,
    runtime::{RuntimeUpdate, SourceId},
};

use super::{AcceptedCertificateDefinition, AcceptedSource, RuntimeStateError, RuntimeStateInner};

impl RuntimeStateInner {
    pub(super) fn apply_updates(
        &mut self,
        updates: Vec<RuntimeUpdate>,
    ) -> Result<(), RuntimeStateError> {
        for update in updates {
            match update {
                RuntimeUpdate::ReplaceSource(source) => {
                    self.sources
                        .insert(source.id.clone(), AcceptedSource::try_from(source)?);
                }
                RuntimeUpdate::RemoveSource(source_id) => {
                    self.sources.remove(&source_id);
                    self.certificate_definitions
                        .retain(|id, _| id.source != source_id);
                    self.certificates.retain(|id, _| id.source != source_id);
                }
                RuntimeUpdate::ReplaceCertificate(cert) => {
                    let cert_id = cert.id.clone();
                    let source_order = cert.source_order;
                    let material = cert.material.clone();

                    let hosts = match AcceptedCertificateDefinition::try_from(cert) {
                        Ok(normalized) => normalized.hosts,
                        Err(e) => {
                            tracing::warn!(?e, ?cert_id, "failed to normalize certificate");
                            // A new certificate keeps its reference with no hosts.
                            // An existing definition is kept as it is.
                            self.certificate_definitions.entry(cert_id).or_insert(
                                AcceptedCertificateDefinition {
                                    source_order,
                                    hosts: Vec::new(),
                                },
                            );
                            continue;
                        }
                    };
                    let definition = AcceptedCertificateDefinition {
                        source_order,
                        hosts,
                    };

                    // Available and valid: store definition and material.
                    // Available and invalid: a new certificate keeps its definition
                    //   without material; an existing one keeps its old material.
                    // TemporarilyUnavailable: keep material, update hosts only when
                    //   it covers them; a new certificate keeps its definition.
                    // ConfirmedAbsent: remove material and keep the definition.
                    match material {
                        CertificateMaterial::Available {
                            private_key_pem,
                            certificate_chain_pem,
                        } => {
                            let parsed =
                                match Certificate::new(&private_key_pem, &certificate_chain_pem) {
                                    Ok(parsed) => {
                                        // Uncovered hosts are reported, not rejected.
                                        for host in
                                            definition.hosts.iter().filter(|h| !parsed.can_serve(h))
                                        {
                                            tracing::warn!(
                                                ?cert_id,
                                                ?host,
                                                "certificate does not cover a TLS host"
                                            );
                                        }
                                        Some(parsed)
                                    }
                                    Err(e) => {
                                        tracing::warn!(?e, ?cert_id, "failed to parse certificate");
                                        None
                                    }
                                };

                            match parsed {
                                Some(parsed) => {
                                    self.certificate_definitions
                                        .insert(cert_id.clone(), definition);
                                    self.certificates.insert(cert_id, Arc::new(parsed));
                                }
                                None => {
                                    self.certificate_definitions
                                        .entry(cert_id)
                                        .or_insert(definition);
                                }
                            }
                        }
                        CertificateMaterial::TemporarilyUnavailable => {
                            match self.certificates.get(&cert_id) {
                                Some(current)
                                    if definition.hosts.iter().all(|h| current.can_serve(h)) =>
                                {
                                    self.certificate_definitions.insert(cert_id, definition);
                                }
                                Some(_) => {}
                                None => {
                                    self.certificate_definitions.insert(cert_id, definition);
                                }
                            }
                        }
                        CertificateMaterial::ConfirmedAbsent => {
                            self.certificates.remove(&cert_id);
                            self.certificate_definitions.insert(cert_id, definition);
                        }
                    }
                }
                RuntimeUpdate::RemoveCertificate(cert_id) => {
                    self.certificate_definitions.remove(&cert_id);
                    self.certificates.remove(&cert_id);
                }
                RuntimeUpdate::ReplaceModule(module) => {
                    if [
                        crate::constants::KSBH_HTTPS_REDIRECT,
                        crate::constants::KSBH_COMPRESSION,
                    ]
                    .contains(&module.name.as_str())
                    {
                        return Err(RoutingError::InvalidDefinition(format!(
                            "`{}` is a built-in feature, a module cannot take its name",
                            module.name
                        ))
                        .into());
                    }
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

    pub(super) fn validate_replaced_source_routes(
        &self,
        source_ids: &HashSet<SourceId>,
    ) -> Result<(), RoutingError> {
        let mut routes = HashSet::new();

        for source_id in source_ids {
            let Some(source) = self.sources.get(source_id) else {
                continue;
            };

            for route in &source.routes {
                let key = (
                    route.host.clone(),
                    route.path.clone(),
                    route.path_type.clone(),
                    route.conditions.clone(),
                );

                if !routes.insert(key) {
                    return Err(RoutingError::RouteConflict(Box::new(route.clone())));
                }
            }
        }

        Ok(())
    }
}
