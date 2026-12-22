use ::std::path::Path;

use anyhow::Context;

/// What the load hits: ksbh, nginx as a comparison proxy, or the upstream directly (the client's
/// own ceiling).
#[derive(Debug, Default, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    #[default]
    Ksbh,
    Nginx,
    Upstream,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Scenario {
    pub name: String,
    #[serde(default)]
    pub target: Target,
    /// Requests per second for the fixed-rate run, the one latencies come from.
    pub rate: u32,
    /// File in `bench/k6`.
    #[serde(default = "default_script")]
    pub script: String,
    #[serde(default = "default_path")]
    pub path: String,
    #[serde(default = "default_expect")]
    pub expect: Vec<u16>,
    /// Part of the short run, the one with no filter and no `--full`.
    #[serde(default)]
    pub ci: bool,
    /// Part of the `--full` run as well. Scenarios that are neither run only when named.
    #[serde(default)]
    pub full: bool,
    /// Sends the load over TLS, to this host name.
    pub tls: Option<String>,
    #[serde(default)]
    pub http1: bool,
    #[serde(default)]
    pub new_connections: bool,
    /// Every virtual user is a different client, through `X-Forwarded-For`.
    #[serde(default)]
    pub addresses: bool,
    /// Starts Dex as the OIDC provider.
    #[serde(default)]
    pub dex: bool,
    /// Leaves `proxy.https_redirect` on, so plain HTTP is redirected. Off for every other
    /// scenario, which sends its load over HTTP.
    #[serde(default)]
    pub https_redirect: bool,
    /// `DEBUG_LEVEL` for ksbh. The request log is off unless a scenario asks for it.
    #[serde(default = "default_log")]
    pub log: String,
    /// The file provider's configuration. `UPSTREAM`, `CERT` and `KEY` are replaced.
    pub provider: Option<serde_json::Value>,
}

fn default_script() -> String {
    "get.js".to_string()
}

fn default_path() -> String {
    "/".to_string()
}

fn default_expect() -> Vec<u16> {
    vec![200]
}

fn default_log() -> String {
    "info,ksbh_core::proxy::service::logging=warn".to_string()
}

/// Loads every scenario in `dir` whose name contains `filter`, sorted by name.
pub fn load_all(dir: &Path, filter: Option<&str>) -> anyhow::Result<Vec<Scenario>> {
    let mut scenarios = Vec::new();
    for entry in ::std::fs::read_dir(dir)? {
        let path = entry?.path();
        let text = ::std::fs::read_to_string(&path)?;
        let scenario: Scenario = serde_yaml_bw::from_str(&text)
            .with_context(|| format!("parse scenario {}", path.display()))?;
        if filter.is_none_or(|filter| scenario.name.contains(filter)) {
            scenarios.push(scenario);
        }
    }
    scenarios.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(scenarios)
}
