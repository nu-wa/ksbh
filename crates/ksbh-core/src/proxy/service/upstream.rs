use ::std::sync::Arc;

use pingora::{
    prelude::{HttpPeer, RequestHeader, Result as PingoraResult},
    proxy::Session,
};

use crate::{
    metrics::StageTimer,
    proxy::{ProxyContext, ProxyError, context::SelectedUpstream},
};

impl super::ProxyService {
    pub(super) async fn select_peer(
        &self,
        _session: &mut Session,
        ctx: &mut ProxyContext,
    ) -> PingoraResult<Box<HttpPeer>> {
        let _stage_timer = StageTimer::new("upstream_peer", ctx.req_id);

        ctx.selected_upstream = None;

        let target = &ctx
            .matched_route
            .as_ref()
            .ok_or_else(|| {
                ProxyError::InternalError(
                    "upstream_peer should always have a matched_route".to_string(),
                )
            })?
            .target;

        let unavailable = || {
            pingora_core::Error::explain(
                pingora_core::ErrorType::HTTPStatus(503),
                "no healthy upstream endpoint",
            )
            .into_up()
        };

        // A static target never gets here. Weighted Services are picked again on a retry.
        let service = target.pick_service().ok_or_else(unavailable)?;

        let endpoint = match service.definition.endpoint.as_ref() {
            Some(endpoint) => endpoint,
            None if service.definition.invalid => {
                return Err(pingora_core::Error::explain(
                    pingora_core::ErrorType::HTTPStatus(500),
                    "invalid backend reference",
                )
                .into_up());
            }
            None => return Err(unavailable()),
        };
        let backend = service.select_backend().ok_or_else(unavailable)?;

        ctx.selected_upstream = Some(SelectedUpstream {
            backend: backend.clone(),
            service: Arc::clone(service),
        });

        let mut peer = if let Some(tls_options) = &service.definition.tls {
            let sni = tls_options
                .sni
                .clone()
                .unwrap_or_else(|| endpoint.host.clone());

            let mut peer = HttpPeer::new(backend, true, sni);
            peer.options.verify_cert = tls_options.verify_certificate;
            peer.options.verify_hostname =
                tls_options.verify_certificate && tls_options.subject_alt_names.is_empty();
            peer.options.alternative_cn = tls_options.alternative_name.clone();
            peer.options.ca = service.ca.clone();
            // Checked by `connected_to_upstream`.
            peer.options.upstream_tls_handshake_complete_hook = service.san_check.clone();
            peer
        } else {
            HttpPeer::new(backend, false, String::new())
        };
        peer.options.total_connection_timeout = Some(self.config.proxy.upstream_connect_timeout);
        peer.options.read_timeout = self.config.proxy.upstream_read_timeout;
        // Pingora's pool does not tell protocols, CAs or subject alt names apart.
        peer.group_key = service.pool_key;

        if service.definition.http2 {
            peer.options.set_http_version(2, 2);
            // Pingora would remove `te: trailers`, which gRPC servers require. The other hop-by-hop
            // headers are removed by `prepare_upstream_request`.
            peer.options.http_upstream_request_policy.strip_hop_by_hop = false;
            // A stream may stay silent for as long as both sides like.
            super::watch_body(None);
        }

        Ok(Box::new(peer))
    }

    pub(super) async fn prepare_upstream_request(
        &self,
        session: &mut Session,
        upstream_request: &mut RequestHeader,
        ctx: &mut ProxyContext,
    ) -> PingoraResult<()> {
        let _stage_timer = StageTimer::new("upstream_request_filter", ctx.req_id);

        let request = ctx.request.as_ref().ok_or_else(|| {
            ProxyError::InternalError(
                "upstream_request_filter requires a normalized request".to_string(),
            )
        })?;

        let route = ctx.matched_route.as_deref();
        let filters = route.map(|route| &route.filters);
        // What the picked backendRef changes comes after the route's changes.
        let backend = ctx
            .selected_upstream
            .as_ref()
            .and_then(|selected| selected.service.definition.filters.as_deref());
        let rewritten_path = route.zip(
            backend
                .and_then(|backend| backend.rewrite_path.as_ref())
                .or_else(|| filters.and_then(|filters| filters.rewrite_path.as_ref())),
        );

        if let Some((route, rewrite)) = rewritten_path {
            let path = rewrite.apply(&route.path, request.path_and_query.path());
            let path_and_query = match request.path_and_query.query() {
                Some(query) => format!("{path}?{query}"),
                None => path,
            };
            let uri = http::Uri::try_from(path_and_query).map_err(|error| {
                ProxyError::InternalError(format!("invalid rewritten path: {error}"))
            })?;
            upstream_request.set_uri(uri);
        } else if request.path_changed {
            upstream_request.set_uri(http::Uri::from(request.path_and_query.clone()));
        }

        // Without module changes, upstream_request already holds the downstream headers as Pingora
        // sanitized them. Rebuilding from `request.headers` would put back what Pingora removed.
        if request.module_changed_headers {
            let existing_headers = upstream_request.headers.keys().cloned().collect::<Vec<_>>();

            for name in existing_headers {
                upstream_request.remove_header(&name);
            }

            for (name, value) in &request.headers {
                upstream_request.append_header(name.clone(), value.clone())?;
            }
        }

        let backend_edits = backend.map(crate::routing::BackendFilters::header_edits);
        for edits in filters
            .map(|filters| &filters.request_headers)
            .into_iter()
            .chain(backend_edits.as_ref())
        {
            for name in &edits.remove {
                upstream_request.remove_header(name);
            }
            for (name, value) in &edits.set {
                upstream_request.insert_header(name.clone(), value.clone())?;
            }
            for (name, value) in &edits.add {
                upstream_request.append_header(name.clone(), value.clone())?;
            }
        }

        // A single clean Cookie header without the KSBH session cookie is already what upstream
        // should get. The session cookie is never forwarded: a backend could use it as the client.
        // Cookie values are not always ASCII, so they are handled as bytes.
        let session_cookie = self.config.sessions.cookie.name.as_bytes();
        let is_session_cookie = |pair: &[u8]| {
            let name = pair.split(|byte| *byte == b'=').next();
            name.unwrap_or_default().trim_ascii() == session_cookie
        };
        let mut cookie_headers = upstream_request
            .headers
            .get_all(http::header::COOKIE)
            .iter();
        let cookies_are_clean = match (cookie_headers.next(), cookie_headers.next()) {
            (None, _) => true,
            (Some(value), None) => {
                let value = value.as_bytes();
                !value.is_empty()
                    && value.trim_ascii().len() == value.len()
                    && !value.split(|byte| *byte == b';').any(is_session_cookie)
            }
            _ => false,
        };

        if !cookies_are_clean {
            let mut cookies = Vec::new();

            for value in upstream_request.headers.get_all(http::header::COOKIE) {
                cookies.extend(
                    value
                        .as_bytes()
                        .split(|byte| *byte == b';')
                        .map(<[u8]>::trim_ascii)
                        .filter(|pair| !pair.is_empty() && !is_session_cookie(pair)),
                );
            }

            let joined = cookies.join(&b"; "[..]);
            upstream_request.remove_header(&http::header::COOKIE);

            if !joined.is_empty() {
                let joined = http::HeaderValue::from_bytes(&joined).map_err(|error| {
                    ProxyError::InternalError(format!("invalid upstream Cookie header: {error}"))
                })?;
                upstream_request.insert_header(http::header::COOKIE, joined)?;
            }
        }

        let http2 = ctx
            .selected_upstream
            .as_ref()
            .is_some_and(|selected| selected.service.definition.http2);
        let trailers = http2
            && upstream_request
                .headers
                .get_all(http::header::TE)
                .iter()
                .filter_map(|value| value.to_str().ok())
                .flat_map(|value| value.split(','))
                .any(|value| value.trim().eq_ignore_ascii_case("trailers"));

        let upgrade = (!http2 && session.as_downstream().is_upgrade_req())
            .then(|| {
                session
                    .req_header()
                    .headers
                    .get(http::header::UPGRADE)
                    .cloned()
            })
            .flatten();

        // Headers named in the client's Connection header were removed before modules ran.
        upstream_request.remove_header(&http::header::CONNECTION);

        for name in [
            "forwarded",
            "x-real-ip",
            "x-forwarded-ssl",
            "keep-alive",
            "proxy-connection",
            "proxy-authenticate",
            "proxy-authorization",
            "te",
            "trailer",
            "transfer-encoding",
            "upgrade",
        ] {
            upstream_request.remove_header(name);
        }

        if trailers {
            upstream_request
                .insert_header(http::header::TE, http::HeaderValue::from_static("trailers"))?;
        }

        if let Some(upgrade) = upgrade {
            upstream_request.insert_header(http::header::CONNECTION, "upgrade")?;
            upstream_request.insert_header(http::header::UPGRADE, upgrade)?;
        }

        // Usually the client's Host header already is the authority, and is left in place. The same
        // value is then shared with X-Forwarded-Host instead of being formatted again.
        let authority = request.authority.as_str().as_bytes();
        let mut hosts = upstream_request.headers.get_all(http::header::HOST).iter();
        let host = match (hosts.next(), hosts.next()) {
            (Some(host), None) if host.as_bytes() == authority => host.clone(),
            _ => {
                let host = http::HeaderValue::from_bytes(authority).map_err(|error| {
                    ProxyError::InternalError(format!("invalid upstream Host header: {error}"))
                })?;
                upstream_request.insert_header("Host", host.clone())?;
                host
            }
        };

        // X-Forwarded-Host keeps the host the client asked for.
        if let Some(rewritten) = backend
            .and_then(|backend| backend.rewrite_host.as_deref())
            .or_else(|| filters.and_then(|filters| filters.rewrite_host.as_deref()))
        {
            upstream_request.insert_header(http::header::HOST, rewritten)?;
        }

        upstream_request.insert_header(
            crate::constants::HEADER_X_FORWARDED_FOR,
            request.client.x_forwarded_for()?,
        )?;

        let proto = if request.scheme == http::uri::Scheme::HTTPS {
            "https"
        } else {
            "http"
        };
        let port = match request.port {
            80 => http::HeaderValue::from_static("80"),
            443 => http::HeaderValue::from_static("443"),
            port => http::HeaderValue::from(port),
        };
        upstream_request
            .insert_header("X-Forwarded-Proto", http::HeaderValue::from_static(proto))?;
        upstream_request.insert_header("X-Forwarded-Host", host)?;
        upstream_request.insert_header("X-Forwarded-Port", port)?;

        if let Some(body) = &request.body {
            upstream_request.remove_header(&http::header::TRANSFER_ENCODING);
            upstream_request.insert_header(http::header::CONTENT_LENGTH, body.len().to_string())?;
        }

        self.send_mirrors(session, upstream_request, ctx);
        Ok(())
    }
}
