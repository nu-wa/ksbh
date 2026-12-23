pub struct ListingEntry {
    pub name: String,
    /// Percent-encoded, with a trailing slash for a folder.
    pub href: String,
    pub is_dir: bool,
}

#[derive(askama::Template)]
#[template(path = "pages/listing.html")]
struct ListingTemplate<'a> {
    inline_css: &'a str,
    host: &'a str,
    path: &'a str,
    entries: &'a [ListingEntry],
}

pub fn render_listing_html(
    host: &str,
    path: &str,
    entries: &[ListingEntry],
) -> Result<String, askama::Error> {
    askama::Template::render(&ListingTemplate {
        inline_css: crate::PAGE_CSS,
        host,
        path,
        entries,
    })
}
