//! Signs in at Authentik through its flow API, which is what its login page calls.

use ::std::collections::HashMap;

use super::{AUTHENTIK_PORT, HOST, HTTPS_PORT};

/// Returns the path and query Authentik sends the browser back to KSBH with.
pub async fn sign_in(authorize: &str) -> anyhow::Result<String> {
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let local = format!("http://127.0.0.1:{AUTHENTIK_PORT}");
    let public = format!("https://localhost:{HTTPS_PORT}");
    let mut cookies: HashMap<String, String> = HashMap::new();
    let mut url = authorize.replace(&public, "");
    // What to POST to `url`, when the previous response was a login stage that wants an answer.
    let mut answer: Option<serde_json::Value> = None;

    for _ in 0..30 {
        if let Some(callback) = url.strip_prefix(&format!("http://{HOST}")) {
            return Ok(callback.to_string());
        }
        let jar: Vec<String> = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let request = match answer.take() {
            Some(body) => http
                .post(format!("{local}{url}"))
                .header("content-type", "application/json")
                .body(body.to_string()),
            None => http.get(format!("{local}{url}")),
        };
        let response = request
            .header("accept", "application/json")
            .header("referer", format!("{local}/"))
            .header("cookie", jar.join("; "))
            .header(
                "x-authentik-csrf",
                cookies.get("authentik_csrf").cloned().unwrap_or_default(),
            )
            .send()
            .await?;
        for value in response.headers().get_all("set-cookie") {
            if let Some((name, value)) = value
                .to_str()?
                .split(';')
                .next()
                .and_then(|pair| pair.split_once('='))
            {
                cookies.insert(name.to_string(), value.to_string());
            }
        }

        if let Some(location) = response.headers().get("location") {
            let location = location.to_str()?.replace(&public, "").replace(&local, "");
            url = match location.strip_prefix('?') {
                Some(query) => format!("{}?{query}", url.split('?').next().unwrap_or_default()),
                None => location,
            };
            continue;
        }

        let status = response.status();
        let body = response.text().await?;
        if let Some(flow) = url.strip_prefix("/if/flow/") {
            let (slug, query) = flow.split_once("/?").unwrap_or((flow, ""));
            let query = query
                .replace('%', "%25")
                .replace('&', "%26")
                .replace('=', "%3D");
            url = format!("/api/v3/flows/executor/{slug}/?query={query}");
            continue;
        }

        let Ok(stage) = serde_json::from_str::<serde_json::Value>(&body) else {
            anyhow::bail!("Authentik answered {status} at {url}: {body}");
        };
        let field = |name: &str| stage.get(name).and_then(serde_json::Value::as_str);
        match field("component") {
            Some(component @ "ak-stage-identification") => {
                answer =
                    Some(serde_json::json!({ "component": component, "uid_field": "akadmin" }));
            }
            Some(component @ "ak-stage-password") => {
                answer =
                    Some(serde_json::json!({ "component": component, "password": "e2e-password" }));
            }
            Some("xak-flow-redirect") => {
                url = field("to").unwrap_or_default().replace(&public, "");
            }
            _ => anyhow::bail!("unexpected Authentik stage at {url}: {body}"),
        }
    }
    anyhow::bail!("Authentik never redirected back to KSBH")
}
