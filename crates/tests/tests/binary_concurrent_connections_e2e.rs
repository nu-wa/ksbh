use std::sync::Arc;

use futures_util::future::join_all;

const CONCURRENT_REQUESTS: usize = 24;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn binary_file_provider_serves_many_concurrent_static_requests() {
    let routing_yaml = r#"
ingresses:
  - name: static-ingress
    host: static.test.local
    paths:
      - path: /
        type: prefix
        backend: static
"#;

    let mut fixture = tests::binary::BinaryFixture::new("static-concurrent", routing_yaml)
        .expect("failed to create binary fixture");

    let host_static_dir = fixture.static_dir().join("static.test.local");
    ::std::fs::create_dir_all(&host_static_dir)
        .expect("failed to create host-scoped static fixture dir");
    ::std::fs::write(
        host_static_dir.join("index.html"),
        "binary concurrent static fixture\n",
    )
    .expect("failed to write static fixture file");

    fixture.start().expect("failed to start ksbh binary");

    let client = tests::binary::build_http_client();
    let expected_body = "binary concurrent static fixture\n";
    tests::binary::wait_for_host_body(
        &client,
        &fixture.http_base_addr(),
        "/",
        "static.test.local",
        reqwest::StatusCode::OK,
        expected_body,
    )
    .await
    .unwrap_or_else(|error| {
        panic!(
            "static backend did not warm up before concurrency test: {error}\nlogs:\n{}",
            fixture.logs()
        )
    });

    let barrier = Arc::new(tokio::sync::Barrier::new(CONCURRENT_REQUESTS));
    let mut requests = Vec::with_capacity(CONCURRENT_REQUESTS);

    for _ in 0..CONCURRENT_REQUESTS {
        let client = client.clone();
        let barrier = barrier.clone();
        let base_addr = fixture.http_base_addr();
        requests.push(tokio::spawn(async move {
            barrier.wait().await;

            let response = client
                .get(format!("{base_addr}/"))
                .header(reqwest::header::HOST, "static.test.local")
                .header(reqwest::header::CONNECTION, "close")
                .send()
                .await
                .map_err(|error| format!("request failed: {error}"))?;

            let status = response.status();
            let body = response
                .text()
                .await
                .map_err(|error| format!("failed to read response body: {error}"))?;

            if status != reqwest::StatusCode::OK {
                return Err(format!("unexpected status {status} with body `{body}`"));
            }
            if body != expected_body {
                return Err(format!("unexpected body `{body}`"));
            }

            Ok::<(), String>(())
        }));
    }

    let results = join_all(requests).await;
    let failures: Vec<String> = results
        .into_iter()
        .enumerate()
        .filter_map(|(index, result)| match result {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(format!("request #{index}: {error}")),
            Err(error) => Some(format!("request #{index}: task join failed: {error}")),
        })
        .collect();

    assert!(
        failures.is_empty(),
        "concurrent requests failed:\n{}\nlogs:\n{}",
        failures.join("\n"),
        fixture.logs()
    );
}
