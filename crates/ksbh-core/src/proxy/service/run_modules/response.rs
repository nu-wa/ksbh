use ksbh_modules_runtime::prelude::{
    Call, Header, ModuleEvent, Outcome, RequestCall, ResponseHead,
};
use pingora::http::ResponseHeader;

use crate::{
    metrics::{ModuleMetric, ModuleOutcome},
    proxy::{ProxyContext, error::ProxyError},
};

impl super::super::ProxyService {
    /// Runs the `on-response` modules on a response that is about to be sent: the matched route's,
    /// or the global ones when no route matched. A module can only change headers, and it runs
    /// before the session cookie is added, so it cannot touch that.
    pub(in crate::proxy::service) async fn run_response_modules(
        &self,
        ctx: &mut ProxyContext,
        response: &mut ResponseHeader,
    ) -> Result<(), ProxyError> {
        let event = ModuleEvent::OnResponse;
        let chain = match &ctx.matched_route {
            Some(route) => route.module_chain.clone(),
            None => ctx.snapshot.modules.clone(),
        };
        for module in chain.as_slice() {
            // A module that is not loaded was already dealt with when the request ran.
            let Some(component) = module.component.as_ref() else {
                continue;
            };
            if !component.metadata.events.contains(&event) {
                continue;
            }
            let Some(request) = ctx.request.as_mut() else {
                return Ok(());
            };

            let started = tokio::time::Instant::now();
            let mut module_session = crate::modules::wasm::ModuleSession {
                id: ctx.session_id,
                may_be_stored: ctx.session_may_be_stored,
            };
            let call = Call::OnResponse(RequestCall {
                request: Self::module_request(request, &component.metadata.reads)?,
                configuration: module.configuration.to_vec(),
                module_name: module.name.clone(),
                callback_path: self.config.modules.callback_path.clone(),
                response: Some(ResponseHead {
                    status: response.status.as_u16(),
                    headers: response
                        .headers
                        .iter()
                        .map(|(name, value)| Header {
                            name: name.to_string(),
                            value: value.as_bytes().to_vec(),
                        })
                        .collect(),
                }),
            });
            let outcome = self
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

            let result = match outcome {
                Err(error) => Err(ProxyError::ModuleRuntimeError(error)),
                Ok(Outcome::EditResponse(changes)) => {
                    Self::apply_module_response_changes(changes, response)
                }
                Ok(Outcome::ContinueRequest(changes)) if changes.headers.is_empty() => Ok(()),
                Ok(_) => Err(ProxyError::InternalError(
                    "an on-response module can only edit headers".to_string(),
                )),
            };
            ctx.metrics.push(ModuleMetric {
                module: module.clone(),
                event,
                exec_time: tokio::time::Instant::now() - started,
                scope: module.scope,
                outcome: match result {
                    Ok(()) => ModuleOutcome::Continue,
                    Err(_) => ModuleOutcome::Error,
                },
            });
            if let Err(error) = result {
                self.apply_module_failure_policy(module, &event, error)?;
            }
        }

        Ok(())
    }
}
