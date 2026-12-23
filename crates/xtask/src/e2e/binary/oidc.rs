//! The OIDC module against a real provider (Dex in a container).
//!
//! KSBH talks to Dex over HTTPS, trusting a CA made for the run. The test plays the browser and
//! uses Dex's plain HTTP listener, so it needs no TLS itself.

use ::std::path::Path;

use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use xshell::{Shell, cmd};

use super::client::Client;
use crate::e2e::network::{on_loopback, published};

const HTTPS_PORT: u16 = 22330;
const HTTP_PORT: u16 = 22331;
pub const HOST: &str = "sso.test";
pub const OTHER_HOST: &str = "other-sso.test";
pub const REFRESH_HOST: &str = "refresh.test";
pub const EXPIRING_HOST: &str = "expiring.test";
const ADDRESS: &str = "203.0.113.200";
pub const CALLBACK: &str = "/_ksbh/modules/sso/callback";

/// Starts Dex and writes `ca.crt` into `dir`, for KSBH to trust.
pub async fn start(dir: &Path, redirect_uri: &str) -> anyhow::Result<ContainerAsync<GenericImage>> {
    let shell = Shell::new()?;
    shell.change_dir(dir);
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=ksbh-e2e-ca -keyout ca.key -out ca.crt")
        .quiet()
        .ignore_stderr()
        .run()?;
    shell.write_file(
        "dex.ext",
        "subjectAltName=IP:127.0.0.1\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n",
    )?;
    cmd!(
        shell,
        "openssl req -newkey rsa:2048 -nodes -subj /CN=dex -keyout dex.key -out dex.csr"
    )
    .quiet()
    .ignore_stderr()
    .run()?;
    cmd!(shell, "openssl x509 -req -in dex.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 1 -extfile dex.ext -out dex.crt")
        .quiet()
        .ignore_stderr()
        .run()?;

    let config = serde_json::json!({
        "issuer": issuer(),
        "storage": { "type": "memory" },
        "web": {
            "http": "0.0.0.0:5556",
            "https": "0.0.0.0:5554",
            "tlsCert": "/etc/dex/tls.crt",
            "tlsKey": "/etc/dex/tls.key",
        },
        "oauth2": { "skipApprovalScreen": true },
        "enablePasswordDB": true,
        "staticPasswords": [{
            "email": "admin@example.com",
            // bcrypt of "password"
            "hash": "$2a$10$2b2cU8CPhOTaGrs1HRQuAueS7JTT5ZHsHSzYiFPm1leZck7Mc8T4W",
            "username": "admin",
            "userID": "08a8684b-db88-4b73-90a9-3cd1661f5466",
        }],
        "staticClients": [{
            "id": "ksbh",
            "name": "ksbh",
            "secret": "e2e-client-secret",
            "redirectURIs": [
                redirect_uri,
                format!("http://{REFRESH_HOST}/_ksbh/modules/sso-refresh/callback"),
                format!("http://{EXPIRING_HOST}/_ksbh/modules/sso-expiring/callback"),
            ],
        }],
    });

    let dex = GenericImage::new("ghcr.io/dexidp/dex", "v2.41.1")
        .with_wait_for(WaitFor::message_on_stderr("listening on"))
        .with_cmd(["dex", "serve", "/etc/dex/config.yaml"])
        .with_mapped_port(published(HTTPS_PORT)?, 5554.tcp())
        .with_mapped_port(published(HTTP_PORT)?, 5556.tcp())
        .with_copy_to("/etc/dex/config.yaml", config.to_string().into_bytes())
        .with_copy_to("/etc/dex/tls.crt", ::std::fs::read(dir.join("dex.crt"))?)
        .with_copy_to("/etc/dex/tls.key", ::std::fs::read(dir.join("dex.key"))?)
        .start()
        .await?;
    on_loopback(&dex, HTTPS_PORT, published(HTTPS_PORT)?).await?;
    on_loopback(&dex, HTTP_PORT, published(HTTP_PORT)?).await?;
    Ok(dex)
}

pub fn issuer() -> String {
    format!("https://127.0.0.1:{HTTPS_PORT}/dex")
}

pub async fn run(client: &Client) -> anyhow::Result<()> {
    let first = client.get(HOST, ADDRESS, "/private?page=2", None).await?;
    let authorize = first.location.unwrap_or_default();
    anyhow::ensure!(
        first.status == 302 && authorize.starts_with(&issuer()),
        "expected a redirect to the provider, got {} to {authorize}: {}",
        first.status,
        first.body
    );
    anyhow::ensure!(
        authorize.contains("code_challenge_method=S256"),
        "the login does not use PKCE: {authorize}"
    );
    let Some(cookie) = first.cookie else {
        anyhow::bail!("the redirect to the provider set no session cookie");
    };
    println!("  ok  oidc: a visitor is sent to the provider, with PKCE");

    let callback = sign_in(&authorize).await?;
    let (path, _state) = callback
        .split_once("&state=")
        .ok_or_else(|| anyhow::anyhow!("the provider's callback has no state: {callback}"))?;
    let forged = format!("{path}&state=not-the-state");
    let response = client.get(HOST, ADDRESS, &forged, Some(&cookie)).await?;
    anyhow::ensure!(
        response.status == 400,
        "a forged state got {}",
        response.status
    );
    println!("  ok  oidc: a callback with the wrong state is refused");

    // The refused callback used up that login attempt, so sign in again.
    let again = client
        .get(HOST, ADDRESS, "/private?page=2", Some(&cookie))
        .await?;
    let callback = sign_in(&again.location.unwrap_or_default()).await?;
    let done = client
        .get(HOST, ADDRESS, &callback, again.cookie.as_deref())
        .await?;
    anyhow::ensure!(
        done.status == 302 && done.location.as_deref() == Some("/private?page=2"),
        "the callback answered {} to {:?}: {}",
        done.status,
        done.location,
        done.body
    );
    println!("  ok  oidc: signing in returns to the page that was asked for");

    let Some(signed_in) = done.cookie.filter(|issued| *issued != cookie) else {
        anyhow::bail!("signing in did not issue a new session cookie");
    };
    let before = client.get(HOST, ADDRESS, "/private", Some(&cookie)).await?;
    anyhow::ensure!(
        before.status == 302,
        "the session from before the login got {}",
        before.status
    );
    println!("  ok  oidc: the session from before the login is not signed in");

    let inside = client
        .get(HOST, ADDRESS, "/private?page=2", Some(&signed_in))
        .await?;
    anyhow::ensure!(
        inside.status == 200,
        "a signed-in request got {}",
        inside.status
    );
    println!("  ok  oidc: a signed-in session reaches the backend");

    let other = client.get(HOST, ADDRESS, "/private", None).await?;
    anyhow::ensure!(other.status == 302, "another visitor got {}", other.status);
    println!("  ok  oidc: another visitor is still asked to sign in");

    let http = reqwest::Client::new();
    for method in [
        reqwest::Method::GET,
        reqwest::Method::POST,
        reqwest::Method::DELETE,
    ] {
        let response = http
            .request(
                method.clone(),
                format!("http://127.0.0.1:{}/favicon.ico?export=all", super::PORT),
            )
            .header("host", HOST)
            .send()
            .await?;
        anyhow::ensure!(
            response.status() == 401,
            "{method} /favicon.ico without a sign-in got {}",
            response.status()
        );
    }
    println!("  ok  oidc: /favicon.ico is not a way in");

    let with_app_cookie = format!("theme=dark; {signed_in}; lang=fr");
    let forwarded = client
        .get(HOST, ADDRESS, "/private", Some(&with_app_cookie))
        .await?;
    anyhow::ensure!(
        forwarded.status == 200
            && forwarded
                .body
                .eq_ignore_ascii_case("target=/private cookie: theme=dark; lang=fr"),
        "the backend should get the app's cookies and not the session cookie, got {}: {}",
        forwarded.status,
        forwarded.body
    );
    println!("  ok  oidc: the backend never sees the session cookie");

    let replayed = client
        .get(OTHER_HOST, ADDRESS, "/private", Some(&signed_in))
        .await?;
    anyhow::ensure!(
        replayed.status != 200,
        "a session from {HOST} was accepted on {OTHER_HOST}"
    );
    println!("  ok  oidc: a session from one host is not a session on another");

    // The store holds 500 entries in this run.
    let long_path = format!("/private?q={}", "a".repeat(8000));
    for _ in 0..1500 {
        let anonymous = client.get(HOST, ADDRESS, &long_path, None).await?;
        anyhow::ensure!(
            anonymous.status == 302,
            "an anonymous visitor got {}",
            anonymous.status
        );
    }
    let still = client
        .get(HOST, ADDRESS, "/private", Some(&signed_in))
        .await?;
    anyhow::ensure!(
        still.status == 200,
        "1500 anonymous visitors signed a user out: got {}",
        still.status
    );
    println!("  ok  oidc: anonymous visitors take no room in the session store");

    for asked in ["/\\evil.example", "/\\/evil.example"] {
        // Written by hand: an HTTP client would turn the backslash into a slash before sending.
        let mut stream = TcpStream::connect(("127.0.0.1", super::PORT)).await?;
        let request = format!("GET {asked} HTTP/1.1\r\nhost: {HOST}\r\nconnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await?;
        let mut response = String::new();
        stream.read_to_string(&mut response).await?;
        let header = |prefix: &str| {
            let line = response
                .lines()
                .find(|line| line.to_ascii_lowercase().starts_with(prefix))?;
            Some(line.get(prefix.len()..)?.trim().to_string())
        };
        let cookies: Vec<&str> = response
            .lines()
            .filter(|line| line.to_ascii_lowercase().starts_with("set-cookie:"))
            .filter_map(|line| line.get(11..)?.split(';').next())
            .map(str::trim)
            .collect();
        let callback = sign_in(&header("location:").unwrap_or_default()).await?;
        let done = client
            .get(HOST, ADDRESS, &callback, Some(&cookies.join("; ")))
            .await?;
        anyhow::ensure!(
            done.status == 302 && done.location.as_deref() == Some("/"),
            "after signing in from {asked} the callback answered {} to {:?}",
            done.status,
            done.location
        );
    }
    println!("  ok  oidc: signing in never redirects to another site");
    Ok(())
}

/// Signs in at Dex as the browser would and returns the path and query it sends back to KSBH.
pub async fn sign_in(authorize: &str) -> anyhow::Result<String> {
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let public = format!("https://127.0.0.1:{HTTPS_PORT}");
    let local = format!("http://127.0.0.1:{HTTP_PORT}");
    let mut url = authorize.replace(&public, &local);
    let mut submitted = false;

    for _ in 0..10 {
        let request = if url.contains("/auth/local/login") && !submitted {
            submitted = true;
            http.post(&url)
                .header("content-type", "application/x-www-form-urlencoded")
                .body("login=admin%40example.com&password=password")
        } else {
            http.get(&url)
        };
        let response = request.send().await?;
        let status = response.status();
        let Some(location) = response.headers().get("location") else {
            anyhow::bail!("Dex answered {status} at {url}: {}", response.text().await?);
        };
        let location = location.to_str()?.replace(&public, &local);
        let callback = [HOST, REFRESH_HOST, EXPIRING_HOST]
            .into_iter()
            .find_map(|host| location.strip_prefix(&format!("http://{host}")));
        if let Some(callback) = callback {
            return Ok(callback.to_string());
        }
        url = if location.starts_with('/') {
            format!("{local}{location}")
        } else {
            location
        };
    }
    anyhow::bail!("Dex never redirected back to KSBH")
}
