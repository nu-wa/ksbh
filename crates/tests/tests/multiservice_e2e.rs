//! S1 — Multi-service single host.
//!
//! Stack: `tests/kind/stacks/s1/`. Harness: `tests::stack::TestStack`.
//!
//! The stack defines one host (`s1.test.local`) served by three backends
//! (httpbin on `e2e-multiservice-api` and `e2e-multiservice-web`, plus the shared
//! `e2e-websocket-probe`) with one ingress-scoped module (`s1-pow`,
//! `requiresBody: true`) and one global module (`s1-robots`,
//! `weight: 200`, secret-backed content).
//!
//! Each test creates its own `TestStack` (the harness's `kubectl apply` is
//! idempotent) and tears it down on success. A panic in a test body skips
//! teardown; the next test run's apply is also idempotent, and the
//! `test=s1` label sweep in CI cleans up the rest.
//!
//! Several tests need to reach a backend through the routing layer. The
//! ingress's `s1-pow` module challenges unknown clients, so those tests
//! `replace_ingress` with a variant that carries
//! `ksbh.rs/excluded-modules: s1-pow`. The `s1-robots` global module stays
//! attached either way.

mod common;

use ::std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tests::stack::TestStack;

const APP_BASE_HOST: &str = "multiservice.test.local";
const WEBSOCKET_STEP_TIMEOUT: Duration = Duration::from_secs(10);

fn no_pow_ingress(base_host: &str) -> serde_json::Value {
    json!({
        "spec": {
            "ingressClassName": "ksbh",
            "rules": [
                {
                    "host": base_host,
                    "http": {
                        "paths": [
                            {
                                "path": "/hostname",
                                "pathType": "Exact",
                                "backend": {
                                    "service": {
                                        "name": "e2e-multiservice-api",
                                        "port": { "number": 80 }
                                    }
                                }
                            },
                            {
                                "path": "/ws",
                                "pathType": "Prefix",
                                "backend": {
                                    "service": {
                                        "name": "e2e-multiservice-websocket",
                                        "port": { "number": 80 }
                                    }
                                }
                            },
                            {
                                "path": "/",
                                "pathType": "Prefix",
                                "backend": {
                                    "service": {
                                        "name": "e2e-multiservice-web",
                                        "port": { "number": 80 }
                                    }
                                }
                            }
                        ]
                    }
                }
            ]
        },
        "metadata": {
            "annotations": {
                "ksbh.rs/excluded-modules": "multiservice-pow"
            }
        }
    })
}

#[tokio::test]
#[ignore = "requires local kind e2e environment with S1 stack (mise run e2e)"]
async fn path_routing_distinguishes_exact_api_from_prefix_slash() {
    let stack = TestStack::for_stack("multiservice").await;
    let host = stack.host();
    stack
        .replace_ingress("multiservice-ingress", no_pow_ingress(APP_BASE_HOST))
        .await;
    stack.wait_for_route(&host, "/", 200).await;
    let result: ::std::result::Result<(), String> = async {
        // Exact `/hostname` must win over the Prefix `/` catch-all and
        // land on the api backend. We assert on the 200 status — a 502
        // would mean the path didn't route or the backend is down.
        let response = stack.wait_for_route(&host, "/hostname", 200).await;
        let api_body = response
            .text()
            .await
            .expect("failed to read /hostname response body");
        assert!(
            !api_body.is_empty(),
            "expected non-empty /hostname response from e2e-multiservice-api"
        );

        // A path that does NOT match Exact `/hostname` must fall through
        // to the Prefix `/` rule and reach the web backend. httpbin's
        // `/get` echoes the request's `url` field; we assert on that
        // field, which proves the request was forwarded (not 404'd by
        // ksbh) and that the upstream responded with the expected path.
        let get_body = stack
            .wait_for_route_with_body(&host, "/get", 200, "\"url\"")
            .await;
        assert!(
            get_body.contains("/get"),
            "expected /get response to echo the request path, got `{}`",
            get_body
        );

        Ok(())
    }
    .await;
    result.unwrap();
    stack.teardown().await;
}

#[tokio::test]
#[ignore = "requires local kind e2e environment with S1 stack (mise run e2e)"]
async fn robots_txt_is_served_by_global_module() {
    let stack = TestStack::for_stack("multiservice").await;
    let result: ::std::result::Result<(), String> = async {
        let body = stack
            .wait_for_route_with_body(&stack.host(), "/robots.txt", 200, "User-agent:")
            .await;
        assert!(
            body.contains("User-agent:"),
            "expected /robots.txt to come from the global robots module, got `{}`",
            body
        );
        Ok(())
    }
    .await;
    stack.teardown().await;
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires local kind e2e environment with S1 stack (mise run e2e)"]
async fn pow_module_challenges_unknown_client() {
    let stack = TestStack::for_stack("multiservice").await;
    let result: ::std::result::Result<(), String> = async {
        let response = stack.wait_for_route(&stack.host(), "/", 401).await;
        let body = response
            .text()
            .await
            .expect("failed to read pow challenge response body");
        assert!(
            body.contains("pow") || body.contains("challenge") || body.contains("powForm"),
            "expected pow challenge page to mention pow/challenge, got `{}`",
            body
        );
        Ok(())
    }
    .await;
    stack.teardown().await;
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires local kind e2e environment with S1 stack (mise run e2e)"]
async fn weight_order_robots_beats_pow() {
    let stack = TestStack::for_stack("multiservice").await;
    let result: ::std::result::Result<(), String> = async {
        // s1-robots (weight 200) must short-circuit `/robots.txt` before
        // s1-pow (weight 100) sees the request. If the order were
        // reversed, POW would 401 an unknown client and the body would be
        // the challenge page, not the configured robots content.
        let body = stack
            .wait_for_route_with_body(&stack.host(), "/robots.txt", 200, "Disallow: /blocked")
            .await;
        assert!(
            body.contains("Disallow: /blocked"),
            "expected secret-backed robots content to surface, got `{}`",
            body
        );
        // Sanity: a non-robots path on the same host is still challenged
        // by POW, proving the module chain on non-robots paths is intact.
        stack.wait_for_route(&stack.host(), "/", 401).await;
        Ok(())
    }
    .await;
    stack.teardown().await;
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires local kind e2e environment with S1 stack (mise run e2e)"]
async fn body_required_module_forwards_body_to_upstream() {
    let stack = TestStack::for_stack("multiservice").await;
    let host = stack.host();
    // The s1-pow module has `requiresBody: true`. To verify that ksbh
    // buffers/inspects the body without dropping it on the floor, we
    // would normally POST through the full chain with a valid PoW cookie.
    // For the smoke assertion in this test, we exclude s1-pow and rely
    // on httpbin's `/post` to echo the JSON body back; the upstream
    // seeing the body byte-for-byte is the contract under test.
    stack
        .replace_ingress("multiservice-ingress", no_pow_ingress(APP_BASE_HOST))
        .await;
    stack.wait_for_route(&host, "/", 200).await;
    let result: ::std::result::Result<(), String> = async {
        // Wait for the upstream path to come up before POSTing; the
        // s1-backend pods may not be ready the instant the ingress is
        // reconciled.
        stack.wait_for_route(&host, "/get", 200).await;

        let url = format!("{}{}", stack.config().http_addr, "/post");
        let response = stack
            .http()
            .post(&url)
            .header(reqwest::header::HOST, &host)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body("{\"hello\":\"s1\"}")
            .send()
            .await
            .expect("POST /post request failed");
        assert_eq!(
            response.status().as_u16(),
            200,
            "POST /post expected 200, got {}",
            response.status()
        );
        let body = response
            .text()
            .await
            .expect("failed to read POST /post response body");
        assert!(
            body.contains("\"hello\""),
            "expected POST body to be echoed by httpbin, got `{}`",
            body
        );
        Ok(())
    }
    .await;
    stack.teardown().await;
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires local kind e2e environment with S1 stack (mise run e2e)"]
async fn websocket_upgrade_through_module_chain() {
    let stack = TestStack::for_stack("multiservice").await;
    let host = stack.host();
    stack
        .replace_ingress("multiservice-ingress", no_pow_ingress(APP_BASE_HOST))
        .await;
    let result: ::std::result::Result<(), String> = async {
        let ws_url = format!(
            "{}/ws",
            stack
                .config()
                .http_addr
                .replace("http://", "ws://")
                .trim_end_matches('/')
        );

        // WebSocket handshakes bypass HTTP module chains. ksbh will still
        // route by Host and path; the s1-pow module must not interfere
        // with the upgrade or the subsequent echo roundtrip.
        let mut request =
            tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(&ws_url)
                .expect("failed to build tungstenite request from ws URL");
        request.headers_mut().insert(
            http::header::HOST,
            http::HeaderValue::from_str(&host)
                .expect("failed to convert S1 host header to header value"),
        );

        // Wait for the WebSocket route to be ready by attempting a real
        // WebSocket connect. The Python websockets probe refuses plain HTTP
        // with 426, so a plain GET probe never sees 200 even when routing
        // is correct — we need an actual WebSocket handshake to verify the
        // route is live.
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(90);
        let mut last_err = String::new();
        let mut route_ready = false;
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(
                Duration::from_secs(5),
                tokio_tungstenite::connect_async(request.clone()),
            )
            .await
            {
                Ok(Ok(_)) => {
                    route_ready = true;
                    break;
                }
                Ok(Err(e)) => {
                    last_err = format!("{e}");
                }
                Err(_) => {
                    last_err = "ws connect timed out".to_string();
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        assert!(
            route_ready,
            "ws route never became ready within 90s: {last_err}"
        );

        // Retry up to 3 times: Colima port-forwards occasionally drop the
        // WebSocket handshake on the first attempt.
        let (mut socket, _response) = tokio::time::timeout(WEBSOCKET_STEP_TIMEOUT, async {
            let mut last_err = String::new();
            for _ in 0..3 {
                match tokio_tungstenite::connect_async(request.clone()).await {
                    Ok((s, r)) => return Ok((s, r)),
                    Err(e) => {
                        last_err = format!("{e}");
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                }
            }
            Err::<(_, _), _>(last_err)
        })
        .await
        .expect("timed out establishing ws websocket through ksbh")
        .expect("failed to complete ws handshake through ksbh");

        let ready = tokio::time::timeout(WEBSOCKET_STEP_TIMEOUT, socket.next())
            .await
            .expect("timed out waiting for websocket readiness frame")
            .expect("websocket stream ended before probe ready message")
            .expect("failed to read probe ready frame");
        match ready {
            tokio_tungstenite::tungstenite::Message::Text(text) => {
                assert_eq!(text, "ready", "unexpected websocket readiness frame");
            }
            other => panic!("expected websocket text readiness frame, got {other:?}"),
        }

        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                "ping".to_string(),
            ))
            .await
            .expect("failed to send websocket frame through ksbh");

        let echoed = tokio::time::timeout(WEBSOCKET_STEP_TIMEOUT, socket.next())
            .await
            .expect("timed out waiting for websocket echo frame")
            .expect("websocket stream ended before echo frame")
            .expect("failed to read websocket echo frame");
        match echoed {
            tokio_tungstenite::tungstenite::Message::Text(text) => {
                assert_eq!(
                    text, "echo:ping",
                    "unexpected websocket echo payload from {ws_url}"
                );
            }
            other => panic!("expected websocket text echo frame, got {other:?}"),
        }

        socket
            .close(None)
            .await
            .expect("failed to close websocket connection");

        Ok(())
    }
    .await;
    stack.teardown().await;
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires local kind e2e environment with S1 stack (mise run e2e)"]
async fn unknown_path_falls_back_to_prefix_catchall() {
    let stack = TestStack::for_stack("multiservice").await;
    let host = stack.host();
    stack
        .replace_ingress("multiservice-ingress", no_pow_ingress(APP_BASE_HOST))
        .await;
    stack.wait_for_route(&host, "/", 200).await;
    let result: ::std::result::Result<(), String> = async {
        // `/status/200` is a real httpbin endpoint reachable through the
        // Prefix `/` catch-all. A 404 here would mean ksbh failed to
        // route the unknown-looking path.
        let response = stack.wait_for_route(&host, "/status/200", 200).await;
        let _body = response
            .text()
            .await
            .expect("failed to read /status/200 response body");
        Ok(())
    }
    .await;
    stack.teardown().await;
    result.unwrap();
}
