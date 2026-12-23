//! The Docker registry, spoken to the way `docker push` does. Everything is addressed by its
//! sha256, so one changed byte is visible.

use sha2::{Digest, Sha256};

use crate::lab::{Check, http::Via};

const HOST: &str = "registry.lab.localhost";

pub fn checks() -> Vec<Check> {
    vec![Check {
        name: "registry/push-and-pull",
        known: None,
        run: |lab| {
            for via in [Via::H1, Via::H2] {
                let mut blob = format!("{via:?}").into_bytes();
                blob.resize(24 << 20, 7);
                let digest: String = Sha256::digest(&blob)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                let start =
                    lab.request(via, HOST, "/v2/lab/blob/blobs/uploads/", &["-X", "POST"])?;
                let location = start
                    .headers
                    .iter()
                    .find(|(name, _)| name == "location")
                    .map_or("", |(_, value)| value);
                anyhow::ensure!(
                    start.status == 202,
                    "{via:?}: starting the upload answered {}",
                    start.status
                );
                let origin = format!("https://{HOST}:18443");
                let Some(path) = location.strip_prefix(&origin) else {
                    anyhow::bail!(
                        "{via:?}: the registry built its upload URL as {location}, not under {origin}"
                    );
                };

                let file = lab.dir.join("tmp/blob");
                ::std::fs::write(&file, &blob)?;
                let data = format!("@{}", file.display());
                let patched = lab.request(
                    via,
                    HOST,
                    path,
                    &[
                        "-X",
                        "PATCH",
                        "-H",
                        "content-type: application/octet-stream",
                        "-H",
                        "expect:",
                        "--data-binary",
                        &data,
                    ],
                )?;
                anyhow::ensure!(
                    patched.status == 202,
                    "{via:?}: PATCH answered {}",
                    patched.status
                );
                let location = patched
                    .headers
                    .iter()
                    .find(|(name, _)| name == "location")
                    .map_or("", |(_, value)| value);
                let Some(path) = location.strip_prefix(&origin) else {
                    anyhow::bail!("{via:?}: after PATCH the upload URL was {location}");
                };
                let finish = format!("{path}&digest=sha256:{digest}");
                let done = lab.request(via, HOST, &finish, &["-X", "PUT"])?;
                anyhow::ensure!(
                    done.status == 201,
                    "{via:?}: finishing the upload answered {}",
                    done.status
                );

                let pulled = lab.request(
                    via,
                    HOST,
                    &format!("/v2/lab/blob/blobs/sha256:{digest}"),
                    &[],
                )?;
                anyhow::ensure!(
                    pulled.status == 200 && pulled.body == blob,
                    "{via:?}: pull answered {} with {} bytes of {}",
                    pulled.status,
                    pulled.body.len(),
                    blob.len()
                );
            }
            Ok(())
        },
    }]
}
