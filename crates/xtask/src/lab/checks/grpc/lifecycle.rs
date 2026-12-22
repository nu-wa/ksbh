//! gRPC calls that outlive something: a long silence, a rolling update, the backend itself.

use ::std::{
    io::{BufRead, BufReader, Write},
    process::Stdio,
    thread::sleep,
    time::{Duration, Instant},
};

use xshell::cmd;

use super::{HOST, grpcurl};
use crate::lab::{Check, HTTPS_PORT};

pub fn checks() -> Vec<Check> {
    vec![
        Check {
            name: "grpc/stream-silent-for-3-minutes",
            known: None,
            run: |lab| {
                let mut child = grpcurl(lab, Some(HOST))
                    .args(["-d", "@"])
                    .arg(format!("127.0.0.1:{HTTPS_PORT}"))
                    .arg("grpcbin.GRPCBin/DummyBidirectionalStreamStream")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()?;
                let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take())
                else {
                    anyhow::bail!("grpcurl has no stdin or stdout");
                };
                let mut lines = BufReader::new(output).lines();

                let result = (|| {
                    for (message, silence) in [("before", 185), ("after", 0)] {
                        writeln!(input, r#"{{"f_string":"{message}"}}"#)?;
                        loop {
                            let Some(line) = lines.next() else {
                                anyhow::bail!("the stream ended before '{message}' was echoed");
                            };
                            if line?.contains(message) {
                                break;
                            }
                        }
                        sleep(Duration::from_secs(silence));
                    }
                    Ok(())
                })();
                drop(input);
                drop(lines);
                let output = child.wait_with_output()?;
                result.map_err(|error: anyhow::Error| {
                    error.context(String::from_utf8_lossy(&output.stderr).into_owned())
                })
            },
        },
        Check {
            name: "grpc/app-rolling-update",
            known: None,
            run: |lab| {
                let shell = &lab.shell;
                cmd!(shell, "kubectl -n lab rollout restart deployment/grpcbin")
                    .quiet()
                    .ignore_stdout()
                    .run()?;
                let started = Instant::now();
                let mut sent = 0;
                let mut failures = Vec::new();
                loop {
                    for _ in 0..10 {
                        sent += 1;
                        let output = grpcurl(lab, Some(HOST))
                            .arg(format!("127.0.0.1:{HTTPS_PORT}"))
                            .arg("grpcbin.GRPCBin/Empty")
                            .output()?;
                        if !output.status.success() {
                            failures.push(format!(
                                "{:.1}s: {}",
                                started.elapsed().as_secs_f64(),
                                String::from_utf8_lossy(&output.stderr)
                            ));
                        }
                    }
                    let status = cmd!(
                        shell,
                        "kubectl -n lab rollout status deployment/grpcbin --watch=false"
                    )
                    .quiet()
                    .read()?;
                    if status.contains("successfully rolled out") {
                        break;
                    }
                    anyhow::ensure!(
                        started.elapsed() < Duration::from_secs(180),
                        "the rollout did not finish: {status}"
                    );
                }
                anyhow::ensure!(
                    failures.is_empty(),
                    "{} of {sent} calls failed, first: {:?}",
                    failures.len(),
                    failures.first()
                );
                Ok(())
            },
        },
        Check {
            name: "grpc/no-pods-is-unavailable",
            known: None,
            run: |lab| {
                // grpcurl normally asks the server what its methods look like, which needs a pod.
                let descriptors = lab.dir.join("tmp/grpcbin.protoset");
                let saved = grpcurl(lab, None)
                    .arg("-protoset-out")
                    .arg(&descriptors)
                    .args(["127.0.0.1:31006", "describe", "grpcbin.GRPCBin"])
                    .output()?;
                anyhow::ensure!(saved.status.success(), "could not save the descriptors");

                let shell = &lab.shell;
                cmd!(
                    shell,
                    "kubectl -n lab scale deployment/grpcbin --replicas=0"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                let gone = cmd!(
                    shell,
                    "kubectl -n lab wait --for=delete pod -l app=grpcbin --timeout=90s"
                )
                .quiet()
                .ignore_stdout()
                .run();
                let while_down = grpcurl(lab, Some(HOST))
                    .arg("-protoset")
                    .arg(&descriptors)
                    .arg(format!("127.0.0.1:{HTTPS_PORT}"))
                    .arg("grpcbin.GRPCBin/Empty")
                    .output();
                // Scaled back up before anything is asserted, so a failure does not break the lab.
                cmd!(
                    shell,
                    "kubectl -n lab scale deployment/grpcbin --replicas=2"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                cmd!(
                    shell,
                    "kubectl -n lab rollout status deployment/grpcbin --timeout=120s"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                gone?;
                let printed = String::from_utf8_lossy(&while_down?.stderr).into_owned();
                anyhow::ensure!(printed.contains("Code: Unavailable"), "{printed}");

                let deadline = Instant::now() + Duration::from_secs(20);
                loop {
                    let back = grpcurl(lab, Some(HOST))
                        .arg(format!("127.0.0.1:{HTTPS_PORT}"))
                        .arg("grpcbin.GRPCBin/Empty")
                        .output()?;
                    if back.status.success() {
                        return Ok(());
                    }
                    anyhow::ensure!(
                        Instant::now() < deadline,
                        "still failing 20s after the pods were ready: {}",
                        String::from_utf8_lossy(&back.stderr)
                    );
                    sleep(Duration::from_millis(500));
                }
            },
        },
    ]
}
