//! Load benchmarks: ksbh as a release binary, k6 as the client. A quick run does the scenarios
//! marked `ci` pinned to CPUs; `--full` runs every scenario, also unpinned, with the nginx and
//! upstream references and the idle memory.

pub mod guests;
mod k6;
mod nginx;
mod process;
mod resources;
mod results;
mod scenario;
mod stages;
mod upstream;

use ::std::{
    path::{Path, PathBuf},
    time::Duration,
};

use tokio::runtime::Runtime;
use xshell::{Shell, cmd};

use crate::{REPO_ROOT, e2e::binary::oidc};
use resources::CLOCK_TICKS_PER_SEC;
use results::Measurement;
use scenario::Target;

/// Pinned: the proxy gets the first two physical cores, k6 and the test backend the other two, so
/// the client cannot steal CPU from the proxy.
const PROXY_CPUS: &str = "0-3";
const CLIENT_CPUS: &str = "4-7";

pub fn run(filter: Option<&str>, binary: Option<&str>, full: bool) -> anyhow::Result<()> {
    if filter == Some("compare") {
        return results::compare();
    }
    let scenarios = scenario::load_all(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/scenarios"),
        filter,
    )?;
    anyhow::ensure!(!scenarios.is_empty(), "no bench scenario matches");

    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    let binary = match binary {
        Some(path) => ::std::fs::canonicalize(path)?,
        None => {
            cmd!(shell, "cargo build --release -p ksbh").run()?;
            Path::new(REPO_ROOT).join("target/release/ksbh")
        }
    };
    let out_dir = PathBuf::from(REPO_ROOT).join("target/bench");
    guests::prepare(&out_dir.join("modules"))?;

    let seconds = if full { 10 } else { 6 };
    let pinning: &[bool] = if full { &[true, false] } else { &[true] };
    let own_pid = ::std::process::id().to_string();
    let mut runs = Vec::new();
    let mut failed = Vec::new();
    println!(
        "{:22} {:8} {:>6} {:>8} {:>8} {:>8} {:>7} {:>7} {:>7} {:>7} {:>8}",
        "scenario",
        "cpus",
        "req/s",
        "p50 ms",
        "p90 ms",
        "p99 ms",
        "wrong %",
        "dropped",
        "us/req",
        "MiB",
        "k6 max"
    );

    let runtime = Runtime::new()?;
    for scenario in &scenarios {
        // Each run is a fixed set of scenarios that stand for real use. The references only run
        // in the full one.
        let in_run = match (full, scenario.target) {
            (false, Target::Ksbh) => scenario.ci,
            (true, Target::Ksbh) => scenario.ci || scenario.full,
            (full, _) => full,
        };
        if filter.is_none() && !in_run {
            continue;
        }
        for &pinned in pinning {
            let (proxy_cpus, client_cpus, own_cpus) = if pinned {
                (Some(PROXY_CPUS), Some(CLIENT_CPUS), CLIENT_CPUS)
            } else {
                (None, None, "0-1023")
            };
            // The test backend runs inside this process.
            cmd!(shell, "taskset -a -p -c {own_cpus} {own_pid}")
                .quiet()
                .ignore_stdout()
                .run()?;
            let dir = out_dir.join(&scenario.name);
            ::std::fs::create_dir_all(&dir)?;

            let measured: anyhow::Result<Measurement> = runtime.block_on(async {
                let (upstream_port, upstream) = upstream::spawn().await?;
                let _dex = match scenario.dex {
                    true => Some(
                        oidc::start(
                            &dir,
                            &format!(
                                "https://sso.test:{}/_ksbh/modules/sso/callback",
                                process::HTTPS
                            ),
                        )
                        .await?,
                    ),
                    false => None,
                };
                let mut ksbh = None;
                let mut _nginx = None;
                match scenario.target {
                    Target::Ksbh => {
                        ksbh = Some(
                            process::start(&binary, &dir, scenario, upstream_port, proxy_cpus)
                                .await?,
                        );
                    }
                    Target::Nginx => {
                        _nginx = Some(nginx::start(&dir, upstream_port, proxy_cpus).await?);
                    }
                    Target::Upstream => {}
                }
                let pid = ksbh.as_ref().map(|ksbh| ksbh.child.id());
                let before = pid.map(resources::read).transpose()?;
                let stages_before = match pid {
                    Some(_) => stages::scrape().await?,
                    None => Default::default(),
                };
                let fixed =
                    k6::run(scenario, &dir, upstream_port, "rate", seconds, client_cpus).await?;
                let after = pid.map(resources::read).transpose()?;
                let stages_us = match pid {
                    Some(_) => stages::mean_us(&stages_before, &stages::scrape().await?),
                    None => Default::default(),
                };
                let max_rps = match full {
                    true => Some(
                        k6::run(scenario, &dir, upstream_port, "max", 6, client_cpus)
                            .await?
                            .requests
                            / 6.0,
                    ),
                    false => None,
                };
                // Long enough for an allocator's delayed purge to run.
                let idle_rss_mib = match pid {
                    Some(pid) if full => {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        Some(resources::read(pid)?.rss_kb as f64 / 1024.0)
                    }
                    _ => None,
                };
                let measurement = Measurement {
                    scenario: scenario.name.clone(),
                    pinned,
                    rate: scenario.rate,
                    p50_ms: fixed.p50_ms,
                    p90_ms: fixed.p90_ms,
                    p99_ms: fixed.p99_ms,
                    p999_ms: fixed.p999_ms,
                    wrong_percent: fixed.wrong_percent,
                    dropped: fixed.dropped,
                    cpu_us: before.zip(after).map(|(before, after)| {
                        after.cpu_ticks.saturating_sub(before.cpu_ticks) as f64
                            / CLOCK_TICKS_PER_SEC
                            * 1e6
                            / fixed.all_requests
                    }),
                    rss_mib: after.map(|after| after.rss_kb as f64 / 1024.0),
                    idle_rss_mib,
                    max_rps,
                    stages_us,
                };
                upstream.abort();
                Ok(measurement)
            });

            let cpus = if pinned { "pinned" } else { "unpinned" };
            match measured {
                Ok(m) => {
                    let show = |value: Option<f64>| {
                        value.map_or("-".to_string(), |value| format!("{value:.0}"))
                    };
                    println!(
                        "{:22} {cpus:8} {:>6} {:>8.2} {:>8.2} {:>8.2} {:>7.2} {:>7.0} {:>7} {:>7} {:>8}",
                        m.scenario,
                        m.rate,
                        m.p50_ms,
                        m.p90_ms,
                        m.p99_ms,
                        m.wrong_percent,
                        m.dropped,
                        show(m.cpu_us),
                        show(m.rss_mib),
                        show(m.max_rps)
                    );
                    if !m.stages_us.is_empty() {
                        let parts: Vec<String> = m
                            .stages_us
                            .iter()
                            .map(|(name, us)| format!("{name} {us:.0}"))
                            .collect();
                        println!("    mean us: {}", parts.join("  "));
                    }
                    if let Some(idle) = m.idle_rss_mib {
                        println!("    idle MiB: {idle:.0}");
                    }
                    runs.push(m);
                }
                Err(error) => {
                    println!("{:22} {cpus:8} FAILED: {error:#}", scenario.name);
                    failed.push(format!("{} ({cpus})", scenario.name));
                }
            }
        }
    }

    anyhow::ensure!(failed.is_empty(), "failed: {}", failed.join(", "));
    // A partial run is for looking at, not for the history.
    if filter.is_none() {
        results::save(if full { "full" } else { "quick" }, runs)?;
    }
    Ok(())
}
