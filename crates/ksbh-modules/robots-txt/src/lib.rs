//! robots.txt serving module.
//!
//! Serves static robots.txt content from the `content` config field.
//! Only responds to GET requests on `/robots.txt` path.
//! Returns Pass for all other requests.

pub fn process(
    _stage: ksbh_modules_sdk::RequestStage,
    ctx: ksbh_modules_sdk::ModuleContext,
) -> ksbh_modules_sdk::RequestResult {
    if should_serve(
        ctx.request_info.method,
        ctx.request_info.path,
        ctx.config.get("content").is_some(),
    ) && let Some(content) = ctx.config.get("content").copied()
    {
        return ksbh_modules_sdk::plain_text_response(http::StatusCode::OK, content);
    }

    Ok(ksbh_modules_sdk::ModuleResult::Pass)
}

/// Gate logic for the robots.txt hot path. Extracted from `process` so the
/// decision can be unit-tested and benchmarked without constructing a full
/// `ModuleContext` and the FFI plumbing that goes with it.
pub fn should_serve(method: &str, path: &str, has_content: bool) -> bool {
    method == "GET" && path == "/robots.txt" && has_content
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_robots_txt_for_get_with_content() {
        assert!(should_serve("GET", "/robots.txt", true));
    }

    #[test]
    fn does_not_serve_for_post() {
        assert!(!should_serve("POST", "/robots.txt", true));
    }

    #[test]
    fn does_not_serve_for_wrong_path() {
        assert!(!should_serve("GET", "/other.txt", true));
    }

    #[test]
    fn does_not_serve_when_no_content_configured() {
        assert!(!should_serve("GET", "/robots.txt", false));
    }
}

ksbh_modules_sdk::export_module!(
    process,
    ksbh_modules_sdk::module_definition!(
        "robots-dot-txt",
        [
            ksbh_modules_sdk::RequestStage::BeforeRouting,
            ksbh_modules_sdk::RequestStage::Request
        ]
    )
);
