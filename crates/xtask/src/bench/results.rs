//! Benchmark results on disk. They are meant to be committed, so runs can be compared over time.

use ::std::{fs, path::Path};

use xshell::{Shell, cmd};

use crate::REPO_ROOT;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Results {
    pub date: String,
    pub commit: String,
    /// The working tree had uncommitted changes.
    pub dirty: bool,
    pub cpu: String,
    pub mode: String,
    pub runs: Vec<Measurement>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Measurement {
    pub scenario: String,
    pub pinned: bool,
    pub rate: u32,
    pub p50_ms: f64,
    pub p90_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    pub wrong_percent: f64,
    pub dropped: f64,
    /// CPU time ksbh used per request, in microseconds. Absent for targets that are not ksbh.
    pub cpu_us: Option<f64>,
    pub rss_mib: Option<f64>,
    /// Resident memory 5 seconds after the load stopped, when an allocator that holds on to freed
    /// memory has had time to give it back.
    #[serde(default)]
    pub idle_rss_mib: Option<f64>,
    /// Requests per second with 64 clients going as fast as they can. Only measured by `--full`.
    pub max_rps: Option<f64>,
    /// Mean microseconds ksbh spent per proxy stage (`stage:request_filter`) and per module event
    /// (`module:limit/request`), from its own metrics during the fixed-rate run.
    #[serde(default)]
    pub stages_us: ::std::collections::BTreeMap<String, f64>,
}

pub fn save(mode: &str, runs: Vec<Measurement>) -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    let commit = cmd!(shell, "git rev-parse --short HEAD").quiet().read()?;
    let dirty = !cmd!(shell, "git status --porcelain")
        .quiet()
        .read()?
        .is_empty();
    let date = cmd!(shell, "date +%F_%H%M").quiet().read()?;
    let cpu = fs::read_to_string("/proc/cpuinfo")?
        .lines()
        .find_map(|line| line.strip_prefix("model name"))
        .map(|rest| rest.trim_start_matches([' ', '\t', ':']).to_string())
        .unwrap_or_default();

    let results = Results {
        date,
        commit,
        dirty,
        cpu,
        mode: mode.to_string(),
        runs,
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("bench/results")
        .join(format!("{}_{}_{mode}.json", results.date, results.commit));
    fs::write(&path, serde_json::to_string_pretty(&results)?)?;
    println!("\nsaved {}", path.display());
    Ok(())
}

/// Compares the newest result file with the newest earlier one of the same mode. Regressions are judged on CPU per request, which is far
/// steadier between runs than latency or throughput.
pub fn compare() -> anyhow::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/results");
    let mut files = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            files.push(path);
        }
    }
    files.sort();
    let mut newest_first = files.iter().rev();
    let Some(after) = newest_first.next() else {
        anyhow::bail!("no result files in {}", dir.display());
    };
    let after: Results = serde_json::from_slice(&fs::read(after)?)?;
    let mut before = None;
    for path in newest_first {
        let results: Results = serde_json::from_slice(&fs::read(path)?)?;
        if results.mode == after.mode {
            before = Some(results);
            break;
        }
    }
    let Some(before) = before else {
        anyhow::bail!("there is no earlier {} run to compare with", after.mode);
    };
    println!(
        "{} {} ({})  ->  {} {} ({})",
        before.date, before.commit, before.mode, after.date, after.commit, after.mode
    );
    if before.cpu != after.cpu {
        println!("warning: these were measured on different CPUs");
    }

    let mut regressions = 0;
    for new in &after.runs {
        let Some(old) = before
            .runs
            .iter()
            .find(|old| old.scenario == new.scenario && old.pinned == new.pinned)
        else {
            continue;
        };
        let (Some(old_cpu), Some(new_cpu)) = (old.cpu_us, new.cpu_us) else {
            continue;
        };
        let change = 100.0 * (new_cpu / old_cpu - 1.0);
        let verdict = if change > 10.0 {
            regressions += 1;
            "  REGRESSION"
        } else {
            ""
        };
        let pinned = if new.pinned { "pinned" } else { "unpinned" };
        println!(
            "{:22} {pinned:8}  {old_cpu:7.0} -> {new_cpu:7.0} us/req  {change:+6.1}%   p99 {:6.1} -> {:6.1} ms{verdict}",
            new.scenario, old.p99_ms, new.p99_ms
        );
    }
    anyhow::ensure!(
        regressions == 0,
        "{regressions} scenarios got more than 10% slower"
    );
    Ok(())
}
