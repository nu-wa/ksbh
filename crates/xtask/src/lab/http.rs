//! Requests to a lab application, through KSBH or around it. curl is the client, so what goes
//! over the wire is what a normal client sends.

use xshell::cmd;

use super::{HTTPS_PORT, Lab};

#[derive(Clone, Copy, Debug)]
pub enum Via {
    /// Straight to the application's NodePort, over plain HTTP.
    Direct(u16),
    /// Through KSBH, TLS and HTTP/1.1.
    H1,
    /// Through KSBH, TLS and HTTP/2.
    H2,
}

pub struct Reply {
    pub status: u16,
    /// Names are lowercase. Trailers, if any, are at the end.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub first_byte_seconds: f64,
}

impl Lab {
    /// `extra` is passed to curl as is: method, headers, body.
    pub(super) fn request(
        &self,
        via: Via,
        host: &str,
        path: &str,
        extra: &[&str],
    ) -> anyhow::Result<Reply> {
        let (scheme, port, version) = match via {
            Via::Direct(port) => ("http", port, "--http1.1"),
            Via::H1 => ("https", HTTPS_PORT, "--http1.1"),
            Via::H2 => ("https", HTTPS_PORT, "--http2"),
        };
        // The URL is the same either way, so the application sees the same Host.
        let url = format!("{scheme}://{host}:{HTTPS_PORT}{path}");
        let connect = format!("{host}:{HTTPS_PORT}:127.0.0.1:{port}");
        let ca = self.dir.join("ca.crt");
        let head = self.dir.join("tmp/headers");
        let body = self.dir.join("tmp/body");
        ::std::fs::write(&body, b"")?;
        let format = "%{http_code} %{time_starttransfer}";
        // curl normalizes `..` in paths without this, and refuses to sign a request with it.
        let as_is = (!extra.contains(&"--aws-sigv4")).then_some("--path-as-is");
        let output = cmd!(
            self.shell,
            "curl -sS --max-time 120 {as_is...} -g {version} --cacert {ca} --connect-to {connect} -D {head} -o {body} -w {format} {extra...} {url}"
        )
        .quiet()
        .ignore_status()
        .output()?;
        anyhow::ensure!(
            output.status.success(),
            "{via:?} {path}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let written = String::from_utf8(output.stdout)?;
        let Some((status, first_byte)) = written.split_once(' ') else {
            anyhow::bail!("unexpected curl output: {written}");
        };
        Ok(Reply {
            status: status.parse()?,
            headers: ::std::fs::read_to_string(&head)?
                .lines()
                .filter_map(|line| line.split_once(':'))
                .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_string()))
                .collect(),
            body: ::std::fs::read(&body)?,
            first_byte_seconds: first_byte.parse()?,
        })
    }
}
