pub(super) enum RequestedRange {
    Full,
    Partial { start: u64, end: u64 },
    Unsatisfiable,
}

impl super::ProxyService {
    pub(super) fn static_not_modified(
        request_headers: &http::HeaderMap,
        etag: &str,
        modified: std::time::SystemTime,
    ) -> bool {
        if request_headers.contains_key(http::header::IF_NONE_MATCH) {
            return request_headers
                .get_all(http::header::IF_NONE_MATCH)
                .iter()
                .filter_map(|value| value.to_str().ok())
                .flat_map(|value| value.split(','))
                // Weak comparison: `W/` does not count on either side.
                .any(|candidate| {
                    let candidate = candidate.trim();
                    candidate == "*"
                        || candidate.strip_prefix("W/").unwrap_or(candidate)
                            == etag.strip_prefix("W/").unwrap_or(etag)
                });
        }

        let mut values = request_headers
            .get_all(http::header::IF_MODIFIED_SINCE)
            .iter();

        let (Some(value), None) = (values.next(), values.next()) else {
            return false;
        };

        value
            .to_str()
            .ok()
            .and_then(|value| httpdate::parse_http_date(value).ok())
            .is_some_and(|date| modified <= date)
    }

    pub(super) fn requested_range(headers: &http::HeaderMap, file_length: u64) -> RequestedRange {
        if headers.contains_key(http::header::IF_RANGE) {
            return RequestedRange::Full;
        }

        if file_length == 0 {
            return RequestedRange::Full;
        }

        let mut values = headers.get_all(http::header::RANGE).iter();

        let (Some(value), None) = (values.next(), values.next()) else {
            return RequestedRange::Full;
        };

        let Ok(value) = value.to_str() else {
            return RequestedRange::Full;
        };

        let Some((unit, spec)) = value.trim().split_once('=') else {
            return RequestedRange::Full;
        };

        if !unit.eq_ignore_ascii_case("bytes") {
            return RequestedRange::Full;
        }

        let spec = spec.trim();

        if spec.contains(',') {
            return RequestedRange::Full;
        }

        let Some((start, end)) = spec.split_once('-') else {
            return RequestedRange::Full;
        };

        if start.is_empty() {
            let Ok(suffix_len) = end.parse::<u64>() else {
                return RequestedRange::Full;
            };

            if suffix_len == 0 {
                return RequestedRange::Unsatisfiable;
            }

            return RequestedRange::Partial {
                start: file_length.saturating_sub(suffix_len),
                end: file_length - 1,
            };
        }

        let Ok(start) = start.parse::<u64>() else {
            return RequestedRange::Full;
        };

        if start >= file_length {
            return RequestedRange::Unsatisfiable;
        }

        if end.is_empty() {
            return RequestedRange::Partial {
                start,
                end: file_length - 1,
            };
        }

        let Ok(end) = end.parse::<u64>() else {
            return RequestedRange::Full;
        };

        if end < start {
            return RequestedRange::Full;
        }

        RequestedRange::Partial {
            start,
            end: end.min(file_length - 1),
        }
    }
}
