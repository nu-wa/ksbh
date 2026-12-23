use ::std::path::PathBuf;

use pingora::prelude::Session;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::proxy::{ProxyContext, ProxyError, ProxyResponse};

use super::super::static_validators::RequestedRange;

impl super::super::ProxyService {
    pub(super) async fn serve_static_file(
        &self,
        session: &mut Session,
        ctx: &mut ProxyContext,
        path: PathBuf,
        mut file: tokio::fs::File,
        metadata: ::std::fs::Metadata,
    ) -> Result<bool, ProxyError> {
        let Some(request) = ctx.request.as_ref() else {
            return Err(ProxyError::InternalError(
                "static response requires a normalized request".to_string(),
            ));
        };
        let method = &request.method.clone();
        let request_headers = &request.headers.clone();

        let mut headers = http::HeaderMap::new();
        let mime = mime_guess::from_path(&path).first_or_octet_stream();
        let content_type = if mime.type_() == mime_guess::mime::TEXT
            || matches!(
                mime.essence_str(),
                "application/json" | "application/javascript"
            ) {
            format!("{}; charset=utf-8", mime.essence_str())
        } else {
            mime.essence_str().to_string()
        };
        let modified = metadata.modified().map_err(|error| {
            ProxyError::InternalError(format!(
                "failed to read static file modification time: {error}"
            ))
        })?;
        let timestamp = match modified.duration_since(::std::time::UNIX_EPOCH) {
            Ok(duration) => {
                format!("{:x}-{:x}", duration.as_secs(), duration.subsec_nanos())
            }
            Err(e) => {
                let duration = e.duration();

                format!("n{:x}-{:x}", duration.as_secs(), duration.subsec_nanos())
            }
        };

        let etag = format!("W/\"{:x}-{timestamp}\"", metadata.len());
        let last_modified = httpdate::fmt_http_date(modified);
        let modified_http_time = httpdate::parse_http_date(&last_modified).map_err(|error| {
            ProxyError::InternalError(format!(
                "failed to canonicalize static modification time: {error}"
            ))
        })?;
        headers.insert(
            http::header::ETAG,
            http::HeaderValue::from_str(&etag)
                .map_err(|error| ProxyError::InternalError(error.to_string()))?,
        );
        headers.insert(
            http::header::LAST_MODIFIED,
            http::HeaderValue::from_str(&last_modified)
                .map_err(|error| ProxyError::InternalError(error.to_string()))?,
        );
        headers.insert(
            http::header::ACCEPT_RANGES,
            http::HeaderValue::from_static("bytes"),
        );
        headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_str(&content_type)
                .map_err(|e| ProxyError::InternalError(e.to_string()))?,
        );

        let not_modified = Self::static_not_modified(request_headers, &etag, modified_http_time);

        if not_modified {
            self.write_direct_response(
                session,
                ctx,
                ProxyResponse {
                    status: http::StatusCode::NOT_MODIFIED,
                    headers,
                    body: None,
                },
            )
            .await?;

            return Ok(true);
        }

        let requested_range = if *method == http::Method::GET {
            Self::requested_range(request_headers, metadata.len())
        } else {
            RequestedRange::Full
        };

        let (status, start, content_length) = match requested_range {
            RequestedRange::Full => (http::StatusCode::OK, 0, metadata.len()),
            RequestedRange::Partial { start, end } => {
                let content_length = end - start + 1;

                headers.insert(
                    http::header::CONTENT_RANGE,
                    http::HeaderValue::from_str(&format!("bytes {start}-{end}/{}", metadata.len()))
                        .map_err(|error| ProxyError::InternalError(error.to_string()))?,
                );

                (http::StatusCode::PARTIAL_CONTENT, start, content_length)
            }
            RequestedRange::Unsatisfiable => {
                headers.insert(
                    http::header::CONTENT_RANGE,
                    http::HeaderValue::from_str(&format!("bytes */{}", metadata.len()))
                        .map_err(|error| ProxyError::InternalError(error.to_string()))?,
                );

                self.write_error_response(
                    session,
                    ctx,
                    http::StatusCode::RANGE_NOT_SATISFIABLE,
                    headers,
                )
                .await?;

                return Ok(true);
            }
        };

        headers.insert(
            http::header::CONTENT_LENGTH,
            http::HeaderValue::from_str(&content_length.to_string())
                .map_err(|error| ProxyError::InternalError(error.to_string()))?,
        );

        if start != 0 {
            file.seek(std::io::SeekFrom::Start(start))
                .await
                .map_err(|error| {
                    ProxyError::InternalError(format!("failed to seek static file: {error}"))
                })?;
        }

        let end_at_headers = *method == http::Method::HEAD || content_length == 0;

        let headers = self.finalize_response_header(ctx, status, &headers).await?;
        super::super::leave_uncompressed(session, &headers);

        session
            .write_response_header(Box::new(headers), end_at_headers)
            .await?;

        if end_at_headers {
            return Ok(true);
        }

        // On the heap: as an array it would be part of the future, which is allocated for
        // every request, static or not.
        let mut buffer = vec![0_u8; 64 * 1024];
        let mut remaining = content_length;

        while remaining > 0 {
            let wanted = remaining.min(buffer.len() as u64) as usize;

            #[expect(
                clippy::indexing_slicing,
                reason = "wanted is capped at the buffer length"
            )]
            let read = match file.read(&mut buffer[..wanted]).await {
                Ok(0) => {
                    tracing::error!(
                        remaining,
                        "static file became shorter after response headers were sent"
                    );
                    return Ok(true);
                }
                Ok(read) => read,
                Err(error) => {
                    tracing::error!(?error, "failed to read static file");
                    return Ok(true);
                }
            };

            remaining -= read as u64;

            #[expect(clippy::indexing_slicing, reason = "read is at most the buffer length")]
            if let Err(error) = session
                .write_response_body(
                    Some(bytes::Bytes::copy_from_slice(&buffer[..read])),
                    remaining == 0,
                )
                .await
            {
                tracing::error!(?error, "failed to write static response body");
                return Ok(true);
            }
        }

        Ok(true)
    }
}
