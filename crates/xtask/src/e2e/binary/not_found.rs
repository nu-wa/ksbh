//! `proxy.not_found`: a GET that no route matches gets the configured page, with status 404.

use super::client::Client;

/// The host whose route serves the page.
pub const PAGE_HOST: &str = "notfound.test";
/// A host that routes `/app` only.
pub const PARTIAL_HOST: &str = "partial.test";

pub async fn run(client: &Client) -> anyhow::Result<()> {
    for (host, path, what) in [
        ("nobody.test", "/anything", "an unknown host"),
        (PARTIAL_HOST, "/other", "an unrouted path on a known host"),
    ] {
        let response = client.get(host, "203.0.113.220", path, None).await?;
        // The test backend answers `target=<path it was asked for>`.
        anyhow::ensure!(
            response.status == 404 && response.body.starts_with("target=/404"),
            "{host}{path} answered {} {:?}",
            response.status,
            response.body
        );
        println!("  ok  not found: {what} gets the configured page, with status 404");
    }

    let routed = client
        .get(PARTIAL_HOST, "203.0.113.220", "/app", None)
        .await?;
    anyhow::ensure!(
        routed.status == 200 && routed.body.starts_with("target=/app"),
        "{PARTIAL_HOST}/app answered {} {:?}",
        routed.status,
        routed.body
    );
    println!("  ok  not found: routed paths are unaffected");
    Ok(())
}
