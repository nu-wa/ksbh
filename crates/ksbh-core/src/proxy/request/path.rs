//! One spelling per request path.
//!
//! Routes decide which modules run, so KSBH and the backend must agree on what a path is. The path
//! is normalized before anything reads it, and the normalized path is what the backend receives.

use ::std::borrow::Cow;

use crate::routing::{RouteRequest, RouteTable};

/// Backends disagree on what some paths mean: an encoded slash or a backslash may be `/`, an
/// encoded character may be the character, and Tomcat drops `;...` from each segment, so
/// `/x/..;/admin` is `/admin` there. Such a path is fine as long as every reading is the same
/// route, and refused when one would skip modules.
pub(crate) fn is_ambiguous(routes: &RouteTable, request: &RouteRequest) -> bool {
    let path = request.path;
    if !path.contains(['\\', ';', '%']) {
        return false;
    }

    // Decodes the escapes `wanted` picks. A separator written as an escape becomes `/`.
    let decode = |path: &str, wanted: fn(u8) -> bool| {
        let mut pieces = path.split('%');
        let mut decoded = pieces.next().unwrap_or_default().as_bytes().to_vec();
        for piece in pieces {
            match piece
                .get(..2)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                .filter(|byte| wanted(*byte))
            {
                Some(byte) => {
                    decoded.push(if byte == b'\\' { b'/' } else { byte });
                    decoded.extend_from_slice(piece.as_bytes().get(2..).unwrap_or_default());
                }
                None => {
                    decoded.push(b'%');
                    decoded.extend_from_slice(piece.as_bytes());
                }
            }
        }
        String::from_utf8_lossy(&decoded).into_owned()
    };

    // A backend may apply any of these, in any order, so every combination is a reading. Two
    // rounds cover the orders that differ.
    let mut readings = vec![path.to_string()];
    for step in [0, 1, 2, 3, 0, 1, 2, 3] {
        for index in 0..readings.len() {
            let Some(reading) = readings.get(index) else {
                continue;
            };
            let next = match step {
                0 => decode(reading, |byte| matches!(byte, b'/' | b'\\')),
                1 => decode(reading, |byte| {
                    !matches!(byte, b'/' | b'\\' | b'%' | b'?' | b'#')
                }),
                2 => reading.replace('\\', "/"),
                _ => reading
                    .split('/')
                    .map(|segment| segment.split(';').next().unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join("/"),
            };
            if !readings.contains(&next) {
                readings.push(next);
            }
        }
    }

    let matched_route = routes.find(request);
    readings.iter().skip(1).any(|reading| {
        let other_route = normalize(reading).and_then(|other| {
            routes.find(&RouteRequest {
                path: &other,
                ..*request
            })
        });
        match (&matched_route, &other_route) {
            (Some(left), Some(right)) => !::std::sync::Arc::ptr_eq(left, right),
            (None, None) => false,
            _ => true,
        }
    })
}

/// Decodes percent-encoded unreserved characters, writes the other escapes in upper case, encodes
/// spaces, control and non-ASCII bytes, resolves `.` and `..`, and merges repeated slashes. Returns `None` for a percent sign that does not start a valid escape.
pub(crate) fn normalize(path: &str) -> Option<Cow<'_, str>> {
    // Most paths with a `%` or a dot in them are already in their final form.
    let rewrites = path.contains("//")
        || path.bytes().any(|byte| !byte.is_ascii_graphic())
        || path.split('/').any(|segment| matches!(segment, "." | ".."))
        || path.split('%').skip(1).any(|piece| {
            let escaped = piece
                .get(..2)
                .filter(|hex| {
                    hex.bytes()
                        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'A'..=b'F'))
                })
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            escaped.is_none_or(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
            })
        });
    if !path.starts_with('/') || !rewrites {
        return Some(Cow::Borrowed(path));
    }

    let mut decoded = String::with_capacity(path.len());
    let mut pieces = path.split('%');
    decoded.push_str(pieces.next().unwrap_or_default());
    for piece in pieces {
        let hex = piece.get(..2)?;
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let byte = u8::from_str_radix(hex, 16).ok()?;
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            decoded.push(char::from(byte));
        } else {
            decoded.push('%');
            decoded.push_str(&hex.to_ascii_uppercase());
        }
        decoded.push_str(piece.get(2..)?);
    }

    let mut segments = Vec::new();
    let mut directory = false;
    for segment in decoded.split('/') {
        directory = matches!(segment, "" | "." | "..");
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            segment => segments.push(segment),
        }
    }

    let mut normalized = String::with_capacity(decoded.len());
    for segment in &segments {
        normalized.push('/');
        for character in segment.chars() {
            if character.is_ascii_graphic() {
                normalized.push(character);
                continue;
            }
            for byte in character.encode_utf8(&mut [0; 4]).bytes() {
                normalized.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    if directory || segments.is_empty() {
        normalized.push('/');
    }

    Some(Cow::Owned(normalized))
}

#[cfg(test)]
mod tests {
    use ::std::sync::Arc;

    use crate::routing::{
        HostMatch, MatchedRoute, ModuleChain, PathType, Route, RouteRequest, RouteTable,
        RouteTarget,
    };

    use super::{is_ambiguous, normalize};

    #[test]
    fn every_reading_of_a_path_must_be_one_route() {
        let routes = RouteTable::new(
            ["/", "/admin", "/@internal", "/caf%C3%A9"]
                .into_iter()
                .map(|path| {
                    let matched_route = Arc::new(MatchedRoute {
                        target: RouteTarget::Static {
                            list_directory: None,
                        },
                        module_chain: ModuleChain::default(),
                        https_redirect: None,
                        compression: None,
                        filters: crate::routing::RouteFilters::default(),
                        path: path.to_string(),
                    });
                    let route = Route {
                        patterns: Default::default(),
                        path: path.to_string(),
                        path_type: PathType::Prefix,
                        scheme: crate::routing::RouteScheme::Any,
                        conditions: Default::default(),
                        matched_route,
                    };
                    (HostMatch::Any, route)
                })
                .collect(),
            None,
        );
        let headers = http::HeaderMap::new();
        let request = |path| RouteRequest {
            host: "h.test",
            path,
            secure: false,
            method: &http::Method::GET,
            headers: &headers,
            query: None,
        };

        for path in [
            "/x/..;/admin",
            "/x%2Fy/..;/admin",
            "/x%2Fy\\..\\admin",
            "/x%3B/..;/admin",
            "/%40internal",
            "/x%2F..%2F%40internal",
        ] {
            assert!(is_ambiguous(&routes, &request(path)), "{path}");
        }
        for path in [
            "/group%2Fproject",
            "/admin/x;v=1",
            "/caf%C3%A9%20menu",
            "/caf%C3%A9",
            "/%40other",
            "/100%25",
        ] {
            assert!(!is_ambiguous(&routes, &request(path)), "{path}");
        }
    }

    #[test]
    fn spellings_of_one_path_become_that_path() {
        for spelling in [
            "/admin",
            "//admin",
            "/./admin",
            "/x/../admin",
            "/../admin",
            "/%61dmin",
            "/x/%2e%2e/admin",
            "/x/.%2E/admin",
            "/x/y/../../admin",
        ] {
            assert_eq!(normalize(spelling).as_deref(), Some("/admin"), "{spelling}");
        }
    }

    #[test]
    fn a_trailing_slash_is_kept() {
        assert_eq!(normalize("/a//b/").as_deref(), Some("/a/b/"));
        assert_eq!(normalize("/a/b/.").as_deref(), Some("/a/b/"));
        assert_eq!(normalize("/a/b/..").as_deref(), Some("/a/"));
        assert_eq!(normalize("/..").as_deref(), Some("/"));
        assert_eq!(normalize("//").as_deref(), Some("/"));
    }

    #[test]
    fn what_is_not_ambiguous_is_left_alone() {
        for path in [
            "/",
            "*",
            "/.well-known/acme-challenge/token",
            "/file..txt",
            "/group%2Fproject",
            "/caf%C3%A9%20menu",
            "/a%2525",
        ] {
            assert_eq!(normalize(path).as_deref(), Some(path), "{path}");
        }
    }

    #[test]
    fn equivalent_encodings_get_one_spelling() {
        assert_eq!(normalize("/a%2fb").as_deref(), Some("/a%2Fb"));
        assert_eq!(
            normalize("/café menu").as_deref(),
            Some("/caf%C3%A9%20menu")
        );
        assert_eq!(normalize("/caf%c3%a9").as_deref(), Some("/caf%C3%A9"));
    }

    #[test]
    fn broken_escapes_are_refused() {
        for path in ["/bad%zz", "/bad%", "/bad%4", "/%%36%31dmin", "/bad%+1"] {
            assert_eq!(normalize(path), None, "{path}");
        }
    }
}
