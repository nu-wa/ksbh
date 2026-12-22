//! Reads the CPU time and memory of a running process from `/proc`. Linux only.

use ::std::fs;

use anyhow::{Context, bail};

/// Clock ticks per second for `utime` and `stime` in `/proc/<pid>/stat` (`USER_HZ`). It is 100
/// on Linux, which is what `getconf CLK_TCK` reports on the benchmark machine.
pub const CLOCK_TICKS_PER_SEC: f64 = 100.0;

/// CPU and memory counters read from `/proc` at one moment.
#[derive(Clone, Copy)]
pub struct Usage {
    /// User plus system CPU time since the process started, in clock ticks.
    pub cpu_ticks: u64,
    /// Resident memory now, in KiB (`VmRSS`).
    pub rss_kb: u64,
}

pub fn read(pid: u32) -> anyhow::Result<Usage> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).context("reading process stat")?;
    // The command name is in parentheses and can contain spaces, so split after the last ')'.
    // The remaining fields start at field 3 (state), so utime and stime are at indexes 11 and 12.
    let Some((_, rest)) = stat.rsplit_once(") ") else {
        bail!("unexpected format in /proc/{pid}/stat");
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let (Some(utime), Some(stime)) = (fields.get(11), fields.get(12)) else {
        bail!("/proc/{pid}/stat has too few fields");
    };
    let cpu_ticks = utime.parse::<u64>()? + stime.parse::<u64>()?;

    let status =
        fs::read_to_string(format!("/proc/{pid}/status")).context("reading process status")?;
    let mut rss_kb: Option<u64> = None;
    for line in status.lines() {
        let mut parts = line.split_whitespace();
        let key = parts.next();
        let value = parts.next().and_then(|value| value.parse::<u64>().ok());
        if let (Some("VmRSS:"), Some(value)) = (key, value) {
            rss_kb = Some(value);
        }
    }
    let Some(rss_kb) = rss_kb else {
        bail!("/proc/{pid}/status has no VmRSS");
    };

    Ok(Usage { cpu_ticks, rss_kb })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::read;

    #[test]
    fn reads_the_current_process() -> anyhow::Result<()> {
        let usage = read(::std::process::id())?;

        anyhow::ensure!(usage.rss_kb > 0, "resident memory should be non-zero");
        Ok(())
    }
}
