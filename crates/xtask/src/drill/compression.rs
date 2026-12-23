//! Responses are compressed for clients that accept it, on the routes that ask for it.

use serde_json::json;

use super::env::{Env, get, port};

/// What `proxy.compression` says, what a route says about `compression`, and whether the client
/// accepts it decide together.
pub async fn compression() -> anyhow::Result<()> {
    let ingress = |modules: serde_json::Value, excluded: serde_json::Value| {
        json!([{ "name": "a", "host": "a.test", "modules": modules, "excluded_modules": excluded,
            "paths": [{ "path": "/", "type": "prefix", "target": { "service": {
                "host": "127.0.0.1", "port": port(13) } } }] }])
    };
    let cases = [
        ("off", json!([]), json!([]), false),
        ("off", json!(["compression"]), json!([]), true),
        ("on", json!([]), json!([]), true),
        ("on", json!([]), json!(["compression"]), false),
        ("enforced", json!([]), json!(["compression"]), true),
    ];
    for (global, modules, excluded, compressed) in cases {
        let mut env = Env::new("compression").await?;
        env.vars
            .push(("KSBH__PROXY__COMPRESSION", global.to_string()));
        env.start(&json!({
            "certificates": [], "modules": [], "ingresses": ingress(modules.clone(), excluded.clone()),
        }))
        .await?;
        env.expect(60, "a.test", "/", "backend user=").await?;
        let context = format!(
            "proxy.compression {global}, Ingress enables {modules} and excludes {excluded}"
        );

        let accepting = get(
            "a.test",
            "/long-enough-to-compress",
            "accept-encoding: gzip\r\n",
        )
        .await?
        .to_ascii_lowercase();
        anyhow::ensure!(
            accepting.contains("content-encoding: gzip") == compressed,
            "{context}: a client that accepts gzip got `{accepting}`"
        );
        let plain = get("a.test", "/", "").await?.to_ascii_lowercase();
        anyhow::ensure!(
            !plain.contains("content-encoding") && plain.contains("backend user="),
            "{context}: a client that sent no Accept-Encoding got `{plain}`"
        );
        if global != "off" && compressed {
            // An answer KSBH writes itself must not claim the length of the uncompressed body.
            let missing = get("nobody.test", "/", "accept-encoding: gzip\r\n")
                .await?
                .to_ascii_lowercase();
            anyhow::ensure!(
                missing.starts_with("http/1.1 404")
                    && !(missing.contains("content-encoding: gzip")
                        && missing.contains("content-length")),
                "{context}: an answer KSBH wrote itself was `{missing}`"
            );
        }
    }
    Ok(())
}
