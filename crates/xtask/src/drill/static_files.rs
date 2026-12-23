//! What the static file server hands out, and what it must not.

use ::std::{fs, os::unix::fs::symlink};

use serde_json::json;

use super::env::{Env, get};

/// Nothing outside a site's own folder comes back, listings are only given where asked for, and
/// file names are escaped in them.
pub async fn static_files() -> anyhow::Result<()> {
    let mut env = Env::new("static-files").await?;
    let root = env.dir.join("static");
    for host in ["files.test", "list.test"] {
        fs::create_dir_all(root.join(host).join("sub"))?;
        fs::write(root.join(host).join("page.html"), "public page")?;
        fs::write(root.join(host).join("sub/<i>.txt"), "public file")?;
    }
    // Next to the site's folder, and above all of them.
    fs::write(root.join("secret.txt"), "TOP-SECRET")?;
    fs::write(env.dir.join("secret.txt"), "TOP-SECRET")?;
    symlink("../secret.txt", root.join("files.test/link.txt"))?;
    symlink("..", root.join("files.test/up"))?;
    symlink("../../secret.txt", root.join("list.test/sub/link.txt"))?;

    let site = |host: &str, list: bool| {
        json!({ "name": host, "host": host, "paths": [{ "path": "/", "type": "prefix",
            "target": { "static": { "list-directory": list } } }] })
    };
    env.start(&json!({ "certificates": [], "modules": [], "ingresses": [
        site("files.test", false), site("list.test", true),
    ]}))
    .await?;
    env.expect(10, "files.test", "/page.html", "public page")
        .await?;

    let mut problems = Vec::new();
    for path in [
        "/../secret.txt",
        "/%2e%2e/secret.txt",
        "/..%2fsecret.txt",
        "/%2e%2e%2f%2e%2e%2fsecret.txt",
        "/sub/../../secret.txt",
        "/..%5csecret.txt",
        "/link.txt",
        "/up/secret.txt",
    ] {
        let response = get("files.test", path, "").await?;
        if response.contains("TOP-SECRET") || response.starts_with("HTTP/1.1 200") {
            problems.push(format!("{path} was answered"));
        }
    }
    let unlisted = get("files.test", "/sub/", "").await?;
    if !unlisted.starts_with("HTTP/1.1 404") {
        problems.push("a folder was listed on a site with listings off".to_string());
    }
    let listing = get("list.test", "/sub/", "").await?;
    if !listing.contains("&#60;i&#62;.txt") || listing.contains("<i>") {
        problems.push("a file name was not escaped in a listing".to_string());
    }
    if listing.contains("link.txt") {
        problems.push("a listing shows a symbolic link".to_string());
    }
    anyhow::ensure!(problems.is_empty(), "{}", problems.join("\n          "));
    Ok(())
}
