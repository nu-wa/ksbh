//! A route with a module must not be reachable by spelling its path differently.
//!
//! Requests are written to the socket by hand, because an HTTP client would normalize the path
//! before sending it.

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use super::{PORT, oidc};

pub const HOST: &str = "paths.test";
pub const SSO_HOST: &str = "split.test";

pub async fn run() -> anyhow::Result<()> {
    let login = format!("location: {}", oidc::issuer());
    // What the client sends, the status it must get, and text the response must contain. The
    // upstream answers with the request target it received.
    let cases: &[(&str, &str, u16, &str)] = &[
        (HOST, "/", 200, "target=/"),
        (HOST, "/admin", 503, ""),
        (HOST, "/admin/users", 503, ""),
        (HOST, "/admin?x=1", 503, ""),
        (HOST, "/x/../admin", 503, ""),
        (HOST, "/./admin", 503, ""),
        (HOST, "//admin", 503, ""),
        (HOST, "///admin//users", 503, ""),
        (HOST, "/%61dmin", 503, ""),
        (HOST, "/adm%69n/users", 503, ""),
        (HOST, "/x/%2e%2e/admin", 503, ""),
        (HOST, "/x/%2E%2E/admin", 503, ""),
        (HOST, "/x/.%2e/admin", 503, ""),
        (HOST, "/../../admin", 503, ""),
        (HOST, "/%2fadmin", 400, ""),
        (HOST, "/x%2f..%2fadmin", 400, ""),
        (HOST, "/x%2F%2E%2E%2Fadmin", 400, ""),
        (HOST, "/x%5c..%5cadmin", 400, ""),
        (HOST, "/x\\..\\admin", 400, ""),
        (HOST, "/%%36%31dmin", 400, ""),
        (HOST, "/bad%zz", 400, ""),
        (HOST, "admin", 400, ""),
        (HOST, "x/../admin", 400, ""),
        (HOST, "/x%2Fy/..;/admin", 400, ""),
        (HOST, "/x%2Fy\\..\\admin", 400, ""),
        (HOST, "http://paths.test/x/../admin", 503, ""),
        (HOST, "/a/./b/../c", 200, "target=/a/c"),
        (HOST, "/a//b/", 200, "target=/a/b/"),
        (HOST, "/a/b/..", 200, "target=/a/ "),
        (HOST, "/%7Euser/%41", 200, "target=/~user/A"),
        (HOST, "/group%2Fproject", 200, "target=/group%2Fproject"),
        (HOST, "/caf%C3%A9%20menu", 200, "target=/caf%C3%A9%20menu"),
        (
            HOST,
            "/search?next=/../admin&q=%2e%2f",
            200,
            "target=/search?next=/../admin&q=%2e%2f",
        ),
        (SSO_HOST, "/", 200, "target=/"),
        (SSO_HOST, "/admin", 302, &login),
        (SSO_HOST, "/x/../admin", 302, &login),
        (SSO_HOST, "//admin", 302, &login),
        (SSO_HOST, "/%61dmin", 302, &login),
        (SSO_HOST, "/x/%2e%2e/admin", 302, &login),
        (SSO_HOST, "/%2fadmin", 400, ""),
    ];

    let mut failures = Vec::new();
    for (host, sent, status, contains) in cases {
        let mut stream = TcpStream::connect(("127.0.0.1", PORT)).await?;
        let request = format!(
            "GET {sent} HTTP/1.1\r\nhost: {host}\r\nx-forwarded-for: 203.0.113.220\r\nconnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await?;
        // KSBH may keep the connection open, so read until the expected text or the timeout.
        let mut response = Vec::new();
        let mut chunk = [0u8; 4096];
        let expected = format!("HTTP/1.1 {status} ");
        while let Ok(Ok(read @ 1..)) =
            tokio::time::timeout(::std::time::Duration::from_secs(3), stream.read(&mut chunk)).await
        {
            response.extend_from_slice(chunk.get(..read).unwrap_or_default());
            let text = String::from_utf8_lossy(&response);
            if text.contains("\r\n\r\n") && text.contains(contains) {
                break;
            }
        }
        let text = String::from_utf8_lossy(&response);
        if !text.starts_with(&expected) || !text.contains(contains) {
            let got = text.lines().next().unwrap_or("no response");
            failures.push(format!(
                "{host} {sent}: expected {status} {contains}, got {got}"
            ));
        }
    }

    anyhow::ensure!(
        failures.is_empty(),
        "{} of {} path checks failed:\n    {}",
        failures.len(),
        cases.len(),
        failures.join("\n    ")
    );
    println!("  ok  paths: a protected path stays protected however it is spelled");
    println!("  ok  paths: the backend receives the same path KSBH routed on");
    println!("  ok  paths: encoded slashes that do not change the route still work");
    println!("  ok  paths: a protected path behind a real OIDC provider cannot be bypassed");
    Ok(())
}
