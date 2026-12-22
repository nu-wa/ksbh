use ksbh_modules_runtime::prelude::{Call, Capability, ModuleEvent, Outcome, RequestCall};

use crate::{
    metrics::{ModuleMetric, ModuleOutcome},
    proxy::{ProxyContext, ProxyResponse, error::ProxyError},
    routing::ModuleChain,
};

mod convert;
mod response;

impl super::ProxyService {
    pub(super) async fn run_modules(
        &self,
        event: ModuleEvent,
        module_chain: &ModuleChain,
        session: &mut pingora::proxy::Session,
        ctx: &mut ProxyContext,
    ) -> Result<Option<ProxyResponse>, ProxyError> {
        for module in module_chain.as_slice() {
            // Read when the chain gets here and not before, so a module ahead of this one can
            // refuse the request without KSBH buffering anything.
            let reads_body = module.component.as_ref().is_some_and(|component| {
                let metadata = &component.metadata;
                metadata.events.contains(&event)
                    && metadata.capabilities.contains(&Capability::RequestBody)
            });
            if reads_body {
                self.buffer_request_body(session, ctx).await?;
            }
            let Some(request) = ctx.request.as_mut() else {
                return Err(ProxyError::InternalError(
                    "Missing required request".to_string(),
                ));
            };

            let Some(component) = module.component.as_ref() else {
                ctx.metrics.push(ModuleMetric {
                    module: module.clone(),
                    event,
                    exec_time: ::std::time::Duration::ZERO,
                    scope: module.scope,
                    outcome: ModuleOutcome::Error,
                });
                self.apply_module_failure_policy(
                    module,
                    &event,
                    ProxyError::ModuleNotLoaded(module.name.clone()),
                )?;

                continue;
            };

            if !component.metadata.events.contains(&event) {
                continue;
            }

            let mod_start = tokio::time::Instant::now();
            let mut module_session = crate::modules::wasm::ModuleSession {
                id: ctx.session_id,
                may_be_stored: ctx.session_may_be_stored,
            };

            let mut mod_req = Self::module_request(request, &component.metadata.reads)?;
            mod_req.body = if component
                .metadata
                .capabilities
                .contains(&Capability::RequestBody)
            {
                request.body.as_ref().map(|b| b.to_vec())
            } else {
                None
            };

            let request_call = RequestCall {
                request: mod_req,
                configuration: module.configuration.to_vec(),
                module_name: module.name.clone(),
                callback_path: self.config.modules.callback_path.clone(),
                response: None,
            };
            let call = match &event {
                ModuleEvent::BeforeRouting => Call::BeforeRouting(request_call),
                ModuleEvent::MatchedRequest => Call::MatchedRequest(request_call),
                ModuleEvent::OnResponse => Call::OnResponse(request_call),
            };
            let module_response = self
                .module_runtime
                .call_module(
                    component,
                    &call,
                    module.name.as_str(),
                    &module.call_limit,
                    &mut module_session,
                    request.client.keys,
                )
                .await;

            ctx.session_may_be_stored = module_session.may_be_stored;
            if module_session.id != ctx.session_id {
                ctx.session_id = module_session.id;
                ctx.reissue_cookie = true;
                let keys = &mut request.client.keys;
                keys.set_session(module_session.id, &self.config.proxy.reputation_key);
            }

            let mut module_metric = ModuleMetric {
                module: module.clone(),
                event,
                exec_time: tokio::time::Instant::now() - mod_start,
                scope: module.scope,
                outcome: ModuleOutcome::Continue,
            };

            match module_response {
                Err(e) => {
                    module_metric.outcome = ModuleOutcome::Error;
                    ctx.metrics.push(module_metric);

                    self.apply_module_failure_policy(
                        module,
                        &event,
                        ProxyError::ModuleRuntimeError(e),
                    )?;

                    continue;
                }
                Ok(outcome) => match outcome {
                    Outcome::ContinueRequest(changes) => {
                        // No header operations means the headers stay as they are, so skip the
                        // copy of the whole header map that applying them would make.
                        if changes.headers.is_empty() {
                            module_metric.outcome = ModuleOutcome::Continue;
                            ctx.metrics.push(module_metric);
                            continue;
                        }
                        match Self::parse_module_header_changes(changes, &request.headers) {
                            Err(e) => {
                                module_metric.outcome = ModuleOutcome::Error;
                                ctx.metrics.push(module_metric);
                                self.apply_module_failure_policy(module, &event, e)?;

                                continue;
                            }
                            Ok(new_headers) => {
                                module_metric.outcome = ModuleOutcome::Continue;
                                ctx.metrics.push(module_metric);
                                request.headers = new_headers;
                                request.module_changed_headers = true;
                            }
                        }
                    }
                    Outcome::EditResponse(_) => {
                        module_metric.outcome = ModuleOutcome::Error;
                        ctx.metrics.push(module_metric);
                        let error = ProxyError::InternalError(
                            "a module returned edit-response for a request event".to_string(),
                        );
                        self.apply_module_failure_policy(module, &event, error)?;

                        continue;
                    }
                    Outcome::Respond(mod_response) => {
                        match Self::parse_module_response(mod_response) {
                            Err(e) => {
                                module_metric.outcome = ModuleOutcome::Error;
                                ctx.metrics.push(module_metric);
                                self.apply_module_failure_policy(module, &event, e)?;

                                continue;
                            }
                            Ok(module_proxy_response) => {
                                module_metric.outcome = ModuleOutcome::Respond;
                                ctx.metrics.push(module_metric);

                                return Ok(Some(module_proxy_response));
                            }
                        };
                    }
                },
            }
        }

        Ok(None)
    }
}
