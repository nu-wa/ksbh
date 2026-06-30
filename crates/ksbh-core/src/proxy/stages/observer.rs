use crate::cookies::{CookieSettings, ProxyCookie};
use crate::proxy::{ObservedRequest, ProxyContext};
use ksbh_types::prelude::ProxyProviderError;
use ksbh_types::requests::http_request::{HttpRequest, is_websocket_upgrade};
use pingora_proxy::Session;

pub trait RequestObserver: Send + Sync {
    fn observe(
        &self,
        session: &Session,
        ctx: &ProxyContext,
    ) -> Result<ObservedRequest, ProxyProviderError>;
}

pub struct DefaultRequestObserver {
    config: crate::KsbhArc<crate::Config>,
    cookie_settings: crate::KsbhArc<CookieSettings>,
}

impl DefaultRequestObserver {
    pub fn new(
        config: crate::KsbhArc<crate::Config>,
        cookie_settings: crate::KsbhArc<CookieSettings>,
    ) -> Self {
        Self {
            config,
            cookie_settings,
        }
    }
}

impl RequestObserver for DefaultRequestObserver {
    fn observe(
        &self,
        session: &Session,
        ctx: &ProxyContext,
    ) -> Result<ObservedRequest, ProxyProviderError> {
        let client_addr = session
            .client_addr()
            .and_then(|a| a.as_inet().map(|i| i.ip()));
        let trust = self.config.trusts_forwarded_headers_from(client_addr);
        let ip = crate::utils::get_client_ip_from_session(session, trust)
            .ok_or(ProxyProviderError::InternalErrorDetailed("missing client IP".into()))?;
        let req_header = session.req_header();
        let client = crate::proxy::ClientInformation::from_headers(ip, &req_header.headers);

        let (session_id, has_session) =
            match ProxyCookie::from_session(&self.cookie_settings, session) {
                Ok(cookie) => (cookie.session_id, true),
                Err(_) => (uuid::Uuid::new_v4(), false),
            };

        let is_tls = session
            .server_addr()
            .and_then(|a| a.as_inet())
            .map(|a| a.port() == self.config.listen_addresses.https.port())
            .unwrap_or(false);
        let http_request = HttpRequest::new(
            req_header,
            ctx.req_id,
            &self.config.ports.external,
            is_tls,
            trust,
        )
        .map_err(|_| ProxyProviderError::ParsingError("invalid HTTP request".into()))?;

        let is_ws = is_websocket_upgrade(&req_header.headers);

        Ok(ObservedRequest {
            req_id: ctx.req_id,
            started_at: ctx.req_start,
            client,
            session_id,
            has_session,
            http_request,
            is_websocket_handshake: is_ws,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::cookies::CookieSettings;

    #[test]
    fn default_request_observer_constructs() {
        let config = crate::KsbhArc::new(crate::config::Config {
            redis_url: None,
            cookie_key: Some(
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
            ),
            constants: Default::default(),
            pyroscope_url: None,
            ports: Default::default(),
            listen_addresses: Default::default(),
            config_paths: Default::default(),
            url_paths: Default::default(),
            threads: 4,
            performance: Default::default(),
            trusted_proxies: Default::default(),
            kubernetes: Default::default(),
        });
        let cookie_settings = crate::KsbhArc::new(CookieSettings {
            key: cookie::Key::from(
                b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".as_ref(),
            ),
            name: "ksbh".into(),
            secure: false,
        });
        let _observer = super::DefaultRequestObserver::new(config, cookie_settings);
    }
}
