use ::std::{path::Path, process::Command};

use anyhow::bail;

use super::process::HTTP;

const IMAGE: &str = "nginx:1.31.11-alpine";

/// An nginx container proxying to the upstream. The container is removed when this value is
/// dropped.
pub struct Nginx {
    name: String,
}

impl Drop for Nginx {
    fn drop(&mut self) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "best-effort cleanup in Drop"
        )]
        let _ = Command::new("docker")
            .args(["rm", "-f", &self.name])
            .output();
    }
}

/// Starts nginx on the host network, listening on `http_port` and proxying to `upstream_port`
/// with keep-alive. The config is written to `dir`.
pub async fn start(dir: &Path, upstream_port: u16, cpus: Option<&str>) -> anyhow::Result<Nginx> {
    let http_port = HTTP;
    let conf = format!(
        "worker_processes auto;\n\
         events {{ worker_connections 4096; }}\n\
         http {{\n\
           access_log off;\n\
           upstream backend {{ server 127.0.0.1:{upstream_port}; keepalive 256; }}\n\
           server {{\n\
             listen {http_port};\n\
             location / {{\n\
               proxy_pass http://backend;\n\
               proxy_http_version 1.1;\n\
               proxy_set_header Connection \"\";\n\
             }}\n\
           }}\n\
         }}\n"
    );
    let conf_path = dir.join("nginx.conf");
    ::std::fs::write(&conf_path, conf)?;

    let name = format!("ksbh-bench-nginx-{http_port}");
    let mount = format!("{}:/etc/nginx/nginx.conf:ro", conf_path.display());
    let cpuset = format!("--cpuset-cpus={}", cpus.unwrap_or(""));
    let output = Command::new("docker")
        .args([
            "run",
            &cpuset,
            "-d",
            "--rm",
            "--network",
            "host",
            "--name",
            &name,
            "-v",
            &mount,
            IMAGE,
        ])
        .output()?;
    if !output.status.success() {
        bail!(
            "docker run {IMAGE} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let nginx = Nginx { name };
    tokio::time::sleep(::std::time::Duration::from_secs(2)).await;
    Ok(nginx)
}
