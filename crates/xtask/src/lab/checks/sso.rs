//! An application behind the OIDC module, with Dex as the provider and Postgres behind KSBH.

use ::std::{thread::sleep, time::Duration};

use xshell::cmd;

use crate::lab::{Check, HTTPS_PORT, Lab, http::Via};

impl Lab {
    /// The status of the protected page for whoever holds the cookies in `tmp/sso-cookies`.
    fn sso_status(&self) -> anyhow::Result<String> {
        let ca = self.dir.join("ca.crt");
        let jar = self.dir.join("tmp/sso-cookies");
        let resolve = format!("sso.lab.localhost:{HTTPS_PORT}:127.0.0.1");
        let url = format!("https://sso.lab.localhost:{HTTPS_PORT}/get");
        let format = "%{http_code}";
        Ok(cmd!(self.shell, "curl -s --max-time 15 --cacert {ca} --resolve {resolve} -b {jar} -c {jar} -o /dev/null -w {format} {url}")
            .quiet()
            .ignore_status()
            .read()?)
    }

    /// Signs in at Dex the way a browser would, leaving the session in `tmp/sso-cookies`.
    fn sso_sign_in(&self) -> anyhow::Result<()> {
        let ca = self.dir.join("ca.crt");
        let jar = self.dir.join("tmp/sso-cookies");
        ::std::fs::write(&jar, "")?;
        let app = format!("sso.lab.localhost:{HTTPS_PORT}:127.0.0.1");
        let dex = "dex.lab.localhost:31443:127.0.0.1";
        let url = format!("https://sso.lab.localhost:{HTTPS_PORT}/get");
        let format = "\n%{url_effective}";
        let shell = &self.shell;
        let page = cmd!(shell, "curl -sSL --max-time 30 --cacert {ca} --resolve {app} --resolve {dex} -b {jar} -c {jar} -w {format} {url}").quiet().read()?;
        let Some((action, _)) = page
            .split_once("action=\"")
            .and_then(|(_, rest)| rest.split_once('"'))
        else {
            anyhow::bail!("expected Dex's login form, got: {page}");
        };
        let form = format!(
            "https://dex.lab.localhost:31443{}",
            action.replace("&amp;", "&")
        );
        let format = "\n%{http_code} %{url_effective}";
        let done = cmd!(shell, "curl -sSL --max-time 30 --cacert {ca} --resolve {app} --resolve {dex} -b {jar} -c {jar} -w {format} --data-urlencode login=admin@example.com --data-urlencode password=password {form}").quiet().read()?;
        let last = done.lines().last().unwrap_or_default();
        anyhow::ensure!(last == format!("200 {url}"), "signing in ended at {last}");
        Ok(())
    }
}

pub fn checks() -> Vec<Check> {
    vec![
        Check {
            name: "sso/sign-in",
            known: None,
            run: |lab| {
                ::std::fs::write(lab.dir.join("tmp/sso-cookies"), "")?;
                let before = lab.sso_status()?;
                anyhow::ensure!(
                    before == "302" || before == "303",
                    "a visitor who is not signed in got {before}"
                );
                lab.sso_sign_in()?;
                let after = lab.sso_status()?;
                anyhow::ensure!(after == "200", "after signing in the page answered {after}");
                Ok(())
            },
        },
        Check {
            name: "sso/survives-a-ksbh-restart",
            known: None,
            run: |lab| {
                lab.sso_sign_in()?;
                // KSBH writes sessions to Postgres in the background, about once a second.
                sleep(Duration::from_secs(3));
                let shell = &lab.shell;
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
                sleep(Duration::from_secs(5));
                let after = lab.sso_status()?;
                anyhow::ensure!(
                    after == "200",
                    "signed in before the restart, {after} after it"
                );
                Ok(())
            },
        },
        Check {
            name: "sso/survives-postgres-going-away",
            known: None,
            run: |lab| {
                lab.sso_sign_in()?;
                let shell = &lab.shell;
                cmd!(
                    shell,
                    "kubectl -n lab scale deployment/postgres --replicas=0"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                let gone = cmd!(
                    shell,
                    "kubectl -n lab wait --for=delete pod -l app=postgres --timeout=90s"
                )
                .quiet()
                .ignore_stdout()
                .run();
                // Long enough for Kubernetes to act on a failing readiness probe, which is
                // about 15 seconds. A site that uses no storage must not notice either way.
                let during: anyhow::Result<Vec<(String, u16)>> = (0..30)
                    .map(|_| {
                        sleep(Duration::from_secs(1));
                        let plain = lab.request(
                            Via::H1,
                            "httpbin.lab.localhost",
                            "/status/200",
                            &["--max-time", "5"],
                        );
                        Ok((lab.sso_status()?, plain.map_or(0, |reply| reply.status)))
                    })
                    .collect();
                cmd!(
                    shell,
                    "kubectl -n lab scale deployment/postgres --replicas=1"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                cmd!(
                    shell,
                    "kubectl -n lab rollout status deployment/postgres --timeout=120s"
                )
                .quiet()
                .ignore_stdout()
                .run()?;
                gone?;
                let during = during?;
                anyhow::ensure!(
                    during
                        .iter()
                        .all(|(sso, plain)| sso == "200" && *plain == 200),
                    "while Postgres was gone the signed-in user, and a site without modules, got {during:?}"
                );
                Ok(())
            },
        },
    ]
}
