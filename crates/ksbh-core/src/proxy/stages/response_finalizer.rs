use crate::cookies::{CookieSettings, ProxyCookie};
use crate::proxy::ProxyContext;
use ksbh_types::prelude::ProxyProviderError;
use pingora_http::ResponseHeader;

pub trait ResponseFinalizer: Send + Sync {
    fn finalize_response(
        &self,
        response: &mut ResponseHeader,
        ctx: &mut ProxyContext,
        cookie_settings: &CookieSettings,
        proxy_header_name: &http::HeaderName,
        proxy_header_value: &http::HeaderValue,
        has_session: bool,
        host: &str,
        session_id: uuid::Uuid,
    ) -> Result<(), ProxyProviderError>;
}

pub struct DefaultResponseFinalizer;

impl DefaultResponseFinalizer {
    pub fn new(
        _cookie_settings: crate::KsbhArc<CookieSettings>,
        _proxy_header_name: http::HeaderName,
        _proxy_header_value: http::HeaderValue,
    ) -> Self {
        Self
    }
}

impl Default for DefaultResponseFinalizer {
    fn default() -> Self {
        Self::new(
            ::std::sync::Arc::new(CookieSettings {
                key: cookie::Key::from(
                    b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".as_ref(),
                ),
                name: "ksbh".into(),
                secure: false,
            })
            .into(),
            http::HeaderName::from_static("x-ksbh-proxy"),
            http::HeaderValue::from_static("true"),
        )
    }
}

impl ResponseFinalizer for DefaultResponseFinalizer {
    fn finalize_response(
        &self,
        response: &mut ResponseHeader,
        _ctx: &mut ProxyContext,
        cookie_settings: &CookieSettings,
        proxy_header_name: &http::HeaderName,
        proxy_header_value: &http::HeaderValue,
        has_session: bool,
        host: &str,
        session_id: uuid::Uuid,
    ) -> Result<(), ProxyProviderError> {
        let reason_phrase = response.get_reason_phrase().map(String::from);
        let mut parts = response.as_owned_parts();

        if !has_session && !parts.headers.contains_key(http::header::SET_COOKIE) {
            let cookie = ProxyCookie::new(host, session_id);
            let cookie_header = cookie
                .to_cookie_header(cookie_settings)
                .map_err(|e| ProxyProviderError::InternalErrorDetailed(e.to_string()))?;
            parts
                .headers
                .try_insert(
                    http::header::SET_COOKIE,
                    http::HeaderValue::from_str(&cookie_header)
                        .map_err(ProxyProviderError::from)?,
                )
                .map_err(ProxyProviderError::from)?;
        }

        parts
            .headers
            .try_insert(proxy_header_name.clone(), proxy_header_value.clone())
            .map_err(ProxyProviderError::from)?;

        // Upstream error with empty body: pass through as-is.
        // HTML rendering belongs to the static app in ksbh-bin, not the proxy core.

        let mut rebuilt = ResponseHeader::from(parts);
        rebuilt
            .set_reason_phrase(reason_phrase.as_deref())
            .map_err(|e| ProxyProviderError::InternalErrorDetailed(e.to_string()))?;
        *response = rebuilt;

        Ok(())
    }
}

// ── Free helpers ──

pub(crate) fn inject_fallback_body(
    ctx: &mut ProxyContext,
    body: &mut Option<bytes::Bytes>,
    eos: bool,
) {
    if eos && body.as_ref().is_none_or(|b| b.is_empty()) {
        *body = ctx.fallback_error_body.take();
    }
}

pub(crate) fn replay_buffered_body(ctx: &mut ProxyContext, body: &mut Option<bytes::Bytes>) {
    let slot_empty = body.as_ref().map(|b| b.is_empty()).unwrap_or(true);
    if slot_empty {
        *body = ctx.buffered_body.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inject_fallback_body_when_body_none_and_eos_sets_from_ctx() {
        let mut ctx = ProxyContext::new(crate::KsbhArc::new(crate::config::Config {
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
        }));
        ctx.fallback_error_body = Some(bytes::Bytes::from_static(b"error page"));
        let mut body: Option<bytes::Bytes> = None;
        inject_fallback_body(&mut ctx, &mut body, true);
        assert_eq!(
            body.as_deref(),
            Some(&bytes::Bytes::from_static(b"error page")[..])
        );
    }

    #[test]
    fn inject_fallback_body_keeps_existing_non_empty_body() {
        let mut ctx = ProxyContext::new(crate::KsbhArc::new(crate::config::Config {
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
        }));
        ctx.fallback_error_body = Some(bytes::Bytes::from_static(b"error page"));
        let mut body: Option<bytes::Bytes> = Some(bytes::Bytes::from_static(b"real body"));
        inject_fallback_body(&mut ctx, &mut body, true);
        assert_eq!(
            body.as_deref(),
            Some(&bytes::Bytes::from_static(b"real body")[..])
        );
    }

    #[test]
    fn replay_buffered_body_takes_from_ctx_when_slot_empty() {
        let mut ctx = ProxyContext::new(crate::KsbhArc::new(crate::config::Config {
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
        }));
        ctx.buffered_body = Some(bytes::Bytes::from_static(b"buffered data"));
        let mut body: Option<bytes::Bytes> = None;
        replay_buffered_body(&mut ctx, &mut body);
        assert_eq!(
            body.as_deref(),
            Some(&bytes::Bytes::from_static(b"buffered data")[..])
        );
        assert!(ctx.buffered_body.is_none());
    }

    #[test]
    fn replay_buffered_body_keeps_slot_when_has_data() {
        let mut ctx = ProxyContext::new(crate::KsbhArc::new(crate::config::Config {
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
        }));
        ctx.buffered_body = Some(bytes::Bytes::from_static(b"ctx data"));
        let mut body: Option<bytes::Bytes> = Some(bytes::Bytes::from_static(b"slot data"));
        replay_buffered_body(&mut ctx, &mut body);
        assert_eq!(
            body.as_deref(),
            Some(&bytes::Bytes::from_static(b"slot data")[..])
        );
    }

    #[test]
    fn finalize_response_adds_set_cookie_for_new_session() {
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
        let cookie_settings = CookieSettings {
            key: cookie::Key::from(
                b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".as_ref(),
            ),
            name: "ksbh".into(),
            secure: false,
        };
        let mut ctx = ProxyContext::new(config.clone());
        let sid = uuid::Uuid::new_v4();

        let mut response =
            ResponseHeader::build(http::StatusCode::OK, None).expect("build response header");

        let finalizer = DefaultResponseFinalizer::new(
            ::std::sync::Arc::new(cookie_settings).into(),
            http::HeaderName::from_static("x-ksbh-proxy"),
            http::HeaderValue::from_static("true"),
        );

        let cs = CookieSettings {
            key: cookie::Key::from(
                b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".as_ref(),
            ),
            name: "ksbh".into(),
            secure: false,
        };

        finalizer
            .finalize_response(
                &mut response,
                &mut ctx,
                &cs,
                &http::HeaderName::from_static("x-ksbh-proxy"),
                &http::HeaderValue::from_static("true"),
                false,
                "example.test",
                sid,
            )
            .expect("finalize should succeed");

        assert!(response.headers.contains_key(http::header::SET_COOKIE));
        assert!(response.headers.contains_key("x-ksbh-proxy"));
    }
}
