//! Regression tests for the second security pass.

use ::std::time::Duration;

use super::{client::Client, oidc, paths};

pub async fn run(client: &Client) -> anyhow::Result<()> {
    let limit = "limit.test";

    // What a load balancer forwards when the client sent `X-Forwarded-For: garbage`.
    let mut limited = false;
    for _ in 0..400 {
        let response = client
            .get(limit, "garbage, 198.30.1.1:51234", "/", None)
            .await?;
        limited |= response.status == 429;
    }
    let same = client.get(limit, "198.30.1.1", "/", None).await?;
    let other = client.get(limit, "198.32.1.1", "/", None).await?;
    anyhow::ensure!(
        limited && same.status == 429 && other.status == 200,
        "a junk X-Forwarded-For entry hid the client: {limited}, {}, {}",
        same.status,
        other.status
    );
    println!("  ok  a junk X-Forwarded-For entry and a port do not hide the client's address");

    let office = "198.31.1.1";
    let mut sessions = Vec::new();
    for _ in 0..10 {
        let first = client.get(limit, office, "/", None).await?;
        sessions.push(
            first
                .cookie
                .ok_or_else(|| anyhow::anyhow!("no session cookie was set"))?,
        );
    }
    let mut limited = false;
    for session in sessions.iter().cycle().take(2500) {
        limited |= client.get(limit, office, "/", Some(session)).await?.status == 429;
        if limited {
            break;
        }
    }
    anyhow::ensure!(limited, "rotating 10 session cookies was never limited");
    println!("  ok  rotating session cookies does not get around the rate limit");

    let host = oidc::REFRESH_HOST;
    let address = "198.33.1.1";
    let first = client.get(host, address, "/private", None).await?;
    let callback = oidc::sign_in(&first.location.unwrap_or_default()).await?;
    let done = client
        .get(host, address, &callback, first.cookie.as_deref())
        .await?;
    let Some(signed_in) = done.cookie else {
        anyhow::bail!("signing in answered {}: {}", done.status, done.body);
    };
    for round in 1..=2 {
        tokio::time::sleep(Duration::from_secs(4)).await;
        let after = client
            .get(host, address, "/private", Some(&signed_in))
            .await?;
        anyhow::ensure!(
            after.status == 200,
            "after the sign-in expired {round} time(s), with enable_refresh, the user got {} to {:?}",
            after.status,
            after.location
        );
    }
    println!("  ok  oidc: an expired sign-in is renewed with the refresh token");

    let host = oidc::EXPIRING_HOST;
    let first = client.get(host, address, "/private", None).await?;
    let callback = oidc::sign_in(&first.location.unwrap_or_default()).await?;
    let done = client
        .get(host, address, &callback, first.cookie.as_deref())
        .await?;
    let Some(signed_in) = done.cookie else {
        anyhow::bail!("signing in answered {}: {}", done.status, done.body);
    };
    tokio::time::sleep(Duration::from_secs(4)).await;
    let after = client
        .get(host, address, "/private", Some(&signed_in))
        .await?;
    anyhow::ensure!(
        after.status == 302,
        "a sign-in past its lifetime, without refresh, got {}",
        after.status
    );
    println!("  ok  oidc: without refresh, a sign-in ends after its lifetime");

    let session = client.get(paths::HOST, address, "/", None).await?;
    let Some(session) = session.cookie else {
        anyhow::bail!("setup: no session cookie");
    };
    let response = client
        .get(paths::HOST, address, "/plant", Some(&session))
        .await?;
    anyhow::ensure!(
        response.status == 200 && response.cookie.as_deref() == Some("app=kept"),
        "a backend's Set-Cookie for the session cookie reached the client: {:?}",
        response.cookie
    );
    println!("  ok  a backend cannot set the session cookie");

    Ok(())
}
