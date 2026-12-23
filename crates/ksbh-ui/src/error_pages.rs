#[derive(askama::Template)]
#[template(path = "pages/error.html")]
struct ErrorTemplate<'a> {
    inline_css: &'a str,
    city_js: &'a str,
    status_code: &'a str,
    title: &'a str,
    message: &'a str,
    host: &'a str,
    /// The windows of the city go out.
    is_server_error: bool,
    /// Shows where the request stopped: browser, ksbh, backend.
    origin_failed: bool,
    can_retry: bool,
}

pub fn render_error_page_html(page: &str, host: &str) -> Option<String> {
    let (title, message) = match page {
        "400" => Some((
            "Bad Request",
            "The server could not understand this request. Check the address and try again.",
        )),
        "401" => Some(("Unauthorized", "You need to sign in to see this page.")),
        "403" => Some(("Forbidden", "You do not have access to this page.")),
        "404" => Some((
            "Not Found",
            "There is nothing at this address. It may have moved, or the link is wrong.",
        )),
        "405" => Some((
            "Method Not Allowed",
            "This address does not accept this kind of request.",
        )),
        "500" => Some((
            "Internal Server Error",
            "Something went wrong on the server. Try again in a moment.",
        )),
        "502" => Some((
            "Bad Gateway",
            "The server behind this site did not give a valid answer. Try again in a moment.",
        )),
        "429" => Some((
            "Too Many Requests",
            "You sent a lot of requests in a short time. Wait a moment, then try again.",
        )),
        "503" => Some((
            "Service Unavailable",
            "This site cannot take requests right now. Try again in a moment.",
        )),
        "504" => Some((
            "Gateway Timeout",
            "The server behind this site took too long to answer. Try again in a moment.",
        )),
        _ => {
            let status = page.parse::<u16>().ok()?;
            if !(400..=599).contains(&status) {
                return None;
            }
            Some(("Request Failed", "This request could not be completed."))
        }
    }?;
    let is_server_error = page.starts_with('5');
    askama::Template::render(&ErrorTemplate {
        inline_css: crate::PAGE_CSS,
        city_js: crate::CITY_JS,
        status_code: page,
        title,
        message,
        host,
        is_server_error,
        origin_failed: matches!(page, "502" | "504"),
        can_retry: is_server_error || page == "429",
    })
    .ok()
}
