use crate::proxy::{ProxyContext, ProxyError, ProxyResponse};
use pingora::prelude::Session;

mod file;

use super::static_resolution::{StaticError, StaticResource};

impl super::ProxyService {
    pub(super) async fn serve_static(
        &self,
        session: &mut Session,
        ctx: &mut ProxyContext,
        list_directory: Option<bool>,
    ) -> Result<bool, ProxyError> {
        let request = ctx.request.as_ref().ok_or_else(|| {
            ProxyError::InternalError("static response requires a normalized request".to_string())
        })?;

        let method = request.method.clone();
        let host = request.host().to_string();
        let raw_path = request.path_and_query.path().to_string();
        let query = request.path_and_query.query().map(|s| s.to_string());

        if method != http::Method::GET && method != http::Method::HEAD {
            let mut headers = http::HeaderMap::new();

            headers.insert(
                http::header::ALLOW,
                http::HeaderValue::from_static("GET, HEAD"),
            );

            self.write_error_response(session, ctx, http::StatusCode::METHOD_NOT_ALLOWED, headers)
                .await?;

            return Ok(true);
        }

        let static_resource = match Self::resolve_static(
            &self.config.static_files.path,
            &host,
            &raw_path,
            list_directory.unwrap_or(self.config.static_files.list_directory),
        )
        .await
        {
            Ok(static_resource) => static_resource,
            Err(e) => {
                if let StaticError::Io(io_error) = &e {
                    tracing::error!(?e, ?io_error);
                }

                self.write_error_response(
                    session,
                    ctx,
                    match e {
                        StaticError::BadRequest => http::StatusCode::BAD_REQUEST,
                        StaticError::Forbidden => http::StatusCode::FORBIDDEN,
                        StaticError::NotFound => http::StatusCode::NOT_FOUND,
                        StaticError::Io(_) => http::StatusCode::INTERNAL_SERVER_ERROR,
                    },
                    http::HeaderMap::new(),
                )
                .await?;

                return Ok(true);
            }
        };

        match static_resource {
            StaticResource::RedirectToSlash => {
                let mut headers = http::HeaderMap::new();
                let mut redirect_to = raw_path;
                redirect_to.push('/');

                if let Some(query) = query {
                    redirect_to.push('?');
                    redirect_to.push_str(&query);
                }

                headers.insert(
                    http::header::LOCATION,
                    http::HeaderValue::from_str(&redirect_to)
                        .map_err(|e| ProxyError::InternalError(e.to_string()))?,
                );

                self.write_direct_response(
                    session,
                    ctx,
                    ProxyResponse {
                        status: http::StatusCode::PERMANENT_REDIRECT,
                        headers,
                        body: None,
                    },
                )
                .await?;

                Ok(true)
            }
            StaticResource::Listing { entries } => {
                let escape = |text: &str| {
                    text.replace('&', "&amp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;")
                        .replace('"', "&quot;")
                };
                let title = escape(&raw_path);
                let mut body = format!(
                    "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>Index of {title}</title></head>\n<body><h1>Index of {title}</h1>\n<ul>\n"
                );

                for entry in &entries {
                    let slash = if entry.is_dir { "/" } else { "" };

                    body.push_str(&format!(
                        "<li><a href=\"{}{slash}\">{}{slash}</a></li>\n",
                        urlencoding::encode(&entry.name),
                        escape(&entry.name)
                    ));
                }

                body.push_str("</ul>\n</body></html>\n");

                let mut headers = http::HeaderMap::new();

                headers.insert(
                    http::header::CONTENT_TYPE,
                    http::HeaderValue::from_static("text/html; charset=utf-8"),
                );

                self.write_direct_response(
                    session,
                    ctx,
                    ProxyResponse {
                        status: http::StatusCode::OK,
                        headers,
                        body: Some(bytes::Bytes::from(body)),
                    },
                )
                .await?;

                Ok(true)
            }
            StaticResource::File {
                path,
                file,
                metadata,
            } => {
                self.serve_static_file(session, ctx, path, file, metadata)
                    .await
            }
        }
    }
}
