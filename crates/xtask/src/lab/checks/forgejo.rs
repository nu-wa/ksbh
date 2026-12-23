//! Forgejo: a real application with a login, and git, which verifies every byte it receives.

use xshell::cmd;

use crate::lab::{Check, Lab, http::Via};

const HOST: &str = "git.lab.localhost";
const PASSWORD: &str = "lab-password-1";

impl Lab {
    /// Creates the user the checks sign in as. Does nothing if it is already there.
    fn forgejo_user(&self) -> anyhow::Result<()> {
        let output = cmd!(
            self.shell,
            "kubectl -n lab exec deployment/forgejo -- su-exec git forgejo admin user create --admin --username lab --password {PASSWORD} --email lab@lab.localhost --must-change-password=false"
        )
        .quiet()
        .ignore_status()
        .output()?;
        let error = String::from_utf8_lossy(&output.stderr);
        anyhow::ensure!(
            output.status.success() || error.contains("already exists"),
            "could not create the Forgejo user: {error}"
        );
        Ok(())
    }
}

pub fn checks() -> Vec<Check> {
    vec![
        Check {
            name: "forgejo/sign-in",
            known: None,
            run: |lab| {
                lab.forgejo_user()?;
                for via in [Via::H1, Via::H2] {
                    let jar = lab.dir.join("tmp/cookies");
                    ::std::fs::write(&jar, "")?;
                    let jar = jar.display().to_string();
                    let cookies = ["-b", &jar, "-c", &jar];
                    let anonymous = lab.request(via, HOST, "/user/settings", &cookies)?;
                    anyhow::ensure!(
                        anonymous.status == 303,
                        "{via:?}: settings before signing in answered {}",
                        anonymous.status
                    );

                    let form = lab.request(via, HOST, "/user/login", &cookies)?;
                    let page = String::from_utf8_lossy(&form.body);
                    let token = page
                        .split_once("name=\"_csrf\" value=\"")
                        .and_then(|(_, rest)| rest.split_once('"'))
                        .map_or("", |(token, _)| token);
                    let csrf = format!("_csrf={token}");
                    let password = format!("password={PASSWORD}");
                    let origin = "origin: https://git.lab.localhost:18443";
                    let login = lab.request(
                        via,
                        HOST,
                        "/user/login",
                        &[
                            "-b",
                            &jar,
                            "-c",
                            &jar,
                            "-H",
                            origin,
                            "--data-urlencode",
                            &csrf,
                            "--data-urlencode",
                            "user_name=lab",
                            "--data-urlencode",
                            &password,
                        ],
                    )?;
                    anyhow::ensure!(
                        login.status == 303,
                        "{via:?}: signing in answered {}",
                        login.status
                    );
                    let settings = lab.request(via, HOST, "/user/settings", &cookies)?;
                    anyhow::ensure!(
                        settings.status == 200,
                        "{via:?}: settings after signing in answered {}",
                        settings.status
                    );
                }
                Ok(())
            },
        },
        Check {
            name: "forgejo/push-and-clone",
            known: None,
            run: |lab| {
                lab.forgejo_user()?;
                let user = format!("lab:{PASSWORD}");
                lab.request(
                    Via::H1,
                    HOST,
                    "/api/v1/repos/lab/roundtrip",
                    &["-X", "DELETE", "-u", &user],
                )?;
                let created = lab.request(
                    Via::H1,
                    HOST,
                    "/api/v1/user/repos",
                    &[
                        "-u",
                        &user,
                        "-H",
                        "content-type: application/json",
                        "-d",
                        r#"{"name":"roundtrip"}"#,
                    ],
                )?;
                anyhow::ensure!(
                    created.status == 201,
                    "creating the repository answered {}",
                    created.status
                );

                let (source, clone) = (lab.dir.join("tmp/source"), lab.dir.join("tmp/clone"));
                for dir in [&source, &clone] {
                    if dir.exists() {
                        ::std::fs::remove_dir_all(dir)?;
                    }
                }
                ::std::fs::create_dir_all(&source)?;
                // 32 MiB that does not compress away, so the pack is large on the wire.
                let mut state = 0x9e37_79b9_7f4a_7c15_u64;
                let mut data = Vec::with_capacity(32 << 20);
                while data.len() < 32 << 20 {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    data.extend(state.to_le_bytes());
                }
                ::std::fs::write(source.join("large.bin"), data)?;

                let shell = &lab.shell;
                let ca = format!("http.sslCAInfo={}", lab.dir.join("ca.crt").display());
                let resolve = "http.curloptResolve=git.lab.localhost:18443:127.0.0.1";
                let url = format!("https://{user}@{HOST}:18443/lab/roundtrip.git");
                cmd!(shell, "git -C {source} init -q -b main")
                    .quiet()
                    .run()?;
                cmd!(shell, "git -C {source} add large.bin").quiet().run()?;
                cmd!(shell, "git -C {source} -c user.name=lab -c user.email=lab@lab.localhost -c commit.gpgsign=false commit -q -m data").quiet().run()?;
                cmd!(
                    shell,
                    "git -C {source} -c {ca} -c {resolve} push -q {url} main"
                )
                .quiet()
                .run()?;
                cmd!(shell, "git -c {ca} -c {resolve} clone -q {url} {clone}")
                    .quiet()
                    .run()?;
                cmd!(shell, "git -C {clone} fsck --strict").quiet().run()?;
                let pushed = cmd!(shell, "git -C {source} rev-parse HEAD")
                    .quiet()
                    .read()?;
                let cloned = cmd!(shell, "git -C {clone} rev-parse HEAD")
                    .quiet()
                    .read()?;
                anyhow::ensure!(pushed == cloned, "pushed {pushed}, cloned {cloned}");
                Ok(())
            },
        },
    ]
}
