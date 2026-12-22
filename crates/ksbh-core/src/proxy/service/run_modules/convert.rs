use ksbh_modules_runtime::prelude::{
    Header, HeaderOperation, Method, QueryParameter, Request, RequestChanges, RequestCookie,
    RequestPart, Response, ResponseChanges, Scheme,
};

use crate::proxy::{ProxyRequest, ProxyResponse, error::ProxyError};

const FORBIDDEN_MODULE_HEADERS: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
];

const FORBIDDEN_MODULE_REQUEST_HEADERS: &[&str] = &["host", "cookie"];

impl super::super::ProxyService {
    /// Copies the request for a module. `headers`, `cookies` and `query_parameters` are filled in
    /// only when `reads` lists them, because lowering them into the module is the expensive part.
    pub(super) fn module_request(
        request: &ProxyRequest,
        reads: &[RequestPart],
    ) -> Result<Request, ProxyError> {
        Ok(Request {
            method: match request.method.as_str() {
                "GET" => Method::Get,
                "POST" => Method::Post,
                "PUT" => Method::Put,
                "DELETE" => Method::Delete,
                "HEAD" => Method::Head,
                "OPTIONS" => Method::Options,
                "CONNECT" => Method::Connect,
                "PATCH" => Method::Patch,
                "TRACE" => Method::Trace,
                other => Method::Other(other.to_string()),
            },
            headers: if reads.contains(&RequestPart::Headers) {
                request
                    .headers
                    .iter()
                    .map(|(k, v)| Header {
                        name: k.to_string(),
                        value: v.as_bytes().to_vec(),
                    })
                    .collect()
            } else {
                Vec::new()
            },
            scheme: match request.scheme.as_str() {
                "http" => Scheme::Http,
                "https" => Scheme::Https,
                scheme => {
                    return Err(ProxyError::InternalError(format!(
                        "unsuported request scheme {scheme}"
                    )));
                }
            },
            host: request.host().to_string(),
            port: request.port,
            authority: request.authority.to_string(),
            path_and_query: request.path_and_query.to_string(),
            query_parameters: if reads.contains(&RequestPart::QueryParameters) {
                form_urlencoded::parse(
                    request
                        .path_and_query
                        .query()
                        .unwrap_or_default()
                        .as_bytes(),
                )
                .map(|(name, value)| QueryParameter {
                    name: name.into_owned(),
                    value: value.into_owned(),
                })
                .collect()
            } else {
                Vec::new()
            },
            body: None,
            cookies: if reads.contains(&RequestPart::Cookies) {
                request
                    .headers
                    .get_all(http::header::COOKIE)
                    .iter()
                    .filter_map(|value| value.to_str().ok())
                    .flat_map(|value| cookie::Cookie::split_parse(value).flatten())
                    .map(|c| RequestCookie {
                        name: c.name().to_string(),
                        value: c.value().to_string(),
                    })
                    .collect()
            } else {
                Vec::new()
            },
            client_ip: request.client.address.to_string(),
        })
    }

    pub(super) fn parse_module_response(
        module_response: Response,
    ) -> Result<ProxyResponse, ProxyError> {
        let status = http::StatusCode::from_u16(module_response.status).map_err(|err| {
            ProxyError::InternalError(format!("module returned an invalid response status: {err}"))
        })?;
        let body = Some(bytes::Bytes::from(module_response.body));
        let mut headers = http::HeaderMap::new();

        for header in module_response.headers {
            let name = http::HeaderName::try_from(header.name).map_err(|error| {
                ProxyError::InternalError(format!(
                    "module returned an invalid response header name: {error}"
                ))
            })?;

            if FORBIDDEN_MODULE_HEADERS.contains(&name.as_str()) {
                return Err(ProxyError::InternalError(format!(
                    "module cannot set response header '{name}'"
                )));
            }

            let value = http::HeaderValue::from_bytes(&header.value).map_err(|error| {
                ProxyError::InternalError(format!(
                    "module returned an invalid response header value: {error}"
                ))
            })?;

            headers.append(name, value);
        }

        Ok(ProxyResponse {
            status,
            body,
            headers,
        })
    }

    pub(super) fn parse_module_header_changes(
        changes: RequestChanges,
        original: &http::HeaderMap,
    ) -> Result<http::HeaderMap, ProxyError> {
        let mut headers = original.clone();

        for operation in changes.headers {
            let (name, value, append) =
                header_operation(operation, "request", FORBIDDEN_MODULE_REQUEST_HEADERS)?;
            let Some(value) = value else {
                headers.remove(name);
                continue;
            };
            if append {
                headers.append(name, value);
            } else {
                headers.insert(name, value);
            }
        }

        Ok(headers)
    }

    /// Applies what an `on-response` module asked for to the response about to be sent.
    pub(super) fn apply_module_response_changes(
        changes: ResponseChanges,
        response: &mut pingora::http::ResponseHeader,
    ) -> Result<(), ProxyError> {
        for operation in changes.headers {
            let (name, value, append) = header_operation(operation, "response", &[])?;
            let Some(value) = value else {
                response.remove_header(&name);
                continue;
            };
            if append {
                response.append_header(name, value)?;
            } else {
                response.insert_header(name, value)?;
            }
        }

        Ok(())
    }
}

/// Checks one header operation from a module. `side` names the message the header belongs to, and
/// `forbidden` adds to the headers no module may touch on either side. The value is `None` for a
/// removal, and the flag is true for an append.
fn header_operation(
    operation: HeaderOperation,
    side: &str,
    forbidden: &[&str],
) -> Result<(http::HeaderName, Option<http::HeaderValue>, bool), ProxyError> {
    let (name, value, append) = match operation {
        HeaderOperation::Remove(name) => (name, None, false),
        HeaderOperation::Set(header) => (header.name, Some(header.value), false),
        HeaderOperation::Append(header) => (header.name, Some(header.value), true),
    };
    let name = http::HeaderName::try_from(name).map_err(|error| {
        ProxyError::InternalError(format!(
            "module returned an invalid {side} header name: {error}"
        ))
    })?;
    if FORBIDDEN_MODULE_HEADERS.contains(&name.as_str()) || forbidden.contains(&name.as_str()) {
        return Err(ProxyError::InternalError(format!(
            "module cannot modify {side} header '{name}'"
        )));
    }
    let Some(value) = value else {
        return Ok((name, None, append));
    };
    let value = http::HeaderValue::from_bytes(&value).map_err(|error| {
        ProxyError::InternalError(format!(
            "module returned an invalid {side} header value: {error}"
        ))
    })?;
    Ok((name, Some(value), append))
}
