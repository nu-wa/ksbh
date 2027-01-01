//! Modules read files from a folder of their own, and nothing else on the machine.

use ::std::os::unix::fs::symlink;

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use super::{
    env::{Env, port},
    services::{POSTGRES_URL, postgres},
};

fn module(kind: &str, capabilities: &[&str], config: &[(&str, &str)]) -> Value {
    let config: serde_json::Map<String, Value> = config
        .iter()
        .map(|(name, value)| (name.to_string(), json!({ "literal": value })))
        .collect();
    json!({
        "name": "files-mod", "type": kind, "weight": 0, "global": true,
        "capabilities": capabilities, "config": config,
    })
}

/// Starts KSBH with one `ip-filter` and the given files in the module's folder.
async fn start_filter(
    name: &str,
    files: &[(&str, &str)],
    config: &[(&str, &str)],
) -> anyhow::Result<Env> {
    let mut env = Env::new(name).await?;
    let folder = env.dir.join("data/files-mod");
    ::std::fs::create_dir_all(&folder)?;
    for (file, content) in files {
        ::std::fs::write(folder.join(file), content)?;
    }
    env.start(&json!({
        "certificates": [], "modules": [module("ip-filter", &["files", "logging"], config)],
        "ingresses": [Env::site("up.test", &[])],
    }))
    .await?;
    Ok(env)
}

/// Deny and allow lists, a list the operator changes while ksbh runs, and a missing or broken
/// list with both answers to `on_error`.
pub async fn ip_filter() -> anyhow::Result<()> {
    let closed = ("on_error", "closed");
    let open = ("on_error", "open");

    // The drill reaches ksbh from 127.0.0.1.
    let env = start_filter(
        "ip-filter-deny",
        &[("bad.txt", "127.0.0.1/32 me\n")],
        &[("deny", "bad.txt"), closed],
    )
    .await?;
    env.expect(30, "up.test", "/", "HTTP/1.1 403").await?;
    env.holds("up.test", "/", "HTTP/1.1 403").await?;
    ::std::fs::write(
        env.dir.join("data/files-mod/bad.txt"),
        "# nobody here now\n10.0.0.0/8\n",
    )?;
    env.expect(30, "up.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("the changed list was not picked up"))?;
    drop(env);

    // `allow` alone keeps everyone else out.
    let env = start_filter(
        "ip-filter-allow",
        &[("ok.txt", "10.0.0.0/8\n")],
        &[("allow", "ok.txt"), closed],
    )
    .await?;
    env.expect(30, "up.test", "/", "HTTP/1.1 403").await?;
    env.holds("up.test", "/", "HTTP/1.1 403").await?;
    ::std::fs::write(
        env.dir.join("data/files-mod/ok.txt"),
        "10.0.0.0/8\n127.0.0.0/8\n",
    )?;
    env.expect(30, "up.test", "/", "backend user=").await?;
    drop(env);

    // `deny` wins over `allow`.
    let env = start_filter(
        "ip-filter-both",
        &[("ok.txt", "127.0.0.0/8\n"), ("bad.txt", "127.0.0.1\n")],
        &[("allow", "ok.txt"), ("deny", "bad.txt"), closed],
    )
    .await?;
    env.expect(30, "up.test", "/", "HTTP/1.1 403").await?;
    env.holds("up.test", "/", "HTTP/1.1 403").await?;
    drop(env);

    // A list that is missing, and one that is not a list of networks.
    for (name, policy, content, answer) in [
        ("ip-filter-missing-closed", closed, None, "HTTP/1.1 403"),
        ("ip-filter-missing-open", open, None, "backend user="),
        (
            "ip-filter-garbage-closed",
            closed,
            Some("not a network\n"),
            "HTTP/1.1 403",
        ),
        (
            "ip-filter-garbage-open",
            open,
            Some("not a network\n"),
            "backend user=",
        ),
    ] {
        let files: Vec<(&str, &str)> = content.map(|text| ("bad.txt", text)).into_iter().collect();
        let env = start_filter(name, &files, &[("deny", "bad.txt"), policy]).await?;
        env.expect(30, "up.test", "/", answer).await?;
    }
    Ok(())
}

/// A module that asks for names leaving its folder, hidden files, a symlink and a file over the
/// size limit gets an error for each, and only sees its own plain files.
pub async fn hostile_names() -> anyhow::Result<()> {
    let mut env = Env::new("module-files").await?;
    let folder = env.dir.join("data/files-mod");
    ::std::fs::create_dir_all(&folder)?;
    ::std::fs::write(folder.join("ok.txt"), "fine")?;
    ::std::fs::write(folder.join(".hidden"), "secret")?;
    ::std::fs::write(env.dir.join("data/x"), "outside")?;
    symlink("/etc/passwd", folder.join("link"))?;
    ::std::fs::File::create(folder.join("big"))?.set_len(9 * 1024 * 1024)?;
    env.start(&json!({
        "certificates": [], "modules": [module("misbehave-files", &["files", "files-write", "logging", "storage"], &[("mode", "hostile-names")])],
        "ingresses": [Env::site("up.test", &[])],
    }))
    .await?;
    // A module that read what it may not fails its request with a 5xx.
    env.expect(60, "up.test", "/", "backend user=").await
}

/// A module with `files-write` changes plain files of its own folder. Names that leave the folder,
/// a file over the size limit and a folder over its quota are refused, and what it wrote is read
/// back.
pub async fn hostile_writes() -> anyhow::Result<()> {
    let mut env = Env::new("module-file-writes").await?;
    env.vars
        .push(("KSBH__MODULES__FILES__MAX_FOLDER_BYTES", "20971520".into()));
    let capabilities = ["files", "files-write", "logging", "storage"];
    env.start(&json!({
        "certificates": [], "modules": [module("misbehave-files", &capabilities, &[("mode", "hostile-writes")])],
        "ingresses": [Env::site("up.test", &[])],
    }))
    .await?;
    env.expect(60, "up.test", "/", "backend user=").await?;
    anyhow::ensure!(
        !env.dir.join("data/x").exists() && !::std::path::Path::new("/tmp/x").exists(),
        "a file was written outside the folder"
    );
    Ok(())
}

/// A module with `database` and `database-write` cannot reach outside its schema, change data
/// through a query, run for long, read a huge answer or grow without limit.
pub async fn hostile_sql() -> anyhow::Result<()> {
    let mut env = Env::new("module-sql").await?;
    let _database = postgres().await?;
    env.vars
        .push(("KSBH__STORAGE__POSTGRES_URL", POSTGRES_URL.to_string()));
    env.vars
        .push(("KSBH__MODULES__DATABASE__MAX_BYTES", "4194304".into()));
    env.vars
        .push(("KSBH__MODULES__DATABASE__TIMEOUT", "300ms".into()));
    let capabilities = ["database", "database-write", "logging", "storage"];
    env.start(&json!({
        "certificates": [], "modules": [module("misbehave-database", &capabilities, &[("mode", "hostile-sql")])],
        "ingresses": [Env::site("up.test", &[])],
    }))
    .await?;
    env.expect(60, "up.test", "/", "backend user=").await
}

/// A ban list that lives in the module's database: a request to the trap bans the client, and the
/// ban outlasts a restart. A database that cannot be used follows `on_error`.
pub async fn ban_list() -> anyhow::Result<()> {
    let capabilities = ["database", "database-write", "logging"];
    let provider = |on_error: &str| {
        json!({
            "certificates": [],
            "modules": [module("ban-list", &capabilities, &[("trap", "/wp-login.php"), ("on_error", on_error)])],
            "ingresses": [Env::site("up.test", &[])],
        })
    };

    let database = postgres().await?;
    let mut env = Env::new("ban-list").await?;
    env.vars
        .push(("KSBH__STORAGE__POSTGRES_URL", POSTGRES_URL.to_string()));
    env.start(&provider("closed")).await?;
    env.expect(30, "up.test", "/", "backend user=").await?;
    env.expect(30, "up.test", "/wp-login.php", "HTTP/1.1 403")
        .await?;
    env.expect(30, "up.test", "/", "HTTP/1.1 403").await?;
    env.holds("up.test", "/", "HTTP/1.1 403").await?;
    env.stop()?;
    // With `open`, a database that no longer works lets requests through, so only a ban that
    // was really read back answers 403.
    env.start(&provider("open")).await?;
    env.expect(30, "up.test", "/", "HTTP/1.1 403")
        .await
        .map_err(|error| error.context("the ban did not survive a restart"))?;
    drop(env);

    for (name, on_error, answer) in [
        ("ban-list-broken-closed", "closed", "HTTP/1.1 403"),
        ("ban-list-broken-open", "open", "backend user="),
    ] {
        database.start().await?;
        let mut env = Env::new(name).await?;
        env.vars
            .push(("KSBH__STORAGE__POSTGRES_URL", POSTGRES_URL.to_string()));
        env.start(&provider(on_error)).await?;
        database.stop().await?;
        env.expect(30, "up.test", "/", answer).await?;
    }

    database.start().await?;
    let mut env = Env::new("ban-list-expires").await?;
    env.vars
        .push(("KSBH__STORAGE__POSTGRES_URL", POSTGRES_URL.to_string()));
    let settings = [
        ("trap", "/wp-login.php"),
        ("on_error", "closed"),
        ("ban_seconds", "3"),
    ];
    env.start(&json!({
        "certificates": [],
        "modules": [module("ban-list", &capabilities, &settings)],
        "ingresses": [Env::site("up.test", &[])],
    }))
    .await?;
    env.expect(30, "up.test", "/wp-login.php", "HTTP/1.1 403")
        .await?;
    env.expect(2, "up.test", "/", "HTTP/1.1 403").await?;
    env.expect(10, "up.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("the ban did not end"))?;
    drop(env);
    database.stop().await?;

    // Without a database the module is not loaded, and its failure policy applies.
    let mut env = Env::new("ban-list-no-database").await?;
    env.start(&provider("open")).await?;
    env.expect(30, "up.test", "/", "HTTP/1.1 503").await?;
    Ok(())
}

/// A module callback runs the route's module chain, with the route's exclusions applied. The
/// callback module here is `probe`: it lets the request through, so a callback that is not stopped
/// by another module ends in a 404.
pub async fn callback_exclusions() -> anyhow::Result<()> {
    let filter = |name: &str, global: bool, list: &str| {
        json!({
            "name": name, "type": "ip-filter", "weight": 0, "global": global,
            "capabilities": ["files", "logging"],
            "config": { "deny": { "literal": list }, "on_error": { "literal": "closed" } },
        })
    };
    let mut env = Env::new("callback-exclusions").await?;
    for (name, list) in [
        ("closed", "127.0.0.1\n"),
        ("second", "10.0.0.0/8\n"),
        ("probe", "10.0.0.0/8\n"),
        ("twice", "10.0.0.0/8\n"),
    ] {
        let folder = env.dir.join("data").join(name);
        ::std::fs::create_dir_all(&folder)?;
        ::std::fs::write(folder.join("list.txt"), list)?;
    }
    let site = |host: &str, modules: &[&str], excluded: &[&str]| {
        let mut site = Env::site(host, modules);
        if let Some(object) = site.as_object_mut() {
            object.insert("excluded_modules".to_string(), json!(excluded));
        }
        site
    };
    env.start(&json!({
        "certificates": [],
        "modules": [
            filter("closed", true, "list.txt"),
            filter("second", true, "list.txt"),
            filter("probe", false, "list.txt"),
            // Global, and enabled on the routes as well.
            filter("twice", true, "list.txt"),
            json!({
                "name": "gate", "type": "proof-of-work", "weight": 0, "global": false,
                "capabilities": ["storage", "client", "clock", "logging"],
                "config": {
                    "secret": { "literal": "0123456789abcdef0123456789abcdef" },
                    "difficulty": { "literal": "1" },
                },
            }),
        ],
        "ingresses": [
            site("open.test", &["probe", "twice"], &["closed"]),
            site("shut.test", &["probe", "twice"], &[]),
            // A module the route enables besides the callback module runs on the callback too.
            site("gated.test", &["probe", "gate"], &["closed"]),
        ],
    }))
    .await?;
    let callback = "/_ksbh/modules/probe/callback";

    // The route excludes `closed`: the callback is not stopped by it.
    env.expect(30, "open.test", callback, "HTTP/1.1 404")
        .await?;
    env.holds("open.test", callback, "HTTP/1.1 404").await?;
    // A route that does not exclude it, and a host without a route, are still closed.
    env.holds("shut.test", callback, "HTTP/1.1 403").await?;
    env.holds("unknown.test", callback, "HTTP/1.1 403").await?;

    // Each module runs once on one callback: the excluded one not at all, a global one the route
    // kept once, and one that is global and enabled on the route once, not twice.
    let names = ["closed", "second", "probe", "twice"];
    let mut before = Vec::new();
    for name in names {
        before.push(module_calls(name).await?);
    }
    env.expect(5, "open.test", callback, "HTTP/1.1 404").await?;
    for (name, (was, expected)) in names.iter().zip(before.iter().zip([0, 1, 1, 1])) {
        let now = module_calls(name).await?;
        anyhow::ensure!(
            now - was == expected,
            "`{name}` ran {} times on one callback, not {expected}",
            now - was
        );
    }

    env.expect(10, "gated.test", callback, "HTTP/1.1 401")
        .await?;
    env.holds("gated.test", callback, "HTTP/1.1 401").await?;

    // A global module the route did not exclude still runs on the callback.
    ::std::fs::write(env.dir.join("data/second/list.txt"), "127.0.0.1\n")?;
    env.expect(30, "open.test", callback, "HTTP/1.1 403")
        .await
        .map_err(|error| error.context("a global module the route keeps did not run"))?;
    Ok(())
}

/// How many times a module has run, from the metrics listener.
async fn module_calls(name: &str) -> anyhow::Result<u64> {
    // The call is recorded after the response is written.
    tokio::time::sleep(::std::time::Duration::from_secs(1)).await;
    let mut stream = TcpStream::connect(("127.0.0.1", port(12))).await?;
    stream
        .write_all(b"GET /metrics HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n")
        .await?;
    let mut text = String::new();
    stream.read_to_string(&mut text).await?;
    let label = format!("module_name=\"{name}\"");
    let mut calls = 0;
    for line in text.lines() {
        if line.starts_with("ksbh_module_exec_time_seconds_count{") && line.contains(&label) {
            calls += line
                .rsplit(' ')
                .next()
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0);
        }
    }
    Ok(calls)
}
