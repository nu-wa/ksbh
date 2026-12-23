//! What happens when an operator edits, breaks or rotates configuration under a running KSBH.

use ::std::time::Duration;

use serde_json::json;

use super::env::{Env, get};

pub async fn broken_yaml() -> anyhow::Result<()> {
    let mut env = Env::new("config-broken-yaml").await?;
    let good = |hosts: &[&str]| {
        let sites: Vec<_> = hosts.iter().map(|host| Env::site(host, &[])).collect();
        json!({ "certificates": [], "modules": [], "ingresses": sites })
    };
    env.start(&good(&["a.test"])).await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    ::std::fs::write(env.dir.join("provider.yaml"), "ingresses: [ {{{ not yaml")?;
    tokio::time::sleep(Duration::from_secs(4)).await;
    env.expect(3, "a.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("a syntax error in the config took a live site down"))?;

    ::std::fs::write(env.dir.join("provider.yaml"), "")?;
    tokio::time::sleep(Duration::from_secs(4)).await;
    env.expect(3, "a.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("an empty config file took a live site down"))?;

    ::std::fs::write(
        env.dir.join("provider.yaml"),
        good(&["a.test", "b.test"]).to_string(),
    )?;
    env.expect(15, "b.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("ksbh did not pick up the config after it was fixed"))
}

pub async fn module_typo() -> anyhow::Result<()> {
    let mut env = Env::new("config-module-typo").await?;
    env.start(&json!({ "certificates": [], "modules": [], "ingresses": [
        Env::site("a.test", &[]), Env::site("typo.test", &["rate-limt"]),
    ]}))
    .await?;
    env.expect(10, "typo.test", "/", "HTTP/1.1 503").await?;
    env.expect(3, "a.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("a typo on one site affected another site"))
}

pub async fn bad_module_and_new_site() -> anyhow::Result<()> {
    let mut env = Env::new("config-bad-module-and-new-site").await?;
    let provider = |limit: &str, hosts: &[&str]| {
        let mut sites: Vec<_> = hosts.iter().map(|host| Env::site(host, &[])).collect();
        sites.push(Env::site("limited.test", &["limit"]));
        json!({ "certificates": [], "ingresses": sites, "modules": [{
            "name": "limit", "type": "rate-limit", "weight": 0,
            "capabilities": ["client", "logging"],
            "config": { "limit": { "literal": limit } },
        }]})
    };
    env.start(&provider("1000", &["a.test"])).await?;
    env.expect(30, "limited.test", "/", "backend user=").await?;

    ::std::fs::write(
        env.dir.join("provider.yaml"),
        provider("one thousand", &["a.test", "new.test"]).to_string(),
    )?;
    env.expect(15, "new.test", "/", "backend user=")
        .await
        .map_err(|error| {
            error.context(
                "one module with an invalid value stopped a new, unrelated site from going live",
            )
        })?;
    env.expect(3, "limited.test", "/", "backend user=")
        .await
        .map_err(|error| {
            error.context("the module with the bad edit did not keep its last valid config")
        })
}

pub async fn replaced_atomically() -> anyhow::Result<()> {
    let mut env = Env::new("config-replaced-atomically").await?;
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] }),
    )
    .await?;
    // Ansible, most editors and most deploy scripts write a temporary file and rename it over.
    for host in ["b.test", "c.test", "d.test"] {
        let next =
            json!({ "certificates": [], "modules": [], "ingresses": [Env::site(host, &[])] });
        ::std::fs::write(env.dir.join("provider.tmp"), next.to_string())?;
        ::std::fs::rename(env.dir.join("provider.tmp"), env.dir.join("provider.yaml"))?;
        env.expect(10, host, "/", "backend user=")
            .await
            .map_err(|error| error.context("a config renamed into place was not picked up"))?;
    }
    Ok(())
}

pub async fn configmap_update() -> anyhow::Result<()> {
    let mut env = Env::new("config-kubernetes-configmap").await?;
    let first =
        json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] });
    env.start(&first).await?;
    env.stop()?;

    // The layout the kubelet gives a mounted ConfigMap: provider.yaml -> ..data/provider.yaml, and
    // ..data -> a versioned directory. An update swaps ..data and never touches provider.yaml.
    ::std::fs::create_dir(env.dir.join("..v1"))?;
    ::std::fs::rename(
        env.dir.join("provider.yaml"),
        env.dir.join("..v1/provider.yaml"),
    )?;
    ::std::os::unix::fs::symlink("..v1", env.dir.join("..data"))?;
    ::std::os::unix::fs::symlink("..data/provider.yaml", env.dir.join("provider.yaml"))?;
    ::std::fs::create_dir(env.dir.join("..v2"))?;
    let second =
        json!({ "certificates": [], "modules": [], "ingresses": [Env::site("b.test", &[])] });
    ::std::fs::write(env.dir.join("..v2/provider.yaml"), second.to_string())?;

    // Writing through the symlink leaves the content as it was.
    env.start(&first).await?;
    env.expect(10, "a.test", "/", "backend user=").await?;
    ::std::os::unix::fs::symlink("..v2", env.dir.join("..data_tmp"))?;
    ::std::fs::rename(env.dir.join("..data_tmp"), env.dir.join("..data"))?;
    env.expect(20, "b.test", "/", "backend user=").await.map_err(|error| {
        error.context("a mounted ConfigMap was updated the way the kubelet does it, and ksbh never reloaded")
    })
}

pub async fn secret_file_rotated() -> anyhow::Result<()> {
    let mut env = Env::new("secret-file-rotated").await?;
    ::std::fs::write(env.dir.join("robots.secret"), "value-before-rotation")?;
    env.start(
        &json!({ "certificates": [], "ingresses": [Env::site("a.test", &["robots"])], "modules": [{
            "name": "robots", "type": "robots-dot-txt", "weight": 0, "capabilities": ["logging"],
            "config": { "content": { "file": "robots.secret" } },
        }]}),
    )
    .await?;
    env.expect(30, "a.test", "/robots.txt", "value-before-rotation")
        .await?;

    ::std::fs::write(env.dir.join("robots.secret"), "value-after-rotation")?;
    env.expect(30, "a.test", "/robots.txt", "value-after-rotation")
        .await
        .map_err(|error| {
            error.context(
                "a file a module reads its secret from was rotated, and ksbh kept the old value",
            )
        })
}

pub async fn cookie_key_changed() -> anyhow::Result<()> {
    let mut env = Env::new("cookie-key-changed").await?;
    let provider =
        json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] });
    env.start(&provider).await?;
    env.expect(10, "a.test", "/", "backend user=").await?;
    let first = get("a.test", "/", "").await?;
    let Some(cookie) = first.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("set-cookie").then(|| {
            value
                .trim()
                .split(';')
                .next()
                .unwrap_or_default()
                .to_string()
        })
    }) else {
        anyhow::bail!("setup: ksbh set no session cookie");
    };

    // No key is configured, so a restart generates a new one. Old cookies are now unreadable.
    env.stop()?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    env.start(&provider).await?;
    env.expect(10, "a.test", "/", "backend user=").await?;
    let response = get("a.test", "/", &format!("cookie: {cookie}\r\n")).await?;
    anyhow::ensure!(
        response.starts_with("HTTP/1.1 200"),
        "a client with a cookie from the old key got `{}`",
        response.lines().next().unwrap_or("no response")
    );
    Ok(())
}

/// Lists and versions can be set from the environment, where everything is text.
pub async fn environment_lists() -> anyhow::Result<()> {
    let mut env = Env::new("environment-lists").await?;
    for (name, value) in [
        ("KSBH__PROXY__TRUSTED_PROXIES", "127.0.0.1/32,10.0.0.0/8"),
        ("KSBH__WASM__ALLOWED_CAPABILITIES", "logging,client"),
        ("KSBH__TLS__MINIMUM_VERSION", "1.3"),
    ] {
        env.vars.push((name, value.to_string()));
    }
    env.start(
        &json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])] }),
    )
    .await?;
    env.expect(10, "a.test", "/", "backend user=").await
}

/// A module type that two files provide stays loaded when one of them goes.
pub async fn duplicate_module_file() -> anyhow::Result<()> {
    let mut env = Env::new("duplicate-module-file").await?;
    let modules = env.dir.join("modules");
    ::std::fs::create_dir(&modules)?;
    let built =
        ::std::path::Path::new(crate::REPO_ROOT).join("target/drill/modules/robots_txt.wasm");
    for name in ["one.wasm", "two.wasm"] {
        ::std::fs::copy(&built, modules.join(name))?;
    }
    env.vars.push((
        "KSBH__MODULES__MODULES_DIRECTORY",
        modules.display().to_string(),
    ));
    env.start(&json!({
        "certificates": [],
        "modules": [{ "name": "robots", "type": "robots-dot-txt", "weight": 1, "global": true,
            "capabilities": ["logging"],
            "config": { "content": { "literal": "still-here" } } }],
        "ingresses": [Env::site("a.test", &[])],
    }))
    .await?;
    env.expect(30, "a.test", "/robots.txt", "still-here")
        .await?;

    ::std::fs::remove_file(modules.join("two.wasm"))?;
    tokio::time::sleep(::std::time::Duration::from_secs(5)).await;
    env.expect(2, "a.test", "/robots.txt", "still-here").await
}
