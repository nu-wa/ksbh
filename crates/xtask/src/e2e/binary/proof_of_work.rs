//! What a proof-of-work solution is and is not good for.

use ::std::time::Duration;

use sha2::{Digest, Sha256};

use super::client::Client;

const HOST: &str = "pow.test";

/// The challenge in a challenge page.
fn challenge_in(body: &str) -> anyhow::Result<String> {
    let start = body
        .find("name=\"challenge\" value=\"")
        .ok_or_else(|| anyhow::anyhow!("no challenge in the page"))?;
    #[expect(
        clippy::string_slice,
        reason = "the offset is the length of the ASCII needle found above"
    )]
    let rest = &body[start + 24..];
    let end = rest.find('"').unwrap_or(rest.len());
    #[expect(
        clippy::string_slice,
        reason = "end is the index of an ASCII quote or the string length"
    )]
    Ok(rest[..end].to_string())
}

/// The callback URL that submits a solution of `challenge`.
fn solution(challenge: &str, redirect_to: &str) -> anyhow::Result<String> {
    let difficulty: usize = challenge
        .split('.')
        .nth(1)
        .and_then(|part| part.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("no difficulty in {challenge}"))?;
    let nonce = (0u64..)
        .find(|nonce| {
            let hash = Sha256::digest(format!("{challenge}{nonce}"));
            let zeroes = hash
                .iter()
                .flat_map(|byte| [byte >> 4, byte & 0xf])
                .take_while(|digit| *digit == 0)
                .count();
            zeroes >= difficulty
        })
        .ok_or_else(|| anyhow::anyhow!("no solution"))?;
    Ok(format!(
        "/pow?challenge={challenge}&nonce={nonce}&redirect_to={redirect_to}"
    ))
}

pub async fn run(client: &Client) -> anyhow::Result<()> {
    let address = "198.24.1.1";
    let page = client.get(HOST, address, "/", None).await?;
    anyhow::ensure!(
        page.status == 401,
        "a new client got {} instead of a challenge",
        page.status
    );
    let cookie = page
        .cookie
        .clone()
        .ok_or_else(|| anyhow::anyhow!("no session cookie"))?;
    let url = solution(&challenge_in(&page.body)?, "/")?;

    let elsewhere = client.get(HOST, "198.25.1.1", &url, None).await?;
    anyhow::ensure!(
        elsewhere.status == 400,
        "a solution from another address got {}",
        elsewhere.status
    );
    println!("  ok  a solution is rejected from an address it was not issued to");

    let solved = client.get(HOST, address, &url, Some(&cookie)).await?;
    anyhow::ensure!(
        solved.status == 302,
        "a valid solution got {}",
        solved.status
    );
    let through = client.get(HOST, address, "/", Some(&cookie)).await?;
    anyhow::ensure!(
        through.status == 200,
        "a client with a pass got {}",
        through.status
    );
    println!("  ok  solving the challenge lets the session through");

    let with_junk = format!("ksbh=junk; {cookie}; ksbh=more-junk");
    let through = client.get(HOST, address, "/", Some(&with_junk)).await?;
    anyhow::ensure!(
        through.status == 200,
        "a pass next to planted cookies of the same name got {}",
        through.status
    );
    println!("  ok  cookies planted under the session cookie's name do not lock a user out");

    let http = reqwest::Client::new();
    let send = |method: reqwest::Method, websocket: bool, cookie: Option<String>| {
        let url = format!("http://127.0.0.1:{}/", super::PORT);
        let mut request = http
            .request(method, url)
            .header("host", HOST)
            .header("x-forwarded-for", address);
        if websocket {
            request = request.header("upgrade", "websocket");
        }
        if let Some(cookie) = cookie {
            request = request.header("cookie", cookie);
        }
        request.send()
    };
    for (method, websocket) in [
        (reqwest::Method::POST, false),
        (reqwest::Method::PUT, false),
        (reqwest::Method::DELETE, false),
        (reqwest::Method::GET, true),
    ] {
        let response = send(method.clone(), websocket, None).await?;
        anyhow::ensure!(
            response.status() == 403,
            "{method} (websocket: {websocket}) without a solved challenge got {}",
            response.status()
        );
    }
    let posted = send(reqwest::Method::POST, false, Some(cookie.clone())).await?;
    anyhow::ensure!(
        posted.status() == 200,
        "a POST with a solved challenge got {}",
        posted.status()
    );
    println!("  ok  POSTs and websockets need a solved challenge too");

    let replay = client.get(HOST, address, &url, None).await?;
    anyhow::ensure!(
        replay.status == 400,
        "a replayed solution got {}",
        replay.status
    );
    println!("  ok  a solution works once");

    for target in ["https://evil.example", "//evil.example", "/%5Cevil.example"] {
        tokio::time::sleep(Duration::from_millis(5)).await;
        let page = client.get(HOST, address, "/", None).await?;
        let url = solution(&challenge_in(&page.body)?, target)?;
        let response = client.get(HOST, address, &url, None).await?;
        anyhow::ensure!(
            response.location.as_deref() == Some("/"),
            "redirect_to={target} redirected to {:?}",
            response.location
        );
    }
    println!("  ok  a solution cannot redirect to another site");

    // A browser replaces the query string of a GET form's action with the form's fields, so the
    // page to return to has to be one of the fields.
    let page = client.get(HOST, address, "/dashboard?tab=2", None).await?;
    let field = "name=\"redirect_to\" value=\"";
    let value = page
        .body
        .split_once(field)
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(value, _)| value.replace('?', "%3F").replace('=', "%3D"))
        .ok_or_else(|| anyhow::anyhow!("the challenge form has no redirect_to field"))?;
    let url = solution(&challenge_in(&page.body)?, &value)?;
    let response = client.get(HOST, address, &url, None).await?;
    anyhow::ensure!(
        response.location.as_deref() == Some("/dashboard?tab=2"),
        "solving from /dashboard?tab=2 redirected to {:?}",
        response.location
    );
    println!("  ok  solving the challenge returns to the page that was asked for");

    let strict = "strict.test";
    let strict_address = "198.26.1.1";
    let page = client.get(strict, strict_address, "/", None).await?;
    let url = solution(&challenge_in(&page.body)?, "/")?;
    for (env, expected) in [("", 403), ("&env=webdriver", 403), ("&env=ok", 302)] {
        let response = client
            .get(strict, strict_address, &format!("{url}{env}"), None)
            .await?;
        anyhow::ensure!(
            response.status == expected,
            "browser checks with `{env}` got {}",
            response.status
        );
    }
    println!("  ok  with browser_checks on, a solution from an automated browser is refused");

    for n in 1..=250 {
        let stolen = format!("10.{}.{}.1", 60 + n / 200, n % 200);
        client.get(HOST, &stolen, "/", Some(&cookie)).await?;
    }
    let shared = client.get(HOST, "10.99.99.1", "/", Some(&cookie)).await?;
    anyhow::ensure!(
        shared.status == 403,
        "a pass shared by 250 addresses got {}",
        shared.status
    );
    println!("  ok  a pass shared with 250 addresses stops working");

    Ok(())
}
