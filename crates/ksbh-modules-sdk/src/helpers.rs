use crate::{
    Call, Header, HeaderOperation, ModuleConfig, Outcome, Request, RequestCall, RequestChanges,
    Response, ResponseChanges,
};

/// Returns the call payload. For `on-response` it carries the response in `response`.
pub fn request_call(call: &Call) -> &RequestCall {
    match call {
        Call::BeforeRouting(request_call)
        | Call::MatchedRequest(request_call)
        | Call::OnResponse(request_call) => request_call,
    }
}

/// Returns the first header with this name, compared case-insensitively.
pub fn header<'a>(request: &'a Request, name: &str) -> Option<&'a [u8]> {
    request
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.as_slice())
}

/// Returns the value of the first cookie with this name.
pub fn cookie<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .cookies
        .iter()
        .find(|cookie| cookie.name == name)
        .map(|cookie| cookie.value.as_str())
}

/// Returns the configuration value with this name.
pub fn config_value<'a>(configuration: &'a [ModuleConfig], name: &str) -> Option<&'a str> {
    configuration
        .iter()
        .find(|config| config.name == name)
        .map(|config| config.value.as_str())
}

/// Lets the request continue with no header changes.
pub fn continue_request() -> Outcome {
    Outcome::ContinueRequest(RequestChanges {
        headers: Vec::new(),
    })
}

/// Lets the request continue with the given header changes, in order.
pub fn continue_with(headers: Vec<HeaderOperation>) -> Outcome {
    Outcome::ContinueRequest(RequestChanges { headers })
}

/// Changes the response headers of an `on-response` call, in order.
pub fn edit_response(headers: Vec<HeaderOperation>) -> Outcome {
    Outcome::EditResponse(ResponseChanges { headers })
}

/// Returns a complete direct response with no extra headers.
pub fn respond(status: u16, body: Vec<u8>) -> Outcome {
    Outcome::Respond(Response {
        status,
        headers: Vec::new(),
        body,
    })
}

/// Returns a direct `text/plain` response.
pub fn respond_text(status: u16, text: &str) -> Outcome {
    Outcome::Respond(Response {
        status,
        headers: vec![Header {
            name: "content-type".to_string(),
            value: b"text/plain; charset=utf-8".to_vec(),
        }],
        body: text.as_bytes().to_vec(),
    })
}

/// Returns a direct redirect to `location`. Use a 3xx status.
pub fn redirect(status: u16, location: &str) -> Outcome {
    Outcome::Respond(Response {
        status,
        headers: vec![Header {
            name: "location".to_string(),
            value: location.as_bytes().to_vec(),
        }],
        body: Vec::new(),
    })
}

/// Returns a direct `text/html` response.
pub fn respond_html(status: u16, html: &str) -> Outcome {
    Outcome::Respond(Response {
        status,
        headers: vec![Header {
            name: "content-type".to_string(),
            value: b"text/html; charset=utf-8".to_vec(),
        }],
        body: html.as_bytes().to_vec(),
    })
}

/// Returns a header operation that sets `name` to `value`, replacing existing values.
pub fn set_header(name: &str, value: &[u8]) -> HeaderOperation {
    HeaderOperation::Set(Header {
        name: name.to_string(),
        value: value.to_vec(),
    })
}
