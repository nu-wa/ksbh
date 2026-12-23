use ::std::net::{IpAddr, Ipv4Addr, SocketAddr};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

use ksbh_modules_runtime::{
    ksbh::module::{http as wit_http, types as wit_types},
    prelude::Capability,
};

use super::state::ModuleStoreState;

pub(super) struct OutboundHttpPolicy {
    pub(super) allowed_hosts: Vec<String>,
    pub(super) allow_private_networks: bool,
}

impl wit_http::Host for ModuleStoreState {
    async fn fetch(
        &mut self,
        method: wit_types::Method,
        url: String,
        headers: Vec<wit_types::Header>,
        body: Option<Vec<u8>>,
    ) -> wasmtime::Result<Result<wit_types::Response, wit_http::FetchError>> {
        let call = self.require_call(&[Capability::OutboundHttp])?;
        let policy = &call.outbound_http;

        let target = match reqwest::Url::parse(&url) {
            Ok(target) => target,
            Err(e) => return Ok(Err(wit_http::FetchError::InvalidRequest(e.to_string()))),
        };

        if target.scheme() != "https" {
            return Ok(Err(wit_http::FetchError::Forbidden(
                "only https is allowed".to_string(),
            )));
        }

        let Some(host) = target.host_str().map(str::to_ascii_lowercase) else {
            return Ok(Err(wit_http::FetchError::InvalidRequest(
                "url has no host".to_string(),
            )));
        };

        if !policy.allowed_hosts.is_empty() && !policy.allowed_hosts.contains(&host) {
            return Ok(Err(wit_http::FetchError::Forbidden(
                "host is not in allowed-hosts".to_string(),
            )));
        }

        let port = target.port_or_known_default().unwrap_or(443);
        let addresses: Vec<SocketAddr> = match tokio::net::lookup_host((host.as_str(), port)).await
        {
            Ok(addresses) => addresses.collect(),
            Err(e) => return Ok(Err(wit_http::FetchError::Failed(e.to_string()))),
        };

        if addresses.is_empty() {
            return Ok(Err(wit_http::FetchError::Failed(
                "host did not resolve".to_string(),
            )));
        }

        let restricted = addresses.iter().any(|address| !is_public(address.ip()));

        if restricted && !policy.allow_private_networks {
            return Ok(Err(wit_http::FetchError::Forbidden(
                "host resolves to a private address".to_string(),
            )));
        }

        let method = match method {
            wit_types::Method::Get => reqwest::Method::GET,
            wit_types::Method::Post => reqwest::Method::POST,
            wit_types::Method::Put => reqwest::Method::PUT,
            wit_types::Method::Head => reqwest::Method::HEAD,
            wit_types::Method::Delete => reqwest::Method::DELETE,
            wit_types::Method::Patch => reqwest::Method::PATCH,
            wit_types::Method::Options => reqwest::Method::OPTIONS,
            _ => {
                return Ok(Err(wit_http::FetchError::InvalidRequest(
                    "method is not allowed".to_string(),
                )));
            }
        };

        let mut header_map = HeaderMap::new();
        for header in headers {
            // reqwest sets Host from the URL. The pinned address stays the checked one.
            if header.name.eq_ignore_ascii_case("host") {
                continue;
            }

            let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(header.name.as_bytes()),
                HeaderValue::from_bytes(&header.value),
            ) else {
                return Ok(Err(wit_http::FetchError::InvalidRequest(
                    "invalid header".to_string(),
                )));
            };

            header_map.append(name, value);
        }

        let client = match reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(self.config.wasm.outbound_http_timeout)
            .resolve_to_addrs(&host, &addresses)
            .build()
        {
            Ok(client) => client,
            Err(e) => return Ok(Err(wit_http::FetchError::Failed(e.to_string()))),
        };

        let mut request = client.request(method, target).headers(header_map);
        if let Some(body) = body {
            request = request.body(body);
        }

        let mut response = match request.send().await {
            Ok(response) => response,
            Err(e) if e.is_timeout() => return Ok(Err(wit_http::FetchError::Timeout)),
            Err(e) => return Ok(Err(wit_http::FetchError::Failed(e.to_string()))),
        };

        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| wit_types::Header {
                name: name.as_str().to_string(),
                value: value.as_bytes().to_vec(),
            })
            .collect();

        let max_size = self.config.wasm.outbound_http_max_response_size;
        let mut body = Vec::new();

        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if body.len().saturating_add(chunk.len()) > max_size {
                        return Ok(Err(wit_http::FetchError::ResponseTooLarge));
                    }

                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(e) if e.is_timeout() => return Ok(Err(wit_http::FetchError::Timeout)),
                Err(e) => return Ok(Err(wit_http::FetchError::Failed(e.to_string()))),
            }
        }

        Ok(Ok(wit_types::Response {
            status,
            headers,
            body,
        }))
    }
}

fn is_public(address: IpAddr) -> bool {
    let v4 = match address {
        IpAddr::V4(ip) => ip,
        IpAddr::V6(ip) => {
            // Mapped, NAT64 and 6to4 addresses reach the IPv4 address they carry.
            let [a, b, c, d, e, f, g, h] = ip.segments();
            let carried = match [a, b, c, d, e, f] {
                [0, 0, 0, 0, 0, 0xffff] | [0x64, 0xff9b, 0, 0, 0, 0] => Some((g, h)),
                [0x2002, ..] => Some((b, c)),
                _ => None,
            };
            let Some((high, low)) = carried else {
                // Global unicast, without Teredo and the documentation range.
                return (a & 0xe000) == 0x2000 && !(a == 0x2001 && (b == 0 || b == 0xdb8));
            };
            Ipv4Addr::from((u32::from(high) << 16) | u32::from(low))
        }
    };

    let [a, b, c, _] = v4.octets();
    !(v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_documentation()
        || a == 0
        || a >= 224
        || (a == 100 && (b & 0xc0) == 64)
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b & 0xfe) == 18))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_public_addresses_are_public() {
        for address in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.100.100.200",
            "0.0.0.0",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fe80::1",
            "fd00::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:100.64.0.1",
            "::127.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b:1::a9fe:a9fe",
            "2002:a9fe:a9fe::1",
            "2001::1",
        ] {
            assert!(
                address.parse().is_ok_and(|ip| !super::is_public(ip)),
                "{address}"
            );
        }
        for address in [
            "1.1.1.1",
            "8.8.8.8",
            "100.128.0.1",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:808:808::1",
        ] {
            assert!(address.parse().is_ok_and(super::is_public), "{address}");
        }
    }
}
