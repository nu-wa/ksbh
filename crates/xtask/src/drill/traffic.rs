//! What only goes wrong with many clients at once, or after a long time.

use ::std::time::Duration;

use serde_json::json;
use tokio::time::Instant;
use xshell::{Shell, cmd};

use super::env::Env;
use crate::REPO_ROOT;

pub async fn wrong_user() -> anyhow::Result<()> {
    let mut env = Env::new("wrong-user").await?;
    env.start(&json!({
        "certificates": [],
        "modules": [{
            "name": "limit", "type": "rate-limit", "weight": 0, "capabilities": ["client", "logging"],
            "config": { "limit": { "literal": "1000000000" }, "network_limit": { "literal": "1000000000" } },
        }],
        "ingresses": [Env::site("plain.test", &[]), Env::site("modules.test", &["limit"])],
    }))
    .await?;
    env.expect(10, "plain.test", "/", "backend user=").await?;
    env.expect(30, "modules.test", "/", "backend user=").await?;

    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    let output = cmd!(shell, "k6 run --quiet crates/xtask/bench/k6/wrong-user.js")
        .env("KSBH_PORT", super::env::port(10).to_string())
        .ignore_status()
        .output()?;
    ::std::fs::write(
        env.dir.join("k6.log"),
        [output.stdout.as_slice(), output.stderr.as_slice()].concat(),
    )?;
    anyhow::ensure!(
        output.status.success(),
        "k6 saw wrong or failed responses, see {}",
        env.dir.join("k6.log").display()
    );
    Ok(())
}

pub async fn module_memory() -> anyhow::Result<()> {
    let mut env = Env::new("module-memory").await?;
    env.start(&json!({
        "certificates": [],
        "modules": [{
            "name": "limit", "type": "rate-limit", "weight": 10, "capabilities": ["client", "logging"],
            "config": { "limit": { "literal": "1000000000" }, "network_limit": { "literal": "1000000000" } },
        }, {
            "name": "scan", "type": "scanner", "weight": 0, "capabilities": ["client", "logging"],
            "config": { "threshold": { "literal": "1000000000" } },
        }],
        "ingresses": [Env::site("modules.test", &["limit", "scan"])],
    }))
    .await?;
    env.expect(30, "modules.test", "/", "backend user=").await?;

    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    let output = cmd!(
        shell,
        "k6 run --quiet crates/xtask/bench/k6/module-memory.js"
    )
    .env("KSBH_PORT", super::env::port(10).to_string())
    .ignore_status()
    .output()?;
    let log = [output.stdout.as_slice(), output.stderr.as_slice()].concat();
    ::std::fs::write(env.dir.join("k6.log"), &log)?;
    let text = String::from_utf8_lossy(&log);
    anyhow::ensure!(
        output.status.success(),
        "{} requests that should all have passed were answered with something else, see {}",
        text.matches("wrong answer:").count(),
        env.dir.join("k6.log").display()
    );
    Ok(())
}

/// Half an hour of mixed traffic while the configuration reloads every 5 seconds. Every answer
/// has to be right, and memory has to level off.
pub async fn soak() -> anyhow::Result<()> {
    let mut env = Env::new("soak").await?;
    let provider = |reload: u64| {
        json!({
            "certificates": [],
            "modules": [{
                "name": "limit", "type": "rate-limit", "weight": 10, "capabilities": ["client", "logging"],
                "config": { "limit": { "literal": "1000000000" }, "network_limit": { "literal": "1000000000" } },
            }, {
                "name": "scan", "type": "scanner", "weight": 0, "capabilities": ["client", "logging"],
                "config": { "threshold": { "literal": "1000000000" } },
            }],
            "ingresses": [
                Env::site("plain.test", &[]),
                Env::site("modules.test", &["limit", "scan"]),
                Env::site(&format!("reload-{reload}.test"), &[]),
            ],
        })
    };
    env.start(&provider(0)).await?;
    env.expect(30, "modules.test", "/", "backend user=").await?;
    let Some(pid) = env.pid() else {
        anyhow::bail!("setup: ksbh is not running");
    };

    let log = ::std::fs::File::create(env.dir.join("k6.log"))?;
    // Capped, so a load generator that runs away is killed instead of taking the machine down.
    let mut k6 = tokio::process::Command::new("systemd-run")
        .args(["--user", "--scope", "--quiet"])
        .args(["-p", "MemoryMax=16G", "-p", "MemorySwapMax=0"])
        .args(["k6", "run", "--quiet", "crates/xtask/bench/k6/soak.js"])
        .env("KSBH_PORT", super::env::port(10).to_string())
        .current_dir(REPO_ROOT)
        .stdout(log.try_clone()?)
        .stderr(log)
        .kill_on_drop(true)
        .spawn()?;

    let started = Instant::now();
    let mut reloads = 0;
    let mut memory = Vec::new();
    let status = loop {
        if let Ok(status) = tokio::time::timeout(Duration::from_secs(5), k6.wait()).await {
            break status?;
        }
        reloads += 1;
        ::std::fs::write(env.dir.join("next.yaml"), provider(reloads).to_string())?;
        ::std::fs::rename(env.dir.join("next.yaml"), env.dir.join("provider.yaml"))?;
        let process =
            ::std::fs::read_to_string(format!("/proc/{pid}/status")).map_err(|_error| {
                anyhow::anyhow!("ksbh died {:.0?} into the soak", started.elapsed())
            })?;
        let mib = process
            .lines()
            .find_map(|line| line.strip_prefix("VmRSS:"))
            .and_then(|value| value.split_whitespace().next()?.parse::<u64>().ok())
            .map(|kib| kib / 1024)
            // A process that died but was not waited for has a status file without it.
            .ok_or_else(|| anyhow::anyhow!("ksbh died {:.0?} into the soak", started.elapsed()))?;
        memory.push((started.elapsed(), mib));
    };

    let at = |minutes: u64| {
        memory
            .iter()
            .find(|(elapsed, _)| *elapsed >= Duration::from_secs(minutes * 60))
            .map_or(0, |(_, mib)| *mib)
    };
    let (middle, last) = (at(15), memory.last().map_or(0, |(_, mib)| *mib));
    eprintln!(
        "          {reloads} reloads, memory in MiB at 1/5/15/25 min and at the end: {}/{}/{middle}/{}/{last}",
        at(1),
        at(5),
        at(25)
    );
    let text = ::std::fs::read_to_string(env.dir.join("k6.log"))?;
    anyhow::ensure!(
        status.success(),
        "{} wrong answers, see {}",
        text.matches("wrong answer:").count(),
        env.dir.join("k6.log").display()
    );
    anyhow::ensure!(
        last < middle + 100,
        "memory was {middle} MiB after 15 minutes and {last} MiB after 30, so something is leaking"
    );
    env.expect(15, &format!("reload-{reloads}.test"), "/", "backend user=")
        .await
        .map_err(|error| error.context("reloads stopped being applied"))
}
