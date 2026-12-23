//! Things that go wrong in a cluster, done on purpose while requests are running.

use ::std::{
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

use xshell::cmd;

use crate::lab::{Check, HTTPS_PORT, http::Via};

const HOST: &str = "httpbin.lab.localhost";

pub fn checks() -> Vec<Check> {
    vec![
        Check {
            name: "chaos/app-rolling-update",
            known: None,
            run: |lab| {
                // One slow upload that is in flight when the rollout starts, and quick requests
                // for as long as the rollout takes.
                let file = lab.dir.join("tmp/slow-upload");
                ::std::fs::write(&file, vec![b'a'; 4 << 20])?;
                let upload = Command::new("curl")
                    .args([
                        "-sS",
                        "--http1.1",
                        "--max-time",
                        "90",
                        "--limit-rate",
                        "400k",
                    ])
                    .args(["-o", "/dev/null", "-w", "%{http_code}", "-H", "expect:"])
                    .args(["-H", "content-type: text/plain", "--cacert"])
                    .arg(lab.dir.join("ca.crt"))
                    .args([
                        "--resolve",
                        &format!("{HOST}:{HTTPS_PORT}:127.0.0.1"),
                        "--data-binary",
                    ])
                    .arg(format!("@{}", file.display()))
                    .arg(format!("https://{HOST}:{HTTPS_PORT}/anything"))
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()?;
                sleep(Duration::from_secs(2));

                let shell = &lab.shell;
                cmd!(shell, "kubectl -n lab rollout restart deployment/httpbin")
                    .quiet()
                    .ignore_stdout()
                    .run()?;
                let started = Instant::now();
                let mut sent = 0;
                let mut failures = Vec::new();
                loop {
                    for _ in 0..10 {
                        sent += 1;
                        let at = started.elapsed().as_secs_f64();
                        match lab.request(Via::H1, HOST, "/status/200", &["--max-time", "10"]) {
                            Ok(reply) if reply.status == 200 => {}
                            Ok(reply) => {
                                failures.push(format!("{at:.1}s: status {}", reply.status))
                            }
                            Err(error) => failures.push(format!("{at:.1}s: {error}")),
                        }
                        sleep(Duration::from_millis(50));
                    }
                    let status = cmd!(
                        shell,
                        "kubectl -n lab rollout status deployment/httpbin --watch=false"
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

                let output = upload.wait_with_output()?;
                anyhow::ensure!(
                    output.stdout == b"200",
                    "the upload that was running answered {} {}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                anyhow::ensure!(
                    failures.is_empty(),
                    "{} of {sent} requests failed, first: {:?}",
                    failures.len(),
                    failures.first()
                );
                Ok(())
            },
        },
        Check {
            name: "chaos/app-pod-killed",
            known: None,
            run: |lab| {
                let shell = &lab.shell;

                let pods = cmd!(shell, "kubectl -n lab get pods -l app=httpbin -o name")
                    .quiet()
                    .read()?;
                let Some(pod) = pods.lines().next() else {
                    anyhow::bail!("httpbin has no pods");
                };
                cmd!(
                    shell,
                    "kubectl -n lab delete {pod} --grace-period=0 --force --wait=false"
                )
                .quiet()
                .ignore_stderr()
                .run()?;
                // Time for Kubernetes to take the pod out of the Service.
                sleep(Duration::from_secs(5));
                for n in 0..100 {
                    let got = lab.request(Via::H1, HOST, "/status/200", &["--max-time", "10"])?;
                    anyhow::ensure!(got.status == 200, "request {n} answered {}", got.status);
                }
                cmd!(
                    shell,
                    "kubectl -n lab rollout status deployment/httpbin --timeout=120s"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                Ok(())
            },
        },
        Check {
            name: "chaos/scale-to-zero-and-back",
            known: None,
            run: |lab| {
                let shell = &lab.shell;
                cmd!(
                    shell,
                    "kubectl -n lab scale deployment/httpbin --replicas=0"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                let gone = cmd!(
                    shell,
                    "kubectl -n lab wait --for=delete pod -l app=httpbin --timeout=90s"
                )
                .quiet()
                .ignore_stdout()
                .run();
                let started = Instant::now();
                let while_down = lab.request(Via::H1, HOST, "/status/200", &["--max-time", "30"]);
                let took = started.elapsed();
                // Scaled back up before anything is asserted, so a failure does not break the lab.
                cmd!(
                    shell,
                    "kubectl -n lab scale deployment/httpbin --replicas=2"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                cmd!(
                    shell,
                    "kubectl -n lab rollout status deployment/httpbin --timeout=120s"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                gone?;
                let while_down = while_down?;
                anyhow::ensure!(
                    matches!(while_down.status, 502..=504),
                    "with no pods KSBH answered {}",
                    while_down.status
                );
                anyhow::ensure!(
                    took < Duration::from_secs(10),
                    "with no pods KSBH took {took:.1?} to answer {}",
                    while_down.status
                );
                let deadline = Instant::now() + Duration::from_secs(20);
                loop {
                    let got = lab.request(Via::H1, HOST, "/status/200", &[])?;
                    if got.status == 200 {
                        return Ok(());
                    }
                    if Instant::now() > deadline {
                        // The checks after this one need a KSBH that routes to httpbin again.
                        cmd!(shell, "kubectl -n ksbh-lab rollout restart deployment/ksbh")
                            .quiet()
                            .ignore_stdout()
                            .run()?;
                        cmd!(
                            shell,
                            "kubectl -n ksbh-lab rollout status deployment/ksbh --timeout=180s"
                        )
                        .quiet()
                        .ignore_stdout()
                        .run()?;
                        sleep(Duration::from_secs(8));
                        anyhow::bail!(
                            "still answering {} 20s after the pods were ready",
                            got.status
                        );
                    }
                    sleep(Duration::from_millis(500));
                }
            },
        },
        Check {
            name: "chaos/certificate-rotated-during-a-download",
            known: None,
            run: |lab| {
                let connect = format!("{HOST}:{HTTPS_PORT}:127.0.0.1");
                let url =
                    format!("https://{HOST}:{HTTPS_PORT}/drip?duration=25s&numbytes=25&delay=0s");
                let ca = lab.dir.join("ca.crt");
                let shell = &lab.shell;
                let format = "%{certs}";
                let health = format!("https://{HOST}:{HTTPS_PORT}/status/200");
                let before = cmd!(
                    shell,
                    "curl -s --cacert {ca} --resolve {connect} -o /dev/null -w {format} {health}"
                )
                .quiet()
                .read()?;
                let download = Command::new("curl")
                    .args(["-sS", "--http2", "--max-time", "60", "--cacert"])
                    .arg(&ca)
                    .args(["--resolve", &connect, &url])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()?;
                sleep(Duration::from_secs(2));
                lab.issue_certificate()?;
                let deadline = Instant::now() + Duration::from_secs(20);
                let mut rotated = false;
                while !rotated && Instant::now() < deadline {
                    sleep(Duration::from_millis(500));
                    let now = cmd!(shell, "curl -s --cacert {ca} --resolve {connect} -o /dev/null -w {format} {health}").quiet().read()?;
                    rotated = now != before;
                }
                let output = download.wait_with_output()?;
                anyhow::ensure!(rotated, "the new certificate was not served within 20s");
                anyhow::ensure!(
                    output.status.success() && output.stdout.len() == 25,
                    "the download got {} of 25 bytes: {}",
                    output.stdout.len(),
                    String::from_utf8_lossy(&output.stderr)
                );
                Ok(())
            },
        },
        Check {
            name: "chaos/ksbh-accepts-while-terminating",
            known: None,
            run: |lab| {
                // Kubernetes keeps routing to a pod for a moment after telling it to stop. A
                // rolling update only loses requests when it hits that moment, so this asks the
                // stopping pod directly.
                let shell = &lab.shell;
                let fields = "jsonpath={.items[0].metadata.name} {.items[0].status.podIP}";
                let pod = cmd!(shell, "kubectl -n ksbh-lab get pods -l app.kubernetes.io/name=ksbh --field-selector=status.phase=Running -o {fields}").quiet().read()?;
                let Some((name, address)) = pod.split_once(' ') else {
                    anyhow::bail!("could not find the KSBH pod: {pod}");
                };
                let url = format!("http://{address}:8080/");
                let format = "%{http_code}";
                cmd!(shell, "kubectl -n ksbh-lab delete pod {name} --wait=false")
                    .quiet()
                    .ignore_stdout()
                    .run()?;
                sleep(Duration::from_secs(2));
                let answer = cmd!(shell, "docker exec ksbh-lab-control-plane curl -s --max-time 3 -o /dev/null -w {format} {url}").quiet().ignore_status().read();
                cmd!(
                    shell,
                    "kubectl -n ksbh-lab wait --for=delete pod/{name} --timeout=90s"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                cmd!(
                    shell,
                    "kubectl -n ksbh-lab rollout status deployment/ksbh --timeout=180s"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                sleep(Duration::from_secs(5));
                anyhow::ensure!(
                    answer? != "000",
                    "2s after being told to stop, the pod refused a new connection"
                );
                Ok(())
            },
        },
    ]
}
