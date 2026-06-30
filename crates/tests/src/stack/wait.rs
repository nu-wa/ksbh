use ::std::time::Duration;

use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::Pod;
use kube::api::{ListParams, LogParams};
use kube::runtime::wait::await_condition;

use super::TestStack;

impl TestStack {
    /// Poll ksbh's HTTP listener at `host:path` until it returns
    /// `expected_status`. 30s timeout, 500ms backoff. On timeout, panics
    /// with the tail of the ksbh pod logs.
    pub async fn wait_for_route(
        &self,
        host: &str,
        path: &str,
        expected_status: u16,
    ) -> reqwest::Response {
        let start = tokio::time::Instant::now();
        let timeout = tokio::time::Duration::from_secs(30);
        let backoff = tokio::time::Duration::from_millis(500);
        let url = format!("{}{}", self.cfg.http_addr, path);
        let mut last_error = String::new();

        while start.elapsed() < timeout {
            match self
                .client
                .get(&url)
                .header(reqwest::header::HOST, host)
                .send()
                .await
            {
                Ok(response) if response.status().as_u16() == expected_status => return response,
                Ok(response) => {
                    last_error = format!(
                        "unexpected status {} for host {} path {}",
                        response.status(),
                        host,
                        path
                    );
                }
                Err(error) => {
                    last_error =
                        format!("request failed for host {} path {}: {}", host, path, error);
                }
            }

            tokio::time::sleep(backoff).await;
        }

        let pod_logs = self.tail_ksbh_pod_logs().await.unwrap_or_default();
        panic!(
            "timed out waiting for host {} path {} to return {}: {}\n\nksbh pod logs:\n{}",
            host, path, expected_status, last_error, pod_logs
        );
    }

    /// Like `wait_for_route` but also asserts the response body contains
    /// `fragment`. Returns the body on success.
    pub async fn wait_for_route_with_body(
        &self,
        host: &str,
        path: &str,
        expected_status: u16,
        fragment: &str,
    ) -> String {
        let start = tokio::time::Instant::now();
        let timeout = tokio::time::Duration::from_secs(30);
        let backoff = tokio::time::Duration::from_millis(500);
        let url = format!("{}{}", self.cfg.http_addr, path);
        let mut last_error = String::new();

        while start.elapsed() < timeout {
            match self
                .client
                .get(&url)
                .header(reqwest::header::HOST, host)
                .send()
                .await
            {
                Ok(response) => {
                    let status = response.status().as_u16();
                    match response.text().await {
                        Ok(body) if status == expected_status && body.contains(fragment) => {
                            return body;
                        }
                        Ok(body) => {
                            last_error = format!(
                                "unexpected status/body for host {} path {}: status={}, body=`{}`",
                                host, path, status, body
                            );
                        }
                        Err(error) => {
                            last_error = format!(
                                "failed to read body while waiting for host {} path {}: {}",
                                host, path, error
                            );
                        }
                    }
                }
                Err(error) => {
                    last_error =
                        format!("request failed for host {} path {}: {}", host, path, error);
                }
            }

            tokio::time::sleep(backoff).await;
        }

        let pod_logs = self.tail_ksbh_pod_logs().await.unwrap_or_default();
        panic!(
            "timed out waiting for host {} path {} to return {} with body containing `{}`: {}\n\nksbh pod logs:\n{}",
            host, path, expected_status, fragment, last_error, pod_logs
        );
    }

    /// List the stack's Deployments and wait for each one to report
    /// `condition.type=Available, status=True` (120s timeout — the stack
    /// images are pre-loaded into kind by the e2e task). On timeout, dumps
    /// deployment conditions + pod events into the panic.
    pub(super) async fn wait_for_deployments(&self) {
        let api = kube::Api::<Deployment>::namespaced(self.kube.clone(), &self.namespace);
        let label_selector = format!("test={}", self.name);
        let deploys = match api
            .list(&ListParams::default().labels(&label_selector))
            .await
        {
            Ok(list) => list,
            Err(error) => panic!(
                "list Deployments in {} with label_selector={label_selector} failed: {error}",
                self.namespace
            ),
        };

        for dep in &deploys.items {
            let name = match dep.metadata.name.as_deref() {
                Some(n) if !n.is_empty() => n.to_string(),
                _ => continue,
            };
            let api_for_wait = api.clone();
            let cond = |obj: Option<&Deployment>| -> bool {
                match obj
                    .and_then(|d| d.status.as_ref())
                    .and_then(|s| s.conditions.as_ref())
                {
                    Some(cs) => cs
                        .iter()
                        .any(|c| c.type_ == "Available" && c.status == "True"),
                    None => false,
                }
            };
            let wait_name = name.clone();
            match tokio::time::timeout(
                Duration::from_secs(120),
                await_condition(api_for_wait, &wait_name, cond),
            )
            .await
            {
                Ok(Ok(Some(_))) => {}
                Ok(Ok(None)) => panic!(
                    "deployment {wait_name} vanished from namespace {} before becoming Available",
                    self.namespace
                ),
                Ok(Err(error)) => {
                    panic!("await_condition for {wait_name} failed: {error}");
                }
                Err(_) => {
                    let conditions_str = api
                        .get(&wait_name)
                        .await
                        .ok()
                        .and_then(|d| d.status)
                        .and_then(|s| s.conditions)
                        .map(|cs| format!("{cs:#?}"))
                        .unwrap_or_else(|| "<none>".to_string());
                    // Fetch pods matching the deployment label selector.
                    let pod_api = kube::Api::<Pod>::namespaced(self.kube.clone(), &self.namespace);
                    let pod_diag = match pod_api
                        .list(&ListParams::default().labels(&label_selector))
                        .await
                    {
                        Ok(list) => {
                            let mut s = String::new();
                            for p in &list.items {
                                let pn = p.metadata.name.as_deref().unwrap_or("<unnamed>");
                                let phase = p
                                    .status
                                    .as_ref()
                                    .and_then(|st| st.phase.as_deref())
                                    .unwrap_or("Unknown");
                                let state_info: Vec<String> = p
                                    .status
                                    .as_ref()
                                    .and_then(|st| st.container_statuses.as_ref())
                                    .map(|cs| {
                                        cs.iter()
                                            .filter_map(|c| {
                                                if let Some(st) = c.state.as_ref() {
                                                    if let Some(w) = st.waiting.as_ref() {
                                                        Some(format!(
                                                            "{}: {}",
                                                            w.reason.as_deref().unwrap_or(""),
                                                            w.message.as_deref().unwrap_or("")
                                                        ))
                                                    } else if let Some(t) = st.terminated.as_ref() {
                                                        Some(format!(
                                                            "exit={}: {}",
                                                            t.exit_code,
                                                            t.reason.as_deref().unwrap_or("")
                                                        ))
                                                    } else {
                                                        None
                                                    }
                                                } else {
                                                    None
                                                }
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                s.push_str(&format!(
                                    "  pod/{pn} phase={phase} state={state_info:?}\n"
                                ));
                            }
                            if s.is_empty() {
                                "<no pods found>".to_string()
                            } else {
                                s.trim().to_string()
                            }
                        }
                        Err(e) => format!("pod list failed: {e}"),
                    };
                    panic!(
                        "deployment {wait_name} in namespace {} did not become Available in 300s\n\
                         status.conditions = {conditions_str}\n\
                         pods:\n{pod_diag}",
                        self.namespace
                    );
                }
            }
        }
    }

    /// Best-effort tail of the ksbh pod logs. Used to enrich panic messages
    /// from `wait_for_route*`. Returns Ok("") if the logs cannot be fetched.
    /// The ksbh pod is provisioned by the e2e bootstrap in the base
    /// namespace, so we look there (cluster-wide by label is the most
    /// robust).
    async fn tail_ksbh_pod_logs(&self) -> ::std::result::Result<String, ()> {
        let api = kube::Api::<Pod>::all(self.kube.clone());
        let pods = api
            .list(&ListParams::default().labels("app.kubernetes.io/name=ksbh"))
            .await
            .map_err(|_| ())?;
        let pod_name = match pods.items.first().and_then(|p| p.metadata.name.clone()) {
            Some(n) => n,
            None => return Ok(String::new()),
        };
        let lp = LogParams {
            tail_lines: Some(200),
            ..LogParams::default()
        };
        api.logs(&pod_name, &lp).await.map_err(|_| ())
    }
}
