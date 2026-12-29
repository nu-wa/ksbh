//! A module that answers an error with no body gets the built-in error page.

use super::client::Client;

pub async fn run(client: &Client) -> anyhow::Result<()> {
    // The scanner blocks a client that probes paths that do not exist.
    for n in 0..12 {
        client
            .get("scan.test", "198.40.1.1", &format!("/missing/{n}"), None)
            .await?;
    }
    let blocked = client.get("scan.test", "198.40.1.1", "/", None).await?;
    anyhow::ensure!(
        blocked.status == 403
            && blocked.body.contains("<html")
            && blocked.body.contains("Forbidden"),
        "a blocked scanner got {} {:?}",
        blocked.status,
        blocked.body.chars().take(80).collect::<String>()
    );
    println!("  ok  error pages: a module's 403 is the built-in page");

    let mut limited = None;
    for _ in 0..400 {
        let response = client.get("limit.test", "198.41.1.1", "/", None).await?;
        if response.status == 429 {
            limited = Some(response);
            break;
        }
    }
    let limited = limited.ok_or_else(|| anyhow::anyhow!("the rate limit never answered 429"))?;
    anyhow::ensure!(
        limited.body.contains("<html") && limited.body.contains("Too Many Requests"),
        "a rate limited client got {:?}",
        limited.body.chars().take(80).collect::<String>()
    );
    println!("  ok  error pages: a module's 429 is the built-in page");
    Ok(())
}
