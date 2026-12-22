//! Time ksbh spends in each proxy stage and each module, read from its Prometheus endpoint.

use ::std::collections::BTreeMap;

/// Seconds spent and observations made so far, per stage or module.
pub type Totals = BTreeMap<String, (f64, f64)>;

pub async fn scrape() -> anyhow::Result<Totals> {
    let text = reqwest::get("http://127.0.0.1:24442/metrics")
        .await?
        .text()
        .await?;
    let mut totals = Totals::new();
    for line in text.lines() {
        let Some((series, value)) = line.rsplit_once(' ') else {
            continue;
        };
        let Ok(value) = value.parse::<f64>() else {
            continue;
        };
        let (name, labels) = series.split_once('{').unwrap_or((series, ""));
        let label = |wanted: &str| {
            labels
                .split(',')
                .find_map(|pair| {
                    pair.trim_end_matches('}')
                        .strip_prefix(wanted)?
                        .strip_prefix("=\"")
                })
                .map_or("", |rest| rest.trim_end_matches('"'))
        };
        let (family, is_sum) = match (name.strip_suffix("_sum"), name.strip_suffix("_count")) {
            (Some(family), _) => (family, true),
            (_, Some(family)) => (family, false),
            _ => continue,
        };
        let key = match family {
            "ksbh_stage_duration_seconds" => format!("stage:{}", label("stage")),
            "ksbh_module_exec_time_seconds" => {
                format!("module:{}/{}", label("module_name"), label("event"))
            }
            _ => continue,
        };
        let entry = totals.entry(key).or_default();
        if is_sum {
            entry.0 += value;
        } else {
            entry.1 += value;
        }
    }
    Ok(totals)
}

/// Mean microseconds per observation between two scrapes.
pub fn mean_us(before: &Totals, after: &Totals) -> BTreeMap<String, f64> {
    after
        .iter()
        .filter_map(|(key, (seconds, count))| {
            let (old_seconds, old_count) = before.get(key).copied().unwrap_or_default();
            let observed = count - old_count;
            (observed > 0.0).then(|| (key.clone(), (seconds - old_seconds) / observed * 1e6))
        })
        .collect()
}
