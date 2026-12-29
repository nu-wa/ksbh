use pingora::{
    prelude::{ResponseHeader, Session},
    protocols::http::ServerSession,
};

use crate::proxy::{ProxyContext, ProxyResponse, error::ProxyError};

impl super::ProxyService {
    pub(super) async fn write_direct_response(
        &self,
        session: &mut Session,
        ctx: &mut ProxyContext,
        response: ProxyResponse,
    ) -> Result<(), ProxyError> {
        let ProxyResponse {
            mut status,
            mut headers,
            mut body,
        } = response;

        // A gRPC client reads the outcome from `grpc-status`, so an HTTP error or page means
        // nothing to it.
        let is_grpc = |headers: &http::HeaderMap| {
            headers
                .get(http::header::CONTENT_TYPE)
                .is_some_and(|value| value.as_bytes().starts_with(b"application/grpc"))
        };
        if is_grpc(&session.req_header().headers)
            && !is_grpc(&headers)
            && !status.is_informational()
        {
            let (code, message) = match status.as_u16() {
                400 => ("13", "bad request"),
                401 => ("16", "unauthenticated"),
                403 => ("7", "permission denied"),
                404 => ("12", "not found"),
                429 => ("14", "too many requests"),
                502 => ("14", "bad gateway"),
                503 => ("14", "service unavailable"),
                504 => ("4", "gateway timeout"),
                _ => ("2", "request answered by the proxy"),
            };
            ctx.status_before_grpc = Some(status);
            status = http::StatusCode::OK;
            body = None;
            headers.remove(http::header::CONTENT_LENGTH);
            headers.remove(http::header::TRANSFER_ENCODING);
            headers.insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static("application/grpc"),
            );
            headers.insert("grpc-status", http::HeaderValue::from_static(code));
            headers.insert("grpc-message", http::HeaderValue::from_static(message));
        }

        // A module that answers an error with no body gets the built-in error page.
        if status.as_u16() >= 400
            && body.as_ref().is_none_or(|body| body.is_empty())
            && !headers.contains_key(http::header::CONTENT_TYPE)
            && let Some(page) = Self::error_page(session, status)
        {
            body = Some(page);
            headers.insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static("text/html; charset=utf-8"),
            );
            headers.insert(
                http::header::CACHE_CONTROL,
                http::HeaderValue::from_static("no-store"),
            );
        }

        let status_forbids_body = status.is_informational()
            || status == http::StatusCode::NO_CONTENT
            || status == http::StatusCode::NOT_MODIFIED;

        if status_forbids_body {
            headers.remove(http::header::CONTENT_LENGTH);
            headers.remove(http::header::TRANSFER_ENCODING);
        } else if let Some(body) = &body {
            headers.insert(
                http::header::CONTENT_LENGTH,
                http::HeaderValue::from(body.len()),
            );
        }

        let send_body = session.req_header().method != http::Method::HEAD
            && !status_forbids_body
            && body.is_some();

        let response_header = self.finalize_response_header(ctx, status, &headers).await?;

        // Pingora's own `write_response_header` never ends an HTTP/2 stream with the headers, and
        // nothing ends it afterwards when this is the answer to a failed request.
        if !send_body
            && !status.is_informational()
            && let ServerSession::H2(stream) = session.as_downstream_mut()
        {
            stream.write_response_header(Box::new(response_header), true)?;
        } else {
            session
                .write_response_header(Box::new(response_header), !send_body)
                .await?;
        }

        if send_body {
            session.write_response_body(body, true).await?;
        }

        Ok(())
    }

    pub(super) async fn finalize_response_header(
        &self,
        ctx: &mut ProxyContext,
        status: http::StatusCode,
        headers: &http::HeaderMap,
    ) -> Result<ResponseHeader, ProxyError> {
        let mut response = ResponseHeader::build(status, Some(headers.len()))?;

        for (name, value) in headers {
            response.append_header(name.clone(), value.clone())?;
        }

        if !status.is_informational() {
            self.run_response_modules(ctx, &mut response).await?;
        }
        self.apply_cookie(ctx, &mut response)?;

        Ok(response)
    }

    fn error_page(session: &Session, status: http::StatusCode) -> Option<bytes::Bytes> {
        let request = session.req_header();
        let host = request
            .uri
            .host()
            .or_else(|| request.headers.get(http::header::HOST)?.to_str().ok())
            .unwrap_or_default();
        ksbh_ui::error_pages::render_error_page_html(status.as_str(), host).map(bytes::Bytes::from)
    }

    pub(super) async fn write_error_response(
        &self,
        session: &mut Session,
        ctx: &mut ProxyContext,
        status: http::StatusCode,
        mut headers: http::HeaderMap,
    ) -> Result<(), ProxyError> {
        // Every generated error status (400-599) has a page. The Content-Type is
        // set only when a page exists.
        let body = Self::error_page(session, status);

        if body.is_some() {
            headers.insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static("text/html; charset=utf-8"),
            );
        }
        headers.insert(
            http::header::CACHE_CONTROL,
            http::HeaderValue::from_static("no-store"),
        );
        headers.insert(
            http::HeaderName::from_static("x-ksbh-request-id"),
            http::HeaderValue::from_str(&ctx.req_id.to_string())
                .map_err(|error| ProxyError::InternalError(error.to_string()))?,
        );

        self.write_direct_response(
            session,
            ctx,
            ProxyResponse {
                status,
                headers,
                body,
            },
        )
        .await
    }
}
