//! Routes that name a module KSBH cannot run.

use super::client::Client;

pub async fn run(client: &Client) -> anyhow::Result<()> {
    for (host, expected, what) in [
        (
            "typo.test",
            503,
            "a route naming an undefined module answers 503",
        ),
        (
            "closed.test",
            503,
            "an unloaded fail-closed module answers 503",
        ),
        (
            "open.test",
            200,
            "an unloaded fail-open module lets the request through",
        ),
    ] {
        let response = client.get(host, "203.0.113.210", "/", None).await?;
        anyhow::ensure!(
            response.status == expected,
            "{host} answered {}, expected {expected}",
            response.status
        );
        println!("  ok  unavailable: {what}");
    }
    Ok(())
}
