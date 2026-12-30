use xshell::{Shell, cmd};

use crate::REPO_ROOT;

/// Every ksbh series gets the `image` of its pod, so each version can be told apart.
const JOIN: &str =
    r#" * on(pod) group_left(image) kube_pod_container_info{namespace="ksbh",container="ksbh"}"#;

/// What to ask, by name. `{r}` is the window, `{j}` the join that adds `image`.
const QUERIES: [(&str, &str); 24] = [
    (
        "version_started",
        r#"max by (image) (kube_pod_start_time{namespace="ksbh"}{j})"#,
    ),
    (
        "pod_age_seconds",
        r#"max by (image) (time() - kube_pod_start_time{namespace="ksbh"}{j})"#,
    ),
    (
        "requests_in_window",
        r#"sum by (image) (increase(ksbh_http_requests_total{namespace="ksbh"}[{r}]){j})"#,
    ),
    (
        "cpu_seconds_in_window",
        r#"sum by (image) (increase(container_cpu_usage_seconds_total{namespace="ksbh",container="ksbh"}[{r}]){j})"#,
    ),
    (
        "requests_per_second",
        r#"sum by (image) (rate(ksbh_http_requests_total{namespace="ksbh"}[{r}]){j})"#,
    ),
    (
        "requests_by_status",
        r#"sum by (image, status) (rate(ksbh_http_requests_total{namespace="ksbh"}[{r}]){j})"#,
    ),
    (
        "requests_by_target_and_outcome",
        r#"sum by (image, target, outcome) (rate(ksbh_http_requests_total{namespace="ksbh"}[{r}]){j})"#,
    ),
    (
        "server_error_share",
        r#"(sum by (image) (rate(ksbh_http_requests_total{namespace="ksbh",status=~"5.."}[{r}]){j}) or (sum by (image) (rate(ksbh_http_requests_total{namespace="ksbh"}[{r}]){j}) * 0)) / sum by (image) (rate(ksbh_http_requests_total{namespace="ksbh"}[{r}]){j})"#,
    ),
    (
        "response_time_p50",
        r#"histogram_quantile(0.5, sum by (image, le) (rate(ksbh_http_response_time_seconds_bucket{namespace="ksbh"}[{r}]){j}))"#,
    ),
    (
        "response_time_p95",
        r#"histogram_quantile(0.95, sum by (image, le) (rate(ksbh_http_response_time_seconds_bucket{namespace="ksbh"}[{r}]){j}))"#,
    ),
    (
        "response_time_p99",
        r#"histogram_quantile(0.99, sum by (image, le) (rate(ksbh_http_response_time_seconds_bucket{namespace="ksbh"}[{r}]){j}))"#,
    ),
    (
        "response_time_p99_by_target",
        r#"histogram_quantile(0.99, sum by (image, target, le) (rate(ksbh_http_response_time_seconds_bucket{namespace="ksbh"}[{r}]){j}))"#,
    ),
    (
        "response_time_p95_by_target",
        r#"histogram_quantile(0.95, sum by (image, target, le) (rate(ksbh_http_response_time_seconds_bucket{namespace="ksbh"}[{r}]){j}))"#,
    ),
    (
        "stage_time_p95",
        r#"histogram_quantile(0.95, sum by (image, stage, le) (rate(ksbh_stage_duration_seconds_bucket{namespace="ksbh"}[{r}]){j}))"#,
    ),
    (
        "stage_time_p99",
        r#"histogram_quantile(0.99, sum by (image, stage, le) (rate(ksbh_stage_duration_seconds_bucket{namespace="ksbh"}[{r}]){j}))"#,
    ),
    (
        "module_time_p95",
        r#"histogram_quantile(0.95, sum by (image, module_name, event, le) (rate(ksbh_module_exec_time_seconds_bucket{namespace="ksbh"}[{r}]){j}))"#,
    ),
    (
        "module_time_p50",
        r#"histogram_quantile(0.5, sum by (image, module_name, event, le) (rate(ksbh_module_exec_time_seconds_bucket{namespace="ksbh"}[{r}]){j}))"#,
    ),
    (
        "module_time_p99",
        r#"histogram_quantile(0.99, sum by (image, module_name, event, le) (rate(ksbh_module_exec_time_seconds_bucket{namespace="ksbh"}[{r}]){j}))"#,
    ),
    (
        "module_calls_per_second",
        r#"sum by (image, module_name, outcome) (rate(ksbh_module_exec_time_seconds_count{namespace="ksbh"}[{r}]){j})"#,
    ),
    (
        "proxy_errors_per_second",
        r#"sum by (image, source) (rate(ksbh_proxy_errors_total{namespace="ksbh"}[{r}]){j})"#,
    ),
    (
        "cpu_cores_used",
        r#"sum by (image) (rate(container_cpu_usage_seconds_total{namespace="ksbh",container="ksbh"}[{r}]){j})"#,
    ),
    (
        "cpu_throttled_share",
        r#"sum by (image) (rate(container_cpu_cfs_throttled_periods_total{namespace="ksbh",container="ksbh"}[{r}]){j}) / sum by (image) (rate(container_cpu_cfs_periods_total{namespace="ksbh",container="ksbh"}[{r}]){j})"#,
    ),
    (
        "memory_peak_bytes",
        r#"sum by (image) (max_over_time(container_memory_working_set_bytes{namespace="ksbh",container="ksbh"}[{r}]){j})"#,
    ),
    (
        "open_file_descriptors",
        r#"sum by (image) (max_over_time(process_open_fds{namespace="ksbh"}[{r}]){j})"#,
    ),
];

/// Asks a VictoriaMetrics or Prometheus for the numbers that matter for the proxy's performance,
/// as one value per series over the last `range` before `end`, and saves them as JSON. It only
/// sends GET requests to `/api/v1/query`, and the file holds no addresses, tokens or request
/// paths: only the labels the queries group by. Share the file, not the access.
///
/// A `rate` over a window longer than a version has run is divided by the whole window, so it reads
/// too low. Use `requests_in_window` and `cpu_seconds_in_window` with `pod_age_seconds`, or a
/// `--range` shorter than the age.
pub fn run(
    url: Option<&str>,
    range: Option<&str>,
    end: Option<&str>,
    output: Option<&str>,
) -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);

    let from_env = shell.var("KSBH_METRICS_URL").ok();
    let Some(url) = url.map(str::to_owned).or(from_env) else {
        anyhow::bail!("give the query URL with --url, or in KSBH_METRICS_URL");
    };
    let url = url.trim_end_matches('/');
    anyhow::ensure!(
        url.starts_with("http://") || url.starts_with("https://"),
        "the URL must start with http:// or https://"
    );
    let range = range.unwrap_or("1h");
    let digits = range.trim_end_matches(['s', 'm', 'h', 'd']);
    anyhow::ensure!(
        !digits.is_empty()
            && digits.len() + 1 == range.len()
            && digits.bytes().all(|byte| byte.is_ascii_digit()),
        "--range is a number and a unit, like 30m, 1h or 7d"
    );
    anyhow::ensure!(
        end.is_none_or(|end| !end.is_empty() && end.bytes().all(|byte| byte.is_ascii_digit())),
        "--end is a unix time in seconds"
    );

    let mut queries = Vec::new();
    let mut failed = 0;
    for (name, template) in QUERIES {
        let query = template.replace("{r}", range).replace("{j}", JOIN);
        let query_arg = format!("query={query}");
        let end_arg = end.map(|end| format!("time={end}"));
        let end_args: Vec<&str> = end_arg
            .iter()
            .flat_map(|arg| ["--data-urlencode", arg.as_str()])
            .collect();
        let target = format!("{url}/api/v1/query");
        let reply = cmd!(
            shell,
            "curl -fsS --max-time 60 --get --data-urlencode {query_arg} {end_args...} {target}"
        )
        .quiet()
        .read();

        let parsed = reply
            .map_err(|_error| "the request failed".to_owned())
            .and_then(|text| {
                serde_json::from_str::<serde_json::Value>(&text)
                    .map_err(|_error| "the answer is not JSON".to_owned())
            })
            .and_then(|value| {
                match value
                    .pointer("/data/result")
                    .and_then(serde_json::Value::as_array)
                {
                    Some(result)
                        if value.get("status").and_then(serde_json::Value::as_str)
                            == Some("success") =>
                    {
                        Ok(result.clone())
                    }
                    _ => Err("the answer has no result".to_owned()),
                }
            });

        match parsed {
            Ok(result) => {
                let series: Vec<serde_json::Value> = result
                    .iter()
                    .map(|item| {
                        // A quantile of nothing is NaN, which JSON cannot hold.
                        let value = item
                            .pointer("/value/1")
                            .and_then(serde_json::Value::as_str)
                            .and_then(|text| text.parse::<f64>().ok())
                            .filter(|number| number.is_finite());
                        serde_json::json!({"labels": item.get("metric"), "value": value})
                    })
                    .collect();
                println!("{name}: {} series", series.len());
                queries.push(serde_json::json!({"name": name, "query": query, "series": series}));
            }
            Err(error) => {
                failed += 1;
                println!("{name}: failed ({error})");
                queries.push(serde_json::json!({"name": name, "query": query, "error": error}));
            }
        }
    }
    anyhow::ensure!(
        failed < QUERIES.len(),
        "every query failed: check --url, and that it answers /api/v1/query"
    );

    let taken = ::std::time::SystemTime::now()
        .duration_since(::std::time::UNIX_EPOCH)?
        .as_secs();
    let snapshot = serde_json::json!({
        "taken_at_unix": taken,
        "window": range,
        "window_ends_at_unix": end.map_or(taken.to_string(), str::to_owned),
        "queries": queries,
    });
    let path = output.map_or_else(
        || format!("{REPO_ROOT}/target/metrics-snapshot/snapshot-{taken}.json"),
        str::to_owned,
    );
    if let Some(parent) = ::std::path::Path::new(&path).parent() {
        shell.create_dir(parent)?;
    }
    shell.write_file(&path, serde_json::to_string_pretty(&snapshot)? + "\n")?;
    println!(
        "\nsaved {path} ({failed} of {} queries failed)",
        QUERIES.len()
    );
    Ok(())
}
