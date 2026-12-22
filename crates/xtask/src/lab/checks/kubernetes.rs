//! How KSBH behaves as an ingress controller, independent of the application behind it.

use xshell::cmd;

use crate::lab::{Check, http::Via};

pub fn checks() -> Vec<Check> {
    vec![
        Check {
            name: "kubernetes/nodeport-service-backend",
            known: None,
            run: |lab| {
                let got = lab.request(Via::H1, "nodeport.lab.localhost", "/status/200", &[])?;
                anyhow::ensure!(got.status == 200, "status {}", got.status);
                Ok(())
            },
        },
        Check {
            name: "kubernetes/module-cache-works-in-the-image",
            known: None,
            run: |lab| {
                let logs = cmd!(lab.shell, "kubectl -n ksbh-lab logs deployment/ksbh")
                    .quiet()
                    .ignore_stderr()
                    .read()?;
                anyhow::ensure!(
                    !logs.contains("compiled modules will not be cached"),
                    "KSBH logged: compiled modules will not be cached"
                );
                let cached = cmd!(
                    lab.shell,
                    "kubectl -n ksbh-lab exec deployment/ksbh -- ls /home/ksbh/.cache/ksbh/modules"
                )
                .quiet()
                .read()?;
                anyhow::ensure!(!cached.trim().is_empty(), "the cache directory is empty");
                Ok(())
            },
        },
    ]
}
