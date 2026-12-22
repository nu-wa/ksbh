//! Garage, an S3 server. S3 clients sign the method, path, query and Host, so anything KSBH
//! changes on the way makes the signature invalid.

use ::std::time::Duration;

use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use xshell::cmd;

use crate::lab::{Check, Lab, http::Via};

const HOST: &str = "s3.lab.localhost";
const DIRECT: Via = Via::Direct(31004);
const KEY: &str = "GK0123456789abcdef01234567";
const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

impl Lab {
    /// Gives Garage a layout, a key and a bucket. Each step does nothing if it was done before.
    fn garage_bucket(&self) -> anyhow::Result<()> {
        let shell = &self.shell;
        let node = cmd!(
            shell,
            "kubectl -n lab exec deployment/garage -- /garage node id -q"
        )
        .quiet()
        .ignore_stderr()
        .read()?;
        let node = node.split('@').next().unwrap_or_default();
        for args in [
            vec!["layout", "assign", "-z", "lab", "-c", "1G", node],
            vec!["layout", "apply", "--version", "1"],
            vec!["key", "import", "--yes", "-n", "lab", KEY, SECRET],
            vec!["bucket", "create", "lab"],
            vec![
                "bucket", "allow", "--read", "--write", "lab", "--key", "lab",
            ],
        ] {
            cmd!(
                shell,
                "kubectl -n lab exec deployment/garage -- /garage {args...}"
            )
            .quiet()
            .ignore_status()
            .output()?;
        }
        Ok(())
    }
}

pub fn checks() -> Vec<Check> {
    vec![
        Check {
            name: "s3/signed-requests",
            known: None,
            run: |lab| {
                lab.garage_bucket()?;
                let file = lab.dir.join("tmp/object");
                let object: Vec<u8> = (0..12_u32 << 20).map(|n| n.to_le_bytes()[1]).collect();
                ::std::fs::write(&file, &object)?;
                let path = file.display().to_string();
                let user = format!("{KEY}:{SECRET}");
                let sign = [
                    "--aws-sigv4",
                    "aws:amz:garage:s3",
                    "-u",
                    &user,
                    "-H",
                    "x-amz-content-sha256: UNSIGNED-PAYLOAD",
                ];
                for via in [DIRECT, Via::H1, Via::H2] {
                    for key in [
                        "/lab/plain",
                        "/lab/folder/with%20space",
                        "/lab/plus%2Bsign",
                        "/lab/caf%C3%A9",
                    ] {
                        let put = [&sign[..], &["-H", "expect:", "-T", &path]].concat();
                        let stored = lab.request(via, HOST, key, &put)?;
                        anyhow::ensure!(
                            stored.status == 200,
                            "{via:?} PUT {key}: {} {}",
                            stored.status,
                            String::from_utf8_lossy(&stored.body)
                        );
                        let got = lab.request(via, HOST, key, &sign)?;
                        anyhow::ensure!(
                            got.status == 200 && got.body == object,
                            "{via:?} GET {key}: {} with {} bytes",
                            got.status,
                            got.body.len()
                        );
                    }
                    let ranged = [&sign[..], &["-H", "range: bytes=5000000-5000999"]].concat();
                    let part = lab.request(via, HOST, "/lab/plain", &ranged)?;
                    anyhow::ensure!(
                        part.status == 206
                            && Some(part.body.as_slice()) == object.get(5_000_000..5_001_000),
                        "{via:?} range: {} with {} bytes",
                        part.status,
                        part.body.len()
                    );
                }
                Ok(())
            },
        },
        Check {
            name: "s3/multipart-upload",
            known: None,
            run: |lab| {
                lab.garage_bucket()?;
                let user = format!("{KEY}:{SECRET}");
                let sign = [
                    "--aws-sigv4",
                    "aws:amz:garage:s3",
                    "-u",
                    &user,
                    "-H",
                    "x-amz-content-sha256: UNSIGNED-PAYLOAD",
                ];
                let start = lab.request(
                    Via::H2,
                    HOST,
                    "/lab/multi?uploads=",
                    &[&sign[..], &["-X", "POST"]].concat(),
                )?;
                let xml = String::from_utf8_lossy(&start.body);
                let Some((id, _)) = xml
                    .split_once("<UploadId>")
                    .and_then(|(_, rest)| rest.split_once("</UploadId>"))
                else {
                    anyhow::bail!("starting the upload answered {}: {xml}", start.status);
                };
                let file = lab.dir.join("tmp/part");
                let path = file.display().to_string();
                let mut whole: Vec<u8> = Vec::new();
                let mut parts = String::new();
                for number in 1..=3_u8 {
                    let part = vec![number; 6 << 20];
                    ::std::fs::write(&file, &part)?;
                    whole.extend(&part);
                    let target = format!("/lab/multi?partNumber={number}&uploadId={id}");
                    let sent = lab.request(
                        Via::H2,
                        HOST,
                        &target,
                        &[&sign[..], &["-T", &path]].concat(),
                    )?;
                    let etag = sent
                        .headers
                        .iter()
                        .find(|(name, _)| name == "etag")
                        .map_or("", |(_, value)| value);
                    anyhow::ensure!(
                        sent.status == 200 && !etag.is_empty(),
                        "part {number} answered {}",
                        sent.status
                    );
                    parts.push_str(&format!(
                        "<Part><PartNumber>{number}</PartNumber><ETag>{etag}</ETag></Part>"
                    ));
                }
                let body = format!("<CompleteMultipartUpload>{parts}</CompleteMultipartUpload>");
                let target = format!("/lab/multi?uploadId={id}");
                let done = lab.request(
                    Via::H2,
                    HOST,
                    &target,
                    &[
                        &sign[..],
                        &[
                            "-X",
                            "POST",
                            "-H",
                            "content-type: application/xml",
                            "--data-binary",
                            &body,
                        ],
                    ]
                    .concat(),
                )?;
                anyhow::ensure!(
                    done.status == 200,
                    "completing answered {}: {}",
                    done.status,
                    String::from_utf8_lossy(&done.body)
                );
                let got = lab.request(Via::H1, HOST, "/lab/multi", &sign)?;
                anyhow::ensure!(
                    got.status == 200 && got.body == whole,
                    "read back {} with {} bytes of {}",
                    got.status,
                    got.body.len(),
                    whole.len()
                );
                Ok(())
            },
        },
        Check {
            name: "s3/presigned-urls",
            known: None,
            run: |lab| {
                lab.garage_bucket()?;
                let endpoint = format!("https://{HOST}:18443").parse()?;
                let bucket = Bucket::new(endpoint, UrlStyle::Path, "lab", "garage")?;
                let credentials = Credentials::new(KEY, SECRET);
                let valid = Duration::from_secs(60);
                let put = bucket
                    .put_object(Some(&credentials), "presigned")
                    .sign(valid);
                let get = bucket
                    .get_object(Some(&credentials), "presigned")
                    .sign(valid);
                let target = |url: &str| {
                    url.split_once(":18443")
                        .map_or(String::new(), |(_, path)| path.to_string())
                };
                for via in [Via::H1, Via::H2] {
                    let stored = lab.request(
                        via,
                        HOST,
                        &target(put.as_str()),
                        &[
                            "-X",
                            "PUT",
                            "-H",
                            "content-type:",
                            "--data-binary",
                            "signed by url",
                        ],
                    )?;
                    anyhow::ensure!(
                        stored.status == 200,
                        "{via:?} PUT: {} {}",
                        stored.status,
                        String::from_utf8_lossy(&stored.body)
                    );
                    let got = lab.request(via, HOST, &target(get.as_str()), &[])?;
                    anyhow::ensure!(
                        got.status == 200 && got.body == b"signed by url",
                        "{via:?} GET: {} {}",
                        got.status,
                        String::from_utf8_lossy(&got.body)
                    );
                }
                Ok(())
            },
        },
    ]
}
