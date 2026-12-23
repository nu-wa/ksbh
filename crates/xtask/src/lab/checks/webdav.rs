//! A WebDAV server, for the methods and headers that ordinary web traffic never uses.

use crate::lab::{Check, http::Via};

const HOST: &str = "dav.lab.localhost";

pub fn checks() -> Vec<Check> {
    vec![
        Check {
            name: "webdav/files",
            known: None,
            run: |lab| {
                for (via, dir) in [
                    (Via::Direct(31005), "/direct"),
                    (Via::H1, "/h1"),
                    (Via::H2, "/h2"),
                ] {
                    lab.request(via, HOST, dir, &["-X", "DELETE"])?;
                    let copy = format!("destination: https://{HOST}:18443{dir}/copy.txt");
                    let moved = format!("destination: https://{HOST}:18443{dir}/moved.txt");
                    let (file, copied, renamed) = (
                        format!("{dir}/a.txt"),
                        format!("{dir}/copy.txt"),
                        format!("{dir}/moved.txt"),
                    );
                    let steps: [(&str, &[&str], u16, &str); 8] = [
                        (dir, &["-X", "MKCOL"], 201, ""),
                        (&file, &["-X", "PUT", "--data-binary", "lab file"], 201, ""),
                        (dir, &["-X", "PROPFIND", "-H", "depth: 1"], 207, "a.txt"),
                        (&file, &["-X", "COPY", "-H", &copy], 201, ""),
                        (&copied, &[], 200, "lab file"),
                        (&copied, &["-X", "MOVE", "-H", &moved], 201, ""),
                        (&renamed, &[], 200, "lab file"),
                        (&copied, &[], 404, ""),
                    ];
                    for (path, extra, status, contains) in steps {
                        let got = lab.request(via, HOST, path, extra)?;
                        let body = String::from_utf8_lossy(&got.body);
                        anyhow::ensure!(
                            got.status == status && body.contains(contains),
                            "{via:?} {extra:?} {path}: wanted {status} {contains:?}, got {} {body}",
                            got.status
                        );
                    }
                }
                Ok(())
            },
        },
        Check {
            name: "webdav/locks",
            known: None,
            run: |lab| {
                let body = r#"<?xml version="1.0"?><D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>"#;
                for (via, path) in [
                    (Via::Direct(31005), "/lock-direct"),
                    (Via::H1, "/lock-h1"),
                    (Via::H2, "/lock-h2"),
                ] {
                    let created =
                        lab.request(via, HOST, path, &["-X", "PUT", "--data-binary", "first"])?;
                    anyhow::ensure!(
                        created.status == 201,
                        "{via:?}: PUT answered {}",
                        created.status
                    );
                    let locked = lab.request(
                        via,
                        HOST,
                        path,
                        &[
                            "-X",
                            "LOCK",
                            "-H",
                            "timeout: Second-60",
                            "--data-binary",
                            body,
                        ],
                    )?;
                    let Some((_, token)) =
                        locked.headers.iter().find(|(name, _)| name == "lock-token")
                    else {
                        anyhow::bail!(
                            "{via:?}: LOCK answered {} without a Lock-Token",
                            locked.status
                        );
                    };
                    let refused =
                        lab.request(via, HOST, path, &["-X", "PUT", "--data-binary", "intruder"])?;
                    anyhow::ensure!(
                        refused.status == 423,
                        "{via:?}: PUT on a locked file answered {}",
                        refused.status
                    );
                    let condition = format!("if: ({token})");
                    let allowed = lab.request(
                        via,
                        HOST,
                        path,
                        &["-X", "PUT", "-H", &condition, "--data-binary", "second"],
                    )?;
                    anyhow::ensure!(
                        allowed.status == 201,
                        "{via:?}: PUT with the lock token answered {}",
                        allowed.status
                    );
                    let header = format!("lock-token: {token}");
                    let unlocked =
                        lab.request(via, HOST, path, &["-X", "UNLOCK", "-H", &header])?;
                    anyhow::ensure!(
                        unlocked.status == 204,
                        "{via:?}: UNLOCK answered {}",
                        unlocked.status
                    );
                    lab.request(via, HOST, path, &["-X", "DELETE"])?;
                }
                Ok(())
            },
        },
    ]
}
