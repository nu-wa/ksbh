//! go-httpbin: each endpoint exercises one part of HTTP, so a difference from the direct answer
//! points at one thing.

use crate::lab::{Check, http::Via};

const HOST: &str = "httpbin.lab.localhost";
const DIRECT: Via = Via::Direct(31001);
const DRIP: &str = "/drip?duration=4s&numbytes=5&delay=0s";

pub fn checks() -> Vec<Check> {
    vec![
        Check {
            name: "httpbin/status-codes",
            known: None,
            run: |lab| {
                for code in [
                    200, 201, 204, 304, 400, 401, 403, 404, 418, 429, 500, 502, 503,
                ] {
                    let path = format!("/status/{code}");
                    let direct = lab.request(DIRECT, HOST, &path, &[])?;
                    for via in [Via::H1, Via::H2] {
                        let got = lab.request(via, HOST, &path, &[])?;
                        anyhow::ensure!(
                            got.status == direct.status && got.body == direct.body,
                            "{via:?} {path}: direct answered {} with {} bytes, KSBH {} with {} bytes",
                            direct.status,
                            direct.body.len(),
                            got.status,
                            got.body.len()
                        );
                    }
                }
                Ok(())
            },
        },
        Check {
            name: "httpbin/bodies-are-byte-identical",
            known: None,
            run: |lab| {
                for path in [
                    "/bytes/0",
                    "/bytes/1?seed=1",
                    "/bytes/102400?seed=2",
                    "/stream-bytes/102400?seed=3&chunk_size=777",
                    "/html",
                    "/image/png",
                ] {
                    let direct = lab.request(DIRECT, HOST, path, &[])?;
                    for via in [Via::H1, Via::H2] {
                        let got = lab.request(via, HOST, path, &[])?;
                        anyhow::ensure!(
                            got.status == 200 && got.body == direct.body,
                            "{via:?} {path}: status {}, {} bytes instead of {}",
                            got.status,
                            got.body.len(),
                            direct.body.len()
                        );
                    }
                }
                Ok(())
            },
        },
        Check {
            name: "httpbin/large-upload",
            known: None,
            run: |lab| {
                let file = lab.dir.join("tmp/upload");
                ::std::fs::write(&file, "0123456789abcdef".repeat(512 * 1024))?;
                let data = format!("@{}", file.display());
                let extra = [
                    "-X",
                    "POST",
                    "-H",
                    "content-type: text/plain",
                    "-H",
                    "expect:",
                    "--data-binary",
                    &data,
                ];
                for via in [Via::H1, Via::H2] {
                    let got = lab.request(via, HOST, "/anything", &extra)?;
                    let echoed: serde_json::Value =
                        serde_json::from_slice(&got.body).map_err(|error| {
                            anyhow::anyhow!("{via:?}: status {}, {error}", got.status)
                        })?;
                    let length = echoed
                        .get("data")
                        .and_then(|data| data.as_str())
                        .map_or(0, str::len);
                    anyhow::ensure!(
                        length == 8 << 20,
                        "{via:?}: backend received {length} bytes of 8 MiB"
                    );
                }
                Ok(())
            },
        },
        Check {
            name: "httpbin/expect-100-continue",
            known: None,
            run: |lab| {
                let extra = [
                    "-X",
                    "POST",
                    "-H",
                    "content-type: text/plain",
                    "-H",
                    "expect: 100-continue",
                    "--expect100-timeout",
                    "30",
                    "--max-time",
                    "10",
                    "--data-binary",
                    "hello",
                ];
                let got = lab.request(Via::H1, HOST, "/anything", &extra)?;
                anyhow::ensure!(got.status == 200, "status {}", got.status);
                Ok(())
            },
        },
        Check {
            name: "httpbin/path-and-query-untouched",
            known: None,
            run: |lab| {
                for path in [
                    "/anything/a%2Fb/c?x=%20&y=a+b&z=%26",
                    "/anything/caf%C3%A9?empty=&flag",
                    "/anything/semi;colon/at@sign?q=%3F",
                ] {
                    let direct = lab.request(DIRECT, HOST, path, &[])?;
                    let direct: serde_json::Value = serde_json::from_slice(&direct.body)?;
                    for via in [Via::H1, Via::H2] {
                        let got = lab.request(via, HOST, path, &[])?;
                        let got: serde_json::Value = serde_json::from_slice(&got.body)?;
                        anyhow::ensure!(
                            got.get("args") == direct.get("args")
                                && got
                                    .get("url")
                                    .and_then(|url| url.as_str())
                                    .map(|url| url.replacen("https:", "http:", 1))
                                    == direct
                                        .get("url")
                                        .and_then(|url| url.as_str())
                                        .map(str::to_string),
                            "{via:?} {path}: backend saw {got}, directly {direct}",
                        );
                    }
                }
                Ok(())
            },
        },
        Check {
            name: "httpbin/every-method",
            known: None,
            run: |lab| {
                for method in ["GET", "POST", "PUT", "PATCH", "DELETE", "PROPFIND"] {
                    for via in [Via::H1, Via::H2] {
                        let got = lab.request(via, HOST, "/anything", &["-X", method])?;
                        let echoed: serde_json::Value =
                            serde_json::from_slice(&got.body).map_err(|error| {
                                anyhow::anyhow!("{via:?} {method}: status {}, {error}", got.status)
                            })?;
                        anyhow::ensure!(
                            echoed.get("method").and_then(|seen| seen.as_str()) == Some(method),
                            "{via:?}: sent {method}, backend saw {echoed}",
                        );
                    }
                }
                Ok(())
            },
        },
        Check {
            name: "httpbin/head",
            known: None,
            run: |lab| {
                let direct = lab.request(DIRECT, HOST, "/html", &["-I"])?;
                for via in [Via::H1, Via::H2] {
                    let got = lab.request(via, HOST, "/html", &["-I"])?;
                    let length = |headers: &[(String, String)]| {
                        headers
                            .iter()
                            .find(|(name, _)| name == "content-length")
                            .cloned()
                    };
                    anyhow::ensure!(
                        got.status == direct.status
                            && length(&got.headers) == length(&direct.headers),
                        "{via:?}: status {}, {:?}; directly {}, {:?}",
                        got.status,
                        length(&got.headers),
                        direct.status,
                        length(&direct.headers)
                    );
                }
                Ok(())
            },
        },
        Check {
            name: "httpbin/range",
            known: None,
            run: |lab| {
                let extra = ["-H", "range: bytes=100-199"];
                let direct = lab.request(DIRECT, HOST, "/range/4096", &extra)?;
                for via in [Via::H1, Via::H2] {
                    let got = lab.request(via, HOST, "/range/4096", &extra)?;
                    anyhow::ensure!(
                        got.status == 206 && got.body == direct.body,
                        "{via:?}: status {}, {} bytes",
                        got.status,
                        got.body.len()
                    );
                }
                Ok(())
            },
        },
        Check {
            name: "httpbin/gzip-is-not-touched",
            known: None,
            run: |lab| {
                for via in [Via::H1, Via::H2] {
                    let got = lab.request(via, HOST, "/gzip", &["-H", "accept-encoding: gzip"])?;
                    anyhow::ensure!(
                        got.body.starts_with(&[0x1f, 0x8b])
                            && got
                                .headers
                                .iter()
                                .any(|(name, value)| name == "content-encoding" && value == "gzip"),
                        "{via:?}: status {}, the body is not the backend's gzip stream",
                        got.status
                    );
                }
                Ok(())
            },
        },
        Check {
            name: "httpbin/repeated-headers",
            known: None,
            run: |lab| {
                for via in [DIRECT, Via::H1, Via::H2] {
                    let got =
                        lab.request(via, HOST, "/response-headers?X-Lab=one&X-Lab=two", &[])?;
                    let values: Vec<&str> = got
                        .headers
                        .iter()
                        .filter(|(name, _)| name == "x-lab")
                        .map(|(_, value)| value.as_str())
                        .collect();
                    anyhow::ensure!(values == ["one", "two"], "{via:?}: got {values:?}");
                }
                Ok(())
            },
        },
        Check {
            name: "httpbin/backend-cookies",
            known: None,
            run: |lab| {
                for via in [DIRECT, Via::H1, Via::H2] {
                    let got = lab.request(via, HOST, "/cookies/set?first=1&second=2", &[])?;
                    let mut cookies: Vec<&str> = got
                        .headers
                        .iter()
                        .filter(|(name, value)| name == "set-cookie" && !value.starts_with("ksbh="))
                        .filter_map(|(_, value)| value.split(';').next())
                        .collect();
                    // go-httpbin sets them in no particular order.
                    cookies.sort_unstable();
                    anyhow::ensure!(
                        got.status == 302 && cookies == ["first=1", "second=2"],
                        "{via:?}: status {}, cookies {cookies:?}",
                        got.status
                    );
                }
                for via in [Via::H1, Via::H2] {
                    let got =
                        lab.request(via, HOST, "/cookies", &["-H", "cookie: first=1; second=2"])?;
                    let seen: serde_json::Value = serde_json::from_slice(&got.body)?;
                    anyhow::ensure!(
                        seen == serde_json::json!({"first": "1", "second": "2"}),
                        "{via:?}: backend saw {seen}"
                    );
                }
                Ok(())
            },
        },
        Check {
            name: "httpbin/responses-are-not-buffered-h2",
            known: None,
            run: |lab| {
                let got = lab.request(Via::H2, HOST, DRIP, &[])?;
                anyhow::ensure!(
                    got.body.len() == 5 && got.first_byte_seconds < 2.0,
                    "{} bytes, first after {:.1}s of a 4s response",
                    got.body.len(),
                    got.first_byte_seconds
                );
                Ok(())
            },
        },
        Check {
            name: "httpbin/responses-are-not-buffered-h1",
            known: None,
            run: |lab| {
                let got = lab.request(Via::H1, HOST, DRIP, &[])?;
                anyhow::ensure!(
                    got.body.len() == 5 && got.first_byte_seconds < 2.0,
                    "{} bytes, first after {:.1}s of a 4s response",
                    got.body.len(),
                    got.first_byte_seconds
                );
                Ok(())
            },
        },
        Check {
            name: "httpbin/server-sent-events",
            known: None,
            run: |lab| {
                for via in [Via::H1, Via::H2] {
                    let got = lab.request(via, HOST, "/sse?count=5&duration=3s", &[])?;
                    let events = String::from_utf8_lossy(&got.body)
                        .matches("event: ping")
                        .count();
                    anyhow::ensure!(events == 5, "{via:?}: {events} events of 5");
                }
                Ok(())
            },
        },
    ]
}
