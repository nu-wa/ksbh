/// A route's CORS policy, from the Gateway API `CORS` filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cors {
    /// `*`, an origin, or an origin whose host starts with `*.`.
    pub allow_origins: Vec<String>,
    pub allow_credentials: bool,
    /// `*` allows every method.
    pub allow_methods: Vec<String>,
    /// `*` allows every header.
    pub allow_headers: Vec<String>,
    pub expose_headers: Vec<String>,
    /// Seconds a client may cache a preflight answer.
    pub max_age: Option<u32>,
}

impl Cors {
    /// Whether `origin` is one of the allowed origins. A `*.` host prefix
    /// matches one or more labels.
    pub fn allows(&self, origin: &str) -> bool {
        self.allow_origins.iter().any(|allowed| {
            if allowed == "*" || allowed == origin {
                return true;
            }

            let Some((scheme, host)) = allowed.split_once("://") else {
                return false;
            };
            let Some(suffix) = host.strip_prefix('*') else {
                return false;
            };

            origin
                .strip_prefix(scheme)
                .and_then(|rest| rest.strip_prefix("://"))
                .is_some_and(|rest| rest.len() > suffix.len() && rest.ends_with(suffix))
        })
    }

    /// The headers every answer to a request from an allowed `origin` gets.
    /// The origin is always echoed, which is valid with credentials too.
    pub fn response_headers(&self, origin: &str) -> Vec<(&'static str, String)> {
        let mut headers = vec![
            ("access-control-allow-origin", origin.to_string()),
            ("vary", "Origin".to_string()),
        ];

        if self.allow_credentials {
            headers.push(("access-control-allow-credentials", "true".to_string()));
        }

        if !self.expose_headers.is_empty() {
            headers.push((
                "access-control-expose-headers",
                self.expose_headers.join(", "),
            ));
        }

        headers
    }

    /// The headers of the answer to a preflight request. `*` lists echo what
    /// the client asked for, as they must with credentials.
    pub fn preflight_headers(
        &self,
        origin: &str,
        request_method: &str,
        request_headers: Option<&str>,
    ) -> Vec<(&'static str, String)> {
        let mut headers = self.response_headers(origin);

        let methods = if self.allow_methods.iter().any(|method| method == "*") {
            request_method.to_string()
        } else {
            self.allow_methods.join(", ")
        };
        if !methods.is_empty() {
            headers.push(("access-control-allow-methods", methods));
        }

        let allowed_headers = if self.allow_headers.iter().any(|header| header == "*") {
            request_headers.unwrap_or_default().to_string()
        } else {
            self.allow_headers.join(", ")
        };
        if !allowed_headers.is_empty() {
            headers.push(("access-control-allow-headers", allowed_headers));
        }

        if let Some(max_age) = self.max_age {
            headers.push(("access-control-max-age", max_age.to_string()));
        }

        headers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_match_exactly_or_by_wildcard_host() {
        let cors = Cors {
            allow_origins: vec![
                "https://www.foo.com".to_string(),
                "https://*.bar.com".to_string(),
            ],
            ..Cors::default()
        };

        assert!(cors.allows("https://www.foo.com"));
        assert!(cors.allows("https://www.bar.com"));
        assert!(cors.allows("https://xpto.www.bar.com"));
        assert!(!cors.allows("https://bar.com"));
        assert!(!cors.allows("http://www.bar.com"));
        assert!(!cors.allows("https://foobar.com"));
    }

    #[test]
    fn wildcard_lists_echo_the_request_in_a_preflight_answer() {
        let cors = Cors {
            allow_origins: vec!["*".to_string()],
            allow_methods: vec!["*".to_string()],
            allow_headers: vec!["*".to_string()],
            allow_credentials: true,
            ..Cors::default()
        };
        let headers = cors.preflight_headers("https://a.com", "PUT", Some("x-a, x-b"));

        assert!(headers.contains(&("access-control-allow-methods", "PUT".to_string())));
        assert!(headers.contains(&("access-control-allow-headers", "x-a, x-b".to_string())));
        assert!(headers.contains(&("access-control-allow-credentials", "true".to_string())));
    }
}
