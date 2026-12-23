//! Rate limiting and scan detection against the clients they exist to tell apart.

use super::client::Client;

pub async fn run(client: &Client) -> anyhow::Result<()> {
    let limit = "limit.test";
    let scan = "scan.test";

    // Twenty people behind one address, each with their own session, sending more in total than
    // one client is allowed.
    let office = "198.18.1.1";
    let mut sessions = Vec::new();
    for _ in 0..20 {
        let first = client.get(limit, office, "/", None).await?;
        sessions.push(
            first
                .cookie
                .ok_or_else(|| anyhow::anyhow!("no session cookie was set"))?,
        );
    }
    let mut refused = 0;
    for _ in 0..25 {
        for session in &sessions {
            let response = client.get(limit, office, "/", Some(session)).await?;
            refused += u32::from(response.status != 200);
        }
    }
    anyhow::ensure!(
        refused == 0,
        "office: {refused} of 500 requests were refused"
    );
    println!("  ok  20 people behind one office address are not limited");

    #[expect(clippy::indexing_slicing, reason = "test code, a panic is a failure")]
    let bad = sessions[0].clone();
    let mut limited = false;
    for _ in 0..400 {
        limited |= client.get(limit, office, "/", Some(&bad)).await?.status == 429;
        // Stop here: going on would use up what the office address has as a whole.
        if limited {
            break;
        }
    }
    anyhow::ensure!(limited, "a flooding session was never limited");
    #[expect(clippy::indexing_slicing, reason = "test code, a panic is a failure")]
    let colleague = client.get(limit, office, "/", Some(&sessions[1])).await?;
    anyhow::ensure!(
        colleague.status == 200,
        "a colleague got {}",
        colleague.status
    );
    println!("  ok  one flooding session in that office is limited, its colleagues are not");

    let busy = "198.18.77.1";
    let first = client.get("busy.test", busy, "/", None).await?;
    let session = first.cookie;
    for n in 0..1300 {
        let response = client
            .get("busy.test", busy, "/", session.as_deref())
            .await?;
        anyhow::ensure!(
            response.status == 200,
            "with limit 1500 and no address_limit, request {n} got {}",
            response.status
        );
    }
    println!("  ok  raising limit raises the default address limit with it");

    let mut limited = false;
    for _ in 0..400 {
        limited |= client.get(limit, "198.19.1.1", "/", None).await?.status == 429;
    }
    anyhow::ensure!(
        limited,
        "a client that never keeps its cookie was never limited"
    );
    println!("  ok  a bot that deletes its cookies is limited by address");

    let mut limited = false;
    for n in 1..=400 {
        let address = format!("2001:db8:1:1::{n:x}");
        limited |= client.get(limit, &address, "/", None).await?.status == 429;
    }
    anyhow::ensure!(limited, "rotating addresses inside a /64 was never limited");
    println!("  ok  a bot with a new IPv6 address per request, in one /64, is limited");

    let mut first_limited = None;
    // Counts halve every 10 seconds, so a slow machine needs more than 3000 requests to get there.
    for n in 1..=20_000 {
        let address = format!("2001:db8:2:{n:x}::1");
        if client.get(limit, &address, "/", None).await?.status == 429 {
            first_limited = Some(n);
            break;
        }
    }
    let first_limited = first_limited
        .ok_or_else(|| anyhow::anyhow!("rotating /64s inside a /48 was never limited"))?;
    anyhow::ensure!(
        first_limited > 1500,
        "the network limit fired after {first_limited} requests"
    );
    println!("  ok  a bot with a new /64 per request, in one /48, hits the network limit");

    for _ in 0..50 {
        client
            .get(scan, "198.20.1.1", "/missing/favicon.ico", None)
            .await?;
    }
    let response = client.get(scan, "198.20.1.1", "/", None).await?;
    anyhow::ensure!(
        response.status == 200,
        "a broken favicon got a client {}",
        response.status
    );
    println!("  ok  asking 50 times for one missing favicon is not a scan");

    for n in 0..12 {
        client
            .get(scan, "198.21.1.1", &format!("/missing/{n}"), None)
            .await?;
    }
    let response = client.get(scan, "198.21.1.1", "/", None).await?;
    anyhow::ensure!(response.status == 403, "a scanner got {}", response.status);
    let bystander = client.get(scan, "198.22.1.1", "/", None).await?;
    anyhow::ensure!(
        bystander.status == 200,
        "a bystander got {}",
        bystander.status
    );
    println!("  ok  a client probing paths that do not exist is blocked, others are not");

    for _ in 0..130 {
        let response = client.get(limit, "198.23.1.1", "/slow", None).await?;
        anyhow::ensure!(
            response.status == 200,
            "a user of a slow backend got {}",
            response.status
        );
    }
    println!("  ok  130 requests to a backend that takes 150 ms do not ban anyone");

    Ok(())
}
