//! The things KSBH depends on going away or being configured wrong: Postgres and the OIDC provider.

use ::std::time::Duration;

use serde_json::json;
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{ExecCommand, IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};

use super::env::{Env, get, port};
use crate::e2e::{
    binary::{client::Client, oidc},
    network::{on_loopback, published},
};

const POSTGRES_PORT: u16 = 22419;
pub const POSTGRES_URL: &str = "postgres://postgres:drill@127.0.0.1:22419/postgres";

/// Postgres on a fixed port, so it is the same one after the container restarts. It logs every
/// statement, so a drill can tell what KSBH asked.
pub async fn postgres() -> anyhow::Result<ContainerAsync<GenericImage>> {
    let container = GenericImage::new("postgres", "17-alpine")
        .with_wait_for(WaitFor::message_on_stderr("ready to accept connections"))
        .with_mapped_port(published(POSTGRES_PORT)?, 5432.tcp())
        .with_env_var("POSTGRES_PASSWORD", "drill")
        .with_cmd(["postgres", "-c", "log_statement=all"])
        .start()
        .await?;
    on_loopback(&container, POSTGRES_PORT, published(POSTGRES_PORT)?).await?;
    Ok(container)
}

async fn psql(container: &ContainerAsync<GenericImage>, sql: &str) -> anyhow::Result<String> {
    let command = ["psql", "-h", "127.0.0.1", "-U", "postgres", "-tAc", sql];
    let mut result = container.exec(ExecCommand::new(command)).await?;
    Ok(String::from_utf8_lossy(&result.stdout_to_vec().await?)
        .trim()
        .to_string())
}

const STORED: &str = "SELECT count(*) FROM ksbh_storage";

pub async fn postgres_loss() -> anyhow::Result<()> {
    let mut env = Env::new("postgres-loss").await?;
    let database = postgres().await?;
    env.vars
        .push(("KSBH__STORAGE__POSTGRES_URL", POSTGRES_URL.to_string()));
    // KSBH writes an entry to Postgres once it goes cold.
    env.vars.push(("KSBH__STORAGE__HOT_TTL", "2s".to_string()));
    env.vars
        .push(("KSBH__STORAGE__EXPIRY_INTERVAL", "1s".to_string()));
    env.start(&json!({
        "certificates": [],
        "modules": [{
            "name": "store", "type": "misbehave", "weight": 0, "capabilities": ["logging", "storage"],
            "config": { "mode": { "literal": "store" } },
        }],
        "ingresses": [Env::site("plain.test", &[]), Env::site("store.test", &["store"])],
    }))
    .await?;
    env.expect(60, "store.test", "/", "backend user=").await?;

    database.stop().await?;
    let mut slowest_plain = Duration::ZERO;
    let mut slowest_store = Duration::ZERO;
    for _ in 0..15 {
        let started = tokio::time::Instant::now();
        let plain = get("plain.test", "/", "").await?;
        slowest_plain = slowest_plain.max(started.elapsed());
        anyhow::ensure!(
            plain.contains("backend user="),
            "with Postgres down, a site without modules answered `{}`",
            plain.lines().next().unwrap_or("nothing")
        );

        let started = tokio::time::Instant::now();
        let stored = get("store.test", "/", "").await?;
        slowest_store = slowest_store.max(started.elapsed());
        anyhow::ensure!(
            stored.starts_with("HTTP/1.1 200") || stored.starts_with("HTTP/1.1 50"),
            "with Postgres down, a site whose module uses storage answered `{}`",
            stored.lines().next().unwrap_or("nothing")
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    anyhow::ensure!(
        slowest_plain < Duration::from_secs(1),
        "with Postgres down, a site without modules took {slowest_plain:.1?}"
    );
    anyhow::ensure!(
        slowest_store < Duration::from_secs(5),
        "with Postgres down, a site whose module uses storage took {slowest_store:.1?}"
    );

    // It comes back without its data, table included.
    database.start().await?;
    let mut dropped = false;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if psql(&database, "DROP TABLE ksbh_storage").await? == "DROP TABLE" {
            dropped = true;
            break;
        }
    }
    anyhow::ensure!(dropped, "setup: Postgres did not come back");
    // A restart closes every connection KSBH had, as losing the server would.
    database.stop().await?;
    database.start().await?;
    for _ in 0..30 {
        let stored = get("store.test", "/", "").await?;
        let rows = psql(&database, STORED).await?;
        if stored.contains("backend user=") && rows.parse::<u64>().is_ok_and(|rows| rows > 0) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    anyhow::bail!(
        "Postgres came back empty, and 30s later ksbh still had not written anything to it"
    )
}

pub async fn logout_while_postgres_is_down() -> anyhow::Result<()> {
    let mut env = Env::new("logout-while-postgres-is-down").await?;
    let database = postgres().await?;
    env.vars
        .push(("KSBH__STORAGE__POSTGRES_URL", POSTGRES_URL.to_string()));
    env.vars
        .push(("KSBH__SESSIONS__COOKIE__KEY", "k".repeat(64)));
    env.start(&json!({
        "certificates": [],
        "modules": [{
            "name": "login", "type": "misbehave", "weight": 0, "capabilities": ["logging", "storage"],
            "config": { "mode": { "literal": "session" } },
        }],
        "ingresses": [Env::site("app.test", &["login"]), Env::site("plain.test", &[])],
    }))
    .await?;
    env.expect(10, "plain.test", "/", "backend user=").await?;
    env.expect(60, "app.test", "/login", "backend user=")
        .await?;

    let login = get("app.test", "/login", "").await?;
    let Some(cookie) = login.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("set-cookie")
            .then(|| value.split(';').next().map(str::trim))?
    }) else {
        anyhow::bail!("setup: ksbh set no session cookie");
    };
    let cookie = format!("cookie: {cookie}\r\n");
    tokio::time::sleep(Duration::from_secs(4)).await;
    let inside = get("app.test", "/", &cookie).await?;
    anyhow::ensure!(
        inside.contains("backend user="),
        "setup: the signed-in session does not work"
    );
    anyhow::ensure!(
        psql(&database, STORED).await? != "0",
        "setup: the session never reached Postgres"
    );

    database.stop().await?;
    let logout = get("app.test", "/logout", &cookie).await?;
    let during = get("app.test", "/", &cookie).await?;
    anyhow::ensure!(
        !during.contains("backend user="),
        "the session still worked right after logging out"
    );
    database.start().await?;
    anyhow::ensure!(
        psql(&database, STORED).await? != "0",
        "setup: Postgres came back without the session"
    );

    for _ in 0..30 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let after = get("app.test", "/", &cookie).await?;
        anyhow::ensure!(
            !after.contains("backend user="),
            "they logged out while Postgres was down (ksbh answered `{}`), and once Postgres was back the old session let them in again",
            logout.lines().next().unwrap_or("nothing")
        );
    }
    // The refusals above are only worth something if KSBH is talking to Postgres again.
    env.expect(30, "app.test", "/login", "backend user=")
        .await?;
    let before: u64 = psql(&database, STORED).await?.parse()?;
    get("app.test", "/login", "").await?;
    tokio::time::sleep(Duration::from_secs(4)).await;
    anyhow::ensure!(
        psql(&database, STORED).await?.parse::<u64>()? > before,
        "nothing new reached Postgres after it came back"
    );
    Ok(())
}

pub async fn oidc_provider_down() -> anyhow::Result<()> {
    let mut env = Env::new("oidc-provider-down").await?;
    let dex = oidc::start(
        &env.dir,
        &format!("http://{}{}", oidc::HOST, oidc::CALLBACK),
    )
    .await?;
    env.vars.push((
        "SSL_CERT_FILE",
        env.dir.join("ca.crt").display().to_string(),
    ));
    env.start(&json!({
        "certificates": [],
        "modules": [{
            "name": "sso", "type": "oidc", "weight": 0,
            "capabilities": ["storage", "outbound-http", "clock", "secure-random", "logging"],
            "config": {
                "issuer_url": { "literal": oidc::issuer() },
                "client_id": { "literal": "ksbh" },
                "client_secret": { "literal": "e2e-client-secret" },
                "allow-private-networks": { "literal": "true" },
            },
        }],
        "ingresses": [Env::site(oidc::HOST, &["sso"]), Env::site("plain.test", &[])],
    }))
    .await?;
    env.expect(60, oidc::HOST, "/", "HTTP/1.1 302").await?;

    let client = Client::new(port(10))?;
    let first = client.get(oidc::HOST, "127.0.0.1", "/", None).await?;
    let callback = oidc::sign_in(&first.location.unwrap_or_default()).await?;
    let done = client
        .get(oidc::HOST, "127.0.0.1", &callback, first.cookie.as_deref())
        .await?;
    let Some(session) = done.cookie else {
        anyhow::bail!(
            "setup: signing in answered {} without a session",
            done.status
        );
    };
    let inside = client
        .get(oidc::HOST, "127.0.0.1", "/", Some(&session))
        .await?;
    anyhow::ensure!(
        inside.status == 200,
        "setup: a signed-in request got {}",
        inside.status
    );

    dex.stop().await?;
    for _ in 0..10 {
        let inside = client
            .get(oidc::HOST, "127.0.0.1", "/", Some(&session))
            .await?;
        anyhow::ensure!(
            inside.status == 200,
            "the provider went down and somebody already signed in got {}",
            inside.status
        );
        let stranger = client.get(oidc::HOST, "127.0.0.1", "/", None).await?;
        anyhow::ensure!(
            stranger.status != 200,
            "the provider went down and somebody who never signed in was let in"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    env.expect(3, "plain.test", "/", "backend user=").await
}

pub async fn oidc_session_survives_a_crash() -> anyhow::Result<()> {
    let mut env = Env::new("oidc-session-survives-a-crash").await?;
    let dex = oidc::start(
        &env.dir,
        &format!("http://{}{}", oidc::HOST, oidc::CALLBACK),
    )
    .await?;
    let database = postgres().await?;
    env.vars
        .push(("KSBH__STORAGE__POSTGRES_URL", POSTGRES_URL.to_string()));
    env.vars.push((
        "SSL_CERT_FILE",
        env.dir.join("ca.crt").display().to_string(),
    ));
    // Without a configured key, a restart invalidates every cookie by itself.
    env.vars
        .push(("KSBH__SESSIONS__COOKIE__KEY", "k".repeat(64)));
    let provider = json!({
        "certificates": [],
        "modules": [{
            "name": "sso", "type": "oidc", "weight": 0,
            "capabilities": ["storage", "outbound-http", "clock", "secure-random", "logging"],
            "config": {
                "issuer_url": { "literal": oidc::issuer() },
                "client_id": { "literal": "ksbh" },
                "client_secret": { "literal": "e2e-client-secret" },
                "allow-private-networks": { "literal": "true" },
            },
        }],
        "ingresses": [Env::site(oidc::HOST, &["sso"])],
    });
    env.start(&provider).await?;
    env.expect(60, oidc::HOST, "/", "HTTP/1.1 302").await?;

    let client = Client::new(port(10))?;
    let first = client.get(oidc::HOST, "127.0.0.1", "/", None).await?;
    let callback = oidc::sign_in(&first.location.unwrap_or_default()).await?;
    let done = client
        .get(oidc::HOST, "127.0.0.1", &callback, first.cookie.as_deref())
        .await?;
    let Some(session) = done.cookie else {
        anyhow::bail!(
            "setup: signing in answered {} without a session",
            done.status
        );
    };
    let inside = client
        .get(oidc::HOST, "127.0.0.1", "/", Some(&session))
        .await?;
    anyhow::ensure!(
        inside.status == 200,
        "setup: a signed-in request got {}",
        inside.status
    );

    // A few seconds of ordinary running, then the process dies without warning.
    tokio::time::sleep(Duration::from_secs(5)).await;
    env.stop()?;
    env.start(&provider).await?;
    env.expect(60, oidc::HOST, "/", "HTTP/1.1 302").await?;
    let after = client
        .get(oidc::HOST, "127.0.0.1", "/", Some(&session))
        .await?;
    drop((dex, database));
    anyhow::ensure!(
        after.status == 200,
        "Postgres was up the whole time, ksbh was killed 5s after somebody signed in, and they are signed out ({})",
        after.status
    );
    Ok(())
}

pub async fn oidc_wrong_secret() -> anyhow::Result<()> {
    let mut env = Env::new("oidc-wrong-secret").await?;
    let _dex = oidc::start(
        &env.dir,
        &format!("http://{}{}", oidc::HOST, oidc::CALLBACK),
    )
    .await?;
    env.vars.push((
        "SSL_CERT_FILE",
        env.dir.join("ca.crt").display().to_string(),
    ));
    env.start(&json!({
        "certificates": [],
        "modules": [{
            "name": "sso", "type": "oidc", "weight": 0,
            "capabilities": ["storage", "outbound-http", "clock", "secure-random", "logging"],
            "config": {
                "issuer_url": { "literal": oidc::issuer() },
                "client_id": { "literal": "ksbh" },
                "client_secret": { "literal": "not-the-secret" },
                "allow-private-networks": { "literal": "true" },
            },
        }],
        "ingresses": [Env::site(oidc::HOST, &["sso"])],
    }))
    .await?;
    env.expect(60, oidc::HOST, "/", "HTTP/1.1 302").await?;

    let client = Client::new(port(10))?;
    let first = client.get(oidc::HOST, "127.0.0.1", "/", None).await?;
    let callback = oidc::sign_in(&first.location.unwrap_or_default()).await?;
    let done = client
        .get(oidc::HOST, "127.0.0.1", &callback, first.cookie.as_deref())
        .await?;
    anyhow::ensure!(
        done.status >= 400,
        "the client secret is wrong, and the callback answered {}",
        done.status
    );
    for cookie in [first.cookie.as_deref(), done.cookie.as_deref()] {
        let after = client.get(oidc::HOST, "127.0.0.1", "/", cookie).await?;
        anyhow::ensure!(
            after.status != 200,
            "the client secret is wrong, and the visitor was let in"
        );
    }

    let log = ::std::fs::read_to_string(env.dir.join("ksbh.log"))?.to_lowercase();
    anyhow::ensure!(
        ["invalid_client", "client secret", "client credentials"]
            .iter()
            .any(|hint| log.contains(hint)),
        "the client secret is wrong, sign-in answers {}, and nothing in the log tells the operator why",
        done.status
    );
    Ok(())
}
