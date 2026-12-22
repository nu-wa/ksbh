//! One k6 run and what came out of it.

use ::std::path::Path;

use serde_json::Value;

use super::{
    process::{HTTP, HTTPS},
    scenario::{Scenario, Target},
};

pub struct K6Run {
    pub requests: f64,
    /// Every request k6 sent, including setup and bots. CPU per request divides by this.
    pub all_requests: f64,
    pub p50_ms: f64,
    pub p90_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    /// Responses that were not what the scenario expects, in percent.
    pub wrong_percent: f64,
    /// Requests k6 could not start on time because all its virtual users were still waiting.
    pub dropped: f64,
}

pub async fn run(
    scenario: &Scenario,
    dir: &Path,
    upstream_port: u16,
    mode: &str,
    seconds: u64,
    cpus: Option<&str>,
) -> anyhow::Result<K6Run> {
    let base = match (&scenario.tls, scenario.target) {
        (Some(host), _) => format!("https://{host}:{HTTPS}"),
        (None, Target::Upstream) => format!("http://127.0.0.1:{upstream_port}"),
        (None, _) => format!("http://127.0.0.1:{HTTP}"),
    };
    let hosts: serde_json::Map<String, Value> = [
        "bench.test",
        "sso.test",
        "challenge.test",
        "nobody.test",
        "down.test",
        "broken.test",
    ]
    .into_iter()
    .map(|name| (name.to_string(), Value::from("127.0.0.1")))
    .collect();
    let expect: Vec<String> = scenario.expect.iter().map(u16::to_string).collect();
    let summary = dir.join("summary.json");
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("bench/k6")
        .join(&scenario.script);

    let mut command = match cpus {
        Some(cpus) => {
            let mut command = tokio::process::Command::new("taskset");
            command.args(["-c", cpus, "k6"]);
            command
        }
        None => tokio::process::Command::new("k6"),
    };
    command
        .args(["run", "--quiet", "--no-usage-report"])
        .arg(script)
        .env("BASE", base)
        .env("PATH_", &scenario.path)
        .env("EXPECT", expect.join(","))
        .env("MODE", mode)
        .env("RATE", scenario.rate.to_string())
        .env("DURATION", format!("{seconds}s"))
        .env("HOSTS", Value::Object(hosts).to_string())
        .env("ADDRESSES", scenario.addresses.to_string())
        .env("NEW_CONNECTIONS", scenario.new_connections.to_string())
        .env("SUMMARY", &summary)
        .kill_on_drop(true);
    if scenario.http1 {
        command.env("GODEBUG", "http2client=0");
    }
    let output = command.output().await?;
    ::std::fs::write(dir.join("k6.log"), &output.stderr)?;
    anyhow::ensure!(
        output.status.success() && summary.exists(),
        "k6 failed: {}",
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .filter(|line| line.contains("rror"))
            .take(3)
            .collect::<Vec<_>>()
            .join(" | ")
    );

    let metrics: Value = serde_json::from_slice(&::std::fs::read(&summary)?)?;
    ::std::fs::remove_file(&summary)?;
    let value = |metric: &str, key: &str| {
        metrics
            .get(metric)
            .and_then(|metric| metric.get("values"))
            .and_then(|values| values.get(key))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
    };
    let requests = value("http_reqs{kind:main}", "count");
    anyhow::ensure!(requests > 0.0, "k6 sent no measured requests");
    let wrong_percent = 100.0 * value("checks{kind:main}", "fails") / requests;
    anyhow::ensure!(
        wrong_percent == 0.0,
        "{wrong_percent:.3}% of the answers were wrong"
    );
    // `http_req_duration` leaves out connecting and the TLS handshake.
    let duration = if scenario.new_connections {
        "iteration_duration"
    } else {
        "http_req_duration{kind:main}"
    };
    Ok(K6Run {
        requests,
        all_requests: value("http_reqs", "count"),
        p50_ms: value(duration, "p(50)"),
        p90_ms: value(duration, "p(90)"),
        p99_ms: value(duration, "p(99)"),
        p999_ms: value(duration, "p(99.9)"),
        wrong_percent,
        dropped: value("dropped_iterations", "count"),
    })
}
