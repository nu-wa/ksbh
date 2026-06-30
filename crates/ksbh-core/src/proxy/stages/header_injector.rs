use crate::proxy::ObservedRequest;
use ksbh_types::prelude::ProxyProviderError;
use pingora_http::RequestHeader;
use pingora_proxy::Session;

pub trait HeaderInjector: Send + Sync {
    fn inject_upstream_headers(
        &self,
        session: &Session,
        upstream_request: &mut RequestHeader,
        observed: &ObservedRequest,
        config: &crate::Config,
    ) -> Result<(), ProxyProviderError>;
}

pub struct DefaultHeaderInjector;

impl DefaultHeaderInjector {
    pub fn new() -> Self {
        Self
    }
}

impl HeaderInjector for DefaultHeaderInjector {
    fn inject_upstream_headers(
        &self,
        session: &Session,
        upstream_request: &mut RequestHeader,
        observed: &ObservedRequest,
        config: &crate::Config,
    ) -> Result<(), ProxyProviderError> {
        let http_req = &observed.http_request;

        let proto = if http_req.uri.as_ref().starts_with("wss")
            || http_req.uri.as_ref().starts_with("https")
        {
            "https"
        } else {
            "http"
        };
        let host_with_port = if http_req.port != 80 && http_req.port != 443 {
            format!("{}:{}", http_req.host, http_req.port)
        } else {
            http_req.host.to_string()
        };

        upstream_request
            .insert_header(
                crate::constants::HEADER_X_FORWARDED_PROTO,
                http::HeaderValue::from_static(proto),
            )
            .map_err(ProxyProviderError::from)?;

        if proto == "https" {
            upstream_request
                .insert_header(
                    crate::constants::HEADER_X_FORWARDED_SSL,
                    http::HeaderValue::from_static("on"),
                )
                .map_err(ProxyProviderError::from)?;
        }

        let trust = config.trusts_forwarded_headers_from(
            session
                .client_addr()
                .and_then(|a| a.as_inet().map(|i| i.ip())),
        );
        let direct_ip = session
            .client_addr()
            .and_then(|a| a.as_inet().map(|i| i.ip()));
        let effective_ip = crate::utils::get_client_ip_from_session(session, trust);

        if let Some(ip) = effective_ip {
            upstream_request
                .insert_header(
                    crate::constants::HEADER_X_REAL_IP,
                    http::HeaderValue::from_str(&ip.to_string())
                        .map_err(ProxyProviderError::from)?,
                )
                .map_err(ProxyProviderError::from)?;
        }

        if let Some(ip) = direct_ip.or(effective_ip) {
            let forwarded_for = compose_forwarded_header_value(
                session
                    .req_header()
                    .headers
                    .get(crate::constants::HEADER_X_FORWARDED_FOR),
                &ip.to_string(),
                trust,
            );
            upstream_request
                .insert_header(
                    crate::constants::HEADER_X_FORWARDED_FOR,
                    http::HeaderValue::from_str(&forwarded_for)
                        .map_err(ProxyProviderError::from)?,
                )
                .map_err(ProxyProviderError::from)?;
        }

        upstream_request
            .insert_header(
                crate::constants::HEADER_X_FORWARDED_HOST,
                http::HeaderValue::from_str(&host_with_port).map_err(ProxyProviderError::from)?,
            )
            .map_err(ProxyProviderError::from)?;

        upstream_request
            .insert_header(
                crate::constants::HEADER_X_FORWARDED_PORT,
                http::HeaderValue::from_str(&http_req.port.to_string())
                    .map_err(ProxyProviderError::from)?,
            )
            .map_err(ProxyProviderError::from)?;

        upstream_request
            .insert_header(
                http::header::HOST,
                http::HeaderValue::from_str(&host_with_port).map_err(ProxyProviderError::from)?,
            )
            .map_err(ProxyProviderError::from)?;

        let forwarded_entry =
            forwarded_header_entry(direct_ip.or(effective_ip), proto, &host_with_port);
        let forwarded_value = compose_forwarded_header_value(
            session
                .req_header()
                .headers
                .get(crate::constants::HEADER_FORWARDED),
            &forwarded_entry,
            trust,
        );
        upstream_request
            .insert_header(
                crate::constants::HEADER_FORWARDED,
                http::HeaderValue::from_str(&forwarded_value).map_err(ProxyProviderError::from)?,
            )
            .map_err(ProxyProviderError::from)?;

        if let Some(origin) = session.get_header(http::header::ORIGIN) {
            upstream_request
                .insert_header(http::header::ORIGIN, origin.to_owned())
                .map_err(ProxyProviderError::from)?;
        }

        Ok(())
    }
}

impl Default for DefaultHeaderInjector {
    fn default() -> Self {
        Self::new()
    }
}

// ── Free helper functions ──

pub fn compose_forwarded_header_value(
    existing_value: Option<&http::HeaderValue>,
    appended_value: &str,
    trust_forwarded_headers: bool,
) -> String {
    if !trust_forwarded_headers {
        return appended_value.to_string();
    }
    let Some(existing) = existing_value else {
        return appended_value.to_string();
    };
    let Ok(existing) = existing.to_str() else {
        return appended_value.to_string();
    };
    let existing = existing.trim();
    if existing.is_empty() {
        return appended_value.to_string();
    }
    format!("{existing}, {appended_value}")
}

fn format_forwarded_for_value(ip: &::std::net::IpAddr) -> String {
    match ip {
        ::std::net::IpAddr::V4(v4) => v4.to_string(),
        ::std::net::IpAddr::V6(v6) => format!("\"[{v6}]\""),
    }
}

fn escape_forwarded_value(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            _ => escaped.push(c),
        }
    }
    escaped
}

pub fn forwarded_header_entry(
    client_ip: Option<::std::net::IpAddr>,
    proto: &str,
    host: &str,
) -> String {
    let mut parts = Vec::with_capacity(3);
    match client_ip {
        Some(ip) => parts.push(format!("for={}", format_forwarded_for_value(&ip))),
        None => parts.push("for=unknown".to_string()),
    };
    parts.push(format!("proto=\"{}\"", escape_forwarded_value(proto)));
    parts.push(format!("host=\"{}\"", escape_forwarded_value(host)));
    parts.join(";")
}

pub fn normalize_cookie_header_for_upstream(
    upstream_request: &mut RequestHeader,
) -> Result<(), ProxyProviderError> {
    let merged = upstream_request
        .headers
        .get_all(http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect::<Vec<&str>>()
        .join("; ");
    if merged.is_empty() {
        return Ok(());
    }
    upstream_request.remove_header(&http::header::COOKIE);
    upstream_request
        .insert_header(
            http::header::COOKIE,
            http::HeaderValue::from_str(&merged).map_err(ProxyProviderError::from)?,
        )
        .map_err(ProxyProviderError::from)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_forwarded_ignores_untrusted_existing() {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            crate::constants::HEADER_X_FORWARDED_FOR,
            http::HeaderValue::from_static("198.51.100.9"),
        );
        let result = compose_forwarded_header_value(
            headers.get(crate::constants::HEADER_X_FORWARDED_FOR),
            "203.0.113.8",
            false,
        );
        assert_eq!(result, "203.0.113.8");
    }

    #[test]
    fn compose_forwarded_appends_for_trusted() {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            crate::constants::HEADER_X_FORWARDED_FOR,
            http::HeaderValue::from_static("198.51.100.9"),
        );
        let result = compose_forwarded_header_value(
            headers.get(crate::constants::HEADER_X_FORWARDED_FOR),
            "203.0.113.8",
            true,
        );
        assert_eq!(result, "198.51.100.9, 203.0.113.8");
    }

    #[test]
    fn compose_forwarded_with_empty_existing_returns_appended() {
        let result = compose_forwarded_header_value(None, "10.0.0.1", true);
        assert_eq!(result, "10.0.0.1");
    }

    #[test]
    fn forwarded_entry_formats_ipv4() {
        let entry = forwarded_header_entry(
            Some("203.0.113.1".parse().unwrap()),
            "https",
            "example.test",
        );
        assert_eq!(
            entry,
            "for=203.0.113.1;proto=\"https\";host=\"example.test\""
        );
    }

    #[test]
    fn forwarded_entry_formats_ipv6_with_brackets() {
        let entry = forwarded_header_entry(
            Some("2001:db8::1".parse().unwrap()),
            "https",
            "example.test:443",
        );
        assert_eq!(
            entry,
            "for=\"[2001:db8::1]\";proto=\"https\";host=\"example.test:443\""
        );
    }

    #[test]
    fn forwarded_entry_with_no_ip_uses_unknown() {
        let entry = forwarded_header_entry(None, "http", "example.test");
        assert_eq!(entry, "for=unknown;proto=\"http\";host=\"example.test\"");
    }

    #[test]
    fn forwarded_entry_escapes_special_chars() {
        let entry = forwarded_header_entry(
            Some("10.0.0.1".parse().unwrap()),
            "https",
            "host\"with\\quotes",
        );
        assert_eq!(
            entry,
            "for=10.0.0.1;proto=\"https\";host=\"host\\\"with\\\\quotes\""
        );
    }

    #[test]
    fn normalize_cookie_merges_multiple_headers() {
        let mut request =
            pingora_http::RequestHeader::build_no_case(http::Method::GET, b"/", Some(4))
                .expect("request build should succeed");
        request
            .append_header(http::header::COOKIE, "ksbh=abc")
            .expect("append cookie should succeed");
        request
            .append_header(http::header::COOKIE, "authentik_session=def")
            .expect("append cookie should succeed");

        normalize_cookie_header_for_upstream(&mut request).expect("normalization should succeed");

        let cookies: Vec<&http::HeaderValue> = request
            .headers
            .get_all(http::header::COOKIE)
            .iter()
            .collect();
        assert_eq!(cookies.len(), 1);
        assert_eq!(
            cookies[0].to_str().expect("cookie must be utf-8"),
            "ksbh=abc; authentik_session=def"
        );
    }

    #[test]
    fn normalize_cookie_with_no_cookies_is_noop() {
        let mut request =
            pingora_http::RequestHeader::build_no_case(http::Method::GET, b"/", Some(4))
                .expect("request build should succeed");
        assert!(normalize_cookie_header_for_upstream(&mut request).is_ok());
        let cookies: Vec<&http::HeaderValue> = request
            .headers
            .get_all(http::header::COOKIE)
            .iter()
            .collect();
        assert_eq!(cookies.len(), 0);
    }
}
