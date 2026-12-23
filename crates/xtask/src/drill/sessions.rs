//! What session lookups cost Postgres.

use serde_json::json;
use testcontainers::{ContainerAsync, GenericImage};

use super::{
    env::{Env, get},
    services::{POSTGRES_URL, postgres},
};

/// A session id made up for a request without a cookie cannot have anything stored under it, so a
/// cookieless flood must not turn into a Postgres flood. A client with a cookie must still be looked
/// up.
pub async fn cookieless_requests() -> anyhow::Result<()> {
    let mut env = Env::new("cookieless-requests-skip-postgres").await?;
    let database = postgres().await?;
    env.vars
        .push(("KSBH__STORAGE__POSTGRES_URL", POSTGRES_URL.to_string()));
    env.vars
        .push(("KSBH__SESSIONS__COOKIE__KEY", "k".repeat(64)));
    env.start(&json!({
        "certificates": [],
        "modules": [{
            "name": "lookup", "type": "misbehave", "weight": 0, "capabilities": ["logging", "storage"],
            "config": { "mode": { "literal": "lookup" } },
        }],
        "ingresses": [Env::site("app.test", &["lookup"])],
    }))
    .await?;
    env.expect(60, "app.test", "/", "backend user=").await?;

    let first = get("app.test", "/", "").await?;
    let Some(cookie) = first.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("set-cookie")
            .then(|| value.split(';').next().map(str::trim))?
    }) else {
        anyhow::bail!("setup: ksbh set no session cookie");
    };

    for (headers, with_cookie) in [
        (String::new(), false),
        (format!("cookie: {cookie}\r\n"), true),
    ] {
        let before = reads(&database).await?;
        for _ in 0..50 {
            let response = get("app.test", "/", &headers).await?;
            anyhow::ensure!(
                response.contains("backend user="),
                "the site answered `{}`",
                response.lines().next().unwrap_or("nothing")
            );
        }
        let reads = reads(&database).await? - before;
        anyhow::ensure!(
            (reads > 0) == with_cookie,
            "50 requests {} a cookie: expected Postgres {} asked, it was read {reads} times",
            if with_cookie { "with" } else { "without" },
            if with_cookie { "to be" } else { "not to be" },
        );
    }
    Ok(())
}

/// How many times a stored value has been asked for, from the server's statement log.
async fn reads(container: &ContainerAsync<GenericImage>) -> anyhow::Result<usize> {
    let log = String::from_utf8_lossy(&container.stderr_to_vec().await?).into_owned();
    Ok(log.matches("SELECT value").count())
}
