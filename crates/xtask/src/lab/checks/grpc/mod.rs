//! grpcbin, called with grpcurl. gRPC needs HTTP/2 all the way to the backend, and puts its status
//! in trailers, so most checks are "grpcurl prints the same as against grpcbin directly".

mod lifecycle;

use ::std::process::Command;

use crate::lab::{Check, HTTPS_PORT, Lab};

const HOST: &str = "grpc.lab.localhost";
const TLS_HOST: &str = "grpc-tls.lab.localhost";

pub fn checks() -> Vec<Check> {
    let mut checks = vec![
        Check {
            name: "grpc/unary",
            known: None,
            run: |lab| same(lab, HOST, "DummyUnary", r#"{"f_string":"hello"}"#),
        },
        Check {
            name: "grpc/server-stream",
            known: None,
            run: |lab| same(lab, HOST, "DummyServerStream", r#"{"f_string":"hello"}"#),
        },
        Check {
            name: "grpc/client-stream",
            known: None,
            run: |lab| {
                let messages = r#"{"f_string":"hello"} "#.repeat(10);
                same(lab, HOST, "DummyClientStream", &messages)
            },
        },
        Check {
            name: "grpc/bidirectional-stream",
            known: None,
            run: |lab| {
                let messages = r#"{"f_string":"one"} {"f_string":"two"} {"f_string":"three"}"#;
                same(lab, HOST, "DummyBidirectionalStreamStream", messages)
            },
        },
        Check {
            name: "grpc/error-status",
            known: None,
            run: |lab| {
                for code in [5, 7, 9, 13, 16] {
                    let message = format!(r#"{{"code":{code},"reason":"asked for {code}"}}"#);
                    same(lab, HOST, "SpecificError", &message)?;
                }
                Ok(())
            },
        },
        Check {
            name: "grpc/metadata",
            known: None,
            run: |lab| {
                let output = grpcurl(lab, Some(HOST))
                    .args(["-H", "x-lab-marker: through-ksbh", "-d", "{}"])
                    .arg(format!("127.0.0.1:{HTTPS_PORT}"))
                    .arg("grpcbin.GRPCBin/HeadersUnary")
                    .output()?;
                let printed = String::from_utf8_lossy(&output.stdout);
                anyhow::ensure!(
                    output.status.success() && printed.contains("through-ksbh"),
                    "{printed}{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                Ok(())
            },
        },
        Check {
            name: "grpc/tls-backend",
            known: None,
            run: |lab| {
                same(lab, TLS_HOST, "DummyUnary", r#"{"f_string":"hello"}"#)?;
                same(
                    lab,
                    TLS_HOST,
                    "DummyServerStream",
                    r#"{"f_string":"hello"}"#,
                )?;
                let messages = r#"{"f_string":"one"} {"f_string":"two"}"#;
                same(lab, TLS_HOST, "DummyBidirectionalStreamStream", messages)?;
                let error = r#"{"code":9,"reason":"over tls"}"#;
                same(lab, TLS_HOST, "SpecificError", error)
            },
        },
    ];
    checks.extend(lifecycle::checks());
    checks
}

/// grpcurl through KSBH as `host`, or straight to grpcbin without one. The address and method are
/// left to the caller.
fn grpcurl(lab: &Lab, host: Option<&str>) -> Command {
    let mut command = Command::new("mise");
    command.args(["x", "--", "grpcurl", "-max-time", "240"]);
    match host {
        Some(host) => command
            .arg("-cacert")
            .arg(lab.dir.join("ca.crt"))
            .arg("-authority")
            .arg(format!("{host}:{HTTPS_PORT}")),
        None => command.arg("-plaintext"),
    };
    command
}

fn same(lab: &Lab, host: &str, method: &str, messages: &str) -> anyhow::Result<()> {
    let method = format!("grpcbin.GRPCBin/{method}");
    let direct = grpcurl(lab, None)
        .args(["-d", messages, "127.0.0.1:31006", &method])
        .output()?;
    let got = grpcurl(lab, Some(host))
        .args(["-d", messages])
        .arg(format!("127.0.0.1:{HTTPS_PORT}"))
        .arg(&method)
        .output()?;
    anyhow::ensure!(
        !direct.stdout.is_empty() || direct.stderr.starts_with(b"ERROR:\n  Code:"),
        "grpcbin itself answered {method} with: {}",
        String::from_utf8_lossy(&direct.stderr)
    );
    anyhow::ensure!(
        (got.status.code(), &got.stdout, &got.stderr)
            == (direct.status.code(), &direct.stdout, &direct.stderr),
        "{method} through {host}:\n{}{}\ndirectly:\n{}{}",
        String::from_utf8_lossy(&got.stdout),
        String::from_utf8_lossy(&got.stderr),
        String::from_utf8_lossy(&direct.stdout),
        String::from_utf8_lossy(&direct.stderr)
    );
    Ok(())
}
