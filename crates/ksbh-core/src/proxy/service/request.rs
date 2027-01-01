use pingora::{
    modules::http::compression::ResponseCompression, prelude::Result as PingoraResult,
    proxy::Session,
};

use ksbh_modules_runtime::prelude::ModuleEvent;

use crate::{
    cookies::ProxyCookie,
    metrics::StageTimer,
    proxy::{ProxyContext, ProxyRequest},
    routing::{RouteRequest, RouteTarget},
};

const MODULE_CALLBACK_SUFFIX: &str = "/callback";

impl super::ProxyService {
    pub(super) async fn early_request(
        &self,
        session: &mut Session,
        ctx: &mut ProxyContext,
    ) -> PingoraResult<()> {
        let _stage_timer = StageTimer::new("early_request_filter", ctx.req_id);

        let mut proxy_request = ProxyRequest::from_session(session, &self.config)?;

        let mut presented_session = false;
        match ProxyCookie::from_session(&self.config.sessions.cookie, session, proxy_request.host())
        {
            Ok(cookie) => {
                presented_session = true;
                ctx.session_id = cookie.session_id;
                ctx.session_may_be_stored = true;
                ctx.reissue_cookie = cookie.needs_renewal(
                    self.config.sessions.cookie.ttl,
                    ::cookie::time::OffsetDateTime::now_utc().unix_timestamp(),
                );
            }
            // Missing, invalid or expired: the context keeps its new session id and the response
            // sets a fresh cookie.
            Err(error) => tracing::debug!(?error, "failed to parse cookie from session"),
        }

        // Before anything copies the headers, so modules and backends never see these.
        let trusted = session
            .client_addr()
            .and_then(|address| address.as_inet())
            .is_some_and(|address| {
                let address = address.ip().to_canonical();
                let networks = &self.config.proxy.trusted_proxies;
                networks.iter().any(|network| network.contains(&address))
            });
        let mut untrustworthy = Vec::new();
        for name in session.req_header().headers.keys() {
            let text = name.as_str();
            let underscored = text.contains('_');
            let dashed = if underscored {
                ::std::borrow::Cow::Owned(text.replace('_', "-"))
            } else {
                ::std::borrow::Cow::Borrowed(text)
            };
            let forwarding = dashed.starts_with("x-forwarded-")
                || matches!(
                    &*dashed,
                    "forwarded"
                        | "x-real-ip"
                        | "true-client-ip"
                        | "cf-connecting-ip"
                        | "x-original-url"
                        | "x-rewrite-url"
                );
            if forwarding && (underscored || !trusted) {
                untrustworthy.push(name.clone());
            }
        }
        for name in untrustworthy {
            session.req_header_mut().remove_header(&name);
        }

        // Websocket is the only protocol change KSBH lets through. After a 101 the connection is a
        // raw pipe, so an upgrade to anything that carries requests, like h2c, would let the
        // client reach the backend without routing or modules.
        let request_header = session.req_header();
        let mut upgrades = request_header.headers.get_all(http::header::UPGRADE).iter();
        let websocket = match (upgrades.next(), upgrades.next()) {
            (Some(value), None) => {
                request_header.method == http::Method::GET
                    && value.as_bytes().eq_ignore_ascii_case(b"websocket")
            }
            _ => false,
        };
        // Headers the client names in `Connection` are removed here, before modules run. Done
        // later, a client could remove headers that modules add.
        let mut hop_by_hop = Vec::new();
        for value in request_header.headers.get_all(http::header::CONNECTION) {
            let value = value.to_str().map_err(|_error| {
                crate::proxy::ProxyError::RequestParseError(
                    "Connection header contains invalid bytes".to_string(),
                )
            })?;
            for token in value.split(',').map(str::trim) {
                let standard = token.is_empty()
                    || ["keep-alive", "close", "upgrade"]
                        .iter()
                        .any(|option| token.eq_ignore_ascii_case(option));
                if standard {
                    continue;
                }
                let name = http::HeaderName::from_bytes(token.as_bytes()).map_err(|_error| {
                    crate::proxy::ProxyError::RequestParseError(
                        "Connection header contains an invalid header name".to_string(),
                    )
                })?;
                if matches!(
                    name,
                    http::header::HOST
                        | http::header::CONTENT_LENGTH
                        | http::header::TRANSFER_ENCODING
                ) {
                    return Err(crate::proxy::ProxyError::RequestParseError(
                        "Connection header names a header that cannot be removed".to_string(),
                    )
                    .into());
                }
                hop_by_hop.push(name);
            }
        }
        if !websocket {
            hop_by_hop.push(http::header::UPGRADE);
        }
        hop_by_hop.push(http::HeaderName::from_static("http2-settings"));
        for name in hop_by_hop {
            session.req_header_mut().remove_header(&name);
        }

        if presented_session {
            let keys = &mut proxy_request.client.keys;
            keys.set_session(ctx.session_id, &self.config.proxy.reputation_key);
        }
        if proxy_request.scheme == http::uri::Scheme::HTTPS
            && let Some(peer) = session.client_addr().and_then(|address| address.as_inet())
        {
            proxy_request.client.keys.ja4 = self.clients.signals.ja4(*peer);
        }
        self.clients
            .request_started(&proxy_request.client.keys, ::std::time::Instant::now());

        if !session.as_downstream_mut().is_body_done() {
            ctx.open_body = self.open_bodies.open(&proxy_request.client.keys);
            if ctx.open_body.is_none() {
                ctx.request = Some(proxy_request);
                session.set_keepalive(None);
                self.write_error_response(
                    session,
                    ctx,
                    http::StatusCode::TOO_MANY_REQUESTS,
                    http::HeaderMap::new(),
                )
                .await?;

                return Ok(());
            }
        }

        let callback_module = proxy_request
            .path_and_query
            .path()
            .strip_prefix(self.config.modules.callback_path.as_str())
            .and_then(|rest| rest.strip_suffix(MODULE_CALLBACK_SUFFIX))
            .and_then(|name| {
                ctx.snapshot
                    .callback_modules
                    .as_slice()
                    .iter()
                    .find(|module| module.name == name)
                    .cloned()
            });

        if let Some(module) = callback_module {
            let route = ctx.snapshot.routes.find(&RouteRequest {
                host: proxy_request.host(),
                path: proxy_request.path_and_query.path(),
                secure: proxy_request.scheme == http::uri::Scheme::HTTPS,
                method: &proxy_request.method,
                headers: &session.req_header().headers,
                query: proxy_request.path_and_query.query(),
            });
            let route_choice = route.as_ref().and_then(|route| route.https_redirect);
            if let Some(response) = self.https_redirect(&proxy_request, route_choice, websocket)? {
                ctx.request = Some(proxy_request);
                self.write_direct_response(session, ctx, response).await?;
                return Ok(());
            }
            proxy_request.load_headers(session)?;
            ctx.request = Some(proxy_request);
            // The route's chain has its exclusions applied. Without a route, the global list runs.
            let chain = match &route {
                Some(route) => route.module_chain.clone(),
                None => ctx.snapshot.modules.clone(),
            };
            // The callback module is in that chain already when it is global or the route enables
            // it, and runs once.
            let is_global = chain
                .as_slice()
                .iter()
                .any(|global| global.name == module.name);
            let named_chain = crate::routing::ModuleChain::new(vec![module]);

            let output = match self
                .run_modules(ModuleEvent::BeforeRouting, &chain, session, ctx)
                .await?
            {
                Some(module_response) => Some(module_response),
                None if is_global => None,
                None => {
                    self.run_modules(ModuleEvent::BeforeRouting, &named_chain, session, ctx)
                        .await?
                }
            };

            match output {
                Some(module_response) => {
                    self.write_direct_response(session, ctx, module_response)
                        .await?;
                }
                None => {
                    self.write_error_response(
                        session,
                        ctx,
                        http::StatusCode::NOT_FOUND,
                        http::HeaderMap::new(),
                    )
                    .await?;
                }
            }

            return Ok(());
        }

        let route_request = RouteRequest {
            host: proxy_request.host(),
            path: proxy_request.path_and_query.path(),
            secure: proxy_request.scheme == http::uri::Scheme::HTTPS,
            method: &proxy_request.method,
            headers: &session.req_header().headers,
            query: proxy_request.path_and_query.query(),
        };
        let mut matched_route = ctx.snapshot.routes.find(&route_request);

        if crate::proxy::request::path::is_ambiguous(&ctx.snapshot.routes, &route_request) {
            return Err(crate::proxy::ProxyError::RequestParseError(
                "path selects a different route depending on how it is read".to_string(),
            )
            .into());
        }

        let route_choice = matched_route
            .as_ref()
            .and_then(|route| route.https_redirect);
        // The HTTPS redirect first, then the route's own. Both answer before modules run.
        let redirect = match (
            self.https_redirect(&proxy_request, route_choice, websocket)?,
            &matched_route,
        ) {
            (Some(response), _) => Some(response),
            (None, Some(route)) => self.route_redirect(&proxy_request, route)?,
            (None, None) => None,
        };
        // A preflight request to a route with a CORS filter is answered here, not by the backend.
        let preflight = matched_route.as_ref().and_then(|route| {
            let headers = &session.req_header().headers;
            let origin = headers.get(http::header::ORIGIN)?.to_str().ok()?;
            let method = headers
                .get(http::header::ACCESS_CONTROL_REQUEST_METHOD)?
                .to_str()
                .ok()?;
            let cors = route.filters.cors.as_ref()?;
            let request_headers = headers
                .get(http::header::ACCESS_CONTROL_REQUEST_HEADERS)
                .and_then(|value| value.to_str().ok());
            // An origin that is not allowed gets an answer without CORS headers.
            (proxy_request.method == http::Method::OPTIONS).then(|| {
                if cors.allows(origin) {
                    cors.preflight_headers(origin, method, request_headers)
                } else {
                    Vec::new()
                }
            })
        });
        let redirect = match preflight {
            Some(entries) => {
                let mut headers = http::HeaderMap::new();
                for (name, value) in entries {
                    if let Ok(value) = http::HeaderValue::from_str(&value) {
                        headers.append(http::HeaderName::from_static(name), value);
                    }
                }
                Some(crate::proxy::ProxyResponse {
                    status: http::StatusCode::OK,
                    headers,
                    body: Some(bytes::Bytes::new()),
                })
            }
            None => redirect,
        };
        if let Some(response) = redirect {
            ctx.matched_route = matched_route;
            ctx.request = Some(proxy_request);
            self.write_direct_response(session, ctx, response).await?;
            return Ok(());
        }

        // After the HTTPS redirect, so that it still points at the address the client asked for.
        if matched_route.is_none()
            && matches!(proxy_request.method, http::Method::GET | http::Method::HEAD)
            && let Some(page) = &self.config.proxy.not_found
            && let Some(route) = ctx.snapshot.routes.find(&RouteRequest {
                host: page.authority.host(),
                path: page.path.path(),
                query: page.path.query(),
                ..route_request
            })
            && !matches!(route.target, RouteTarget::Static { .. })
        {
            proxy_request.retarget(page.authority.clone(), page.path.clone());
            ctx.not_found = true;
            matched_route = Some(route);
        }

        let route_choice = matched_route.as_ref().and_then(|route| route.compression);
        if self.config.proxy.compression.wanted(route_choice)
            && let Some(compression) = session
                .downstream_modules_ctx
                .get_mut::<ResponseCompression>()
        {
            compression.adjust_level(self.config.proxy.compression_level);
        }

        let module_chain = match &matched_route {
            Some(m) => m.module_chain.clone(),
            None => ctx.snapshot.modules.clone(),
        };

        let serves_static = matched_route
            .as_ref()
            .is_some_and(|route| matches!(route.target, RouteTarget::Static { .. }));
        if serves_static || !module_chain.as_slice().is_empty() {
            proxy_request.load_headers(session)?;
        }

        ctx.matched_route = matched_route;
        ctx.request = Some(proxy_request);

        let module_output = self
            .run_modules(ModuleEvent::BeforeRouting, &module_chain, session, ctx)
            .await?;

        match module_output {
            Some(module_response) => {
                self.write_direct_response(session, ctx, module_response)
                    .await?;

                return Ok(());
            }
            None => {
                if ctx.matched_route.is_none() {
                    self.write_error_response(
                        session,
                        ctx,
                        http::StatusCode::NOT_FOUND,
                        http::HeaderMap::new(),
                    )
                    .await?;
                }
            }
        };

        Ok(())
    }

    pub(super) async fn matched_request(
        &self,
        session: &mut Session,
        ctx: &mut ProxyContext,
    ) -> PingoraResult<bool> {
        let _stage_timer = StageTimer::new("request_filter", ctx.req_id);
        if session.response_written().is_some() {
            return Ok(true);
        }

        // Early filtering writes a 404 when no route matches, so this is not
        // expected. If it happens anyway, the answer is still a 404.
        let Some(matched_route) = ctx.matched_route.clone() else {
            self.write_error_response(
                session,
                ctx,
                http::StatusCode::NOT_FOUND,
                http::HeaderMap::new(),
            )
            .await?;
            return Ok(true);
        };

        match self
            .run_modules(
                ModuleEvent::MatchedRequest,
                &matched_route.module_chain,
                session,
                ctx,
            )
            .await?
        {
            None => match &matched_route.target {
                RouteTarget::Service(_) | RouteTarget::Weighted(_) => Ok(false),
                RouteTarget::Static { list_directory } => {
                    Ok(self.serve_static(session, ctx, *list_directory).await?)
                }
            },
            Some(module_response) => {
                self.write_direct_response(session, ctx, module_response)
                    .await?;
                Ok(true)
            }
        }
    }
}
