use ::std::{
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    process::Command,
};

use xshell::{Shell, cmd};

use crate::{REPO_ROOT, bench::guests};

const PORT: u16 = 18080;

/// Runs ksbh with the proof-of-work module in front of a one-page site, until Ctrl-C.
pub fn run() -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    cmd!(shell, "cargo build --release -p ksbh").run()?;

    let dir = Path::new(REPO_ROOT).join("target/demo");
    let modules_dir = dir.join("modules");
    guests::prepare(&modules_dir)?;

    let upstream = TcpListener::bind(("127.0.0.1", 0))?;
    let provider = serde_json::json!({
        "certificates": [],
        "modules": [{
            "name": "pow", "type": "proof-of-work", "weight": 0,
            "capabilities": ["storage", "client", "clock", "logging"],
            "config": {
                "secret": { "literal": "0123456789abcdef0123456789abcdef" },
                "difficulty": { "literal": "5" },
            },
        }],
        "ingresses": [{ "name": "demo", "host": "localhost", "modules": ["pow"], "paths": [{
            "path": "/", "type": "prefix",
            "target": { "service": { "host": "127.0.0.1", "port": upstream.local_addr()?.port() } },
        }]}],
    });
    let config = serde_json::json!({
        "listeners": {
            "http": format!("127.0.0.1:{PORT}"),
            "https": format!("127.0.0.1:{}", PORT + 1),
            "metrics": format!("127.0.0.1:{}", PORT + 2),
        },
        "provider": { "type": "file", "path": dir.join("provider.yaml") },
        "static_files": { "path": dir },
        "modules": { "modules_directory": modules_dir, "callback_path": "/_ksbh/modules/" },
        "server": { "grace_period_seconds": 0 },
        "sessions": { "cookie": { "secure": false } },
        "proxy": { "https_redirect": "off" },
        "wasm": { "allowed_capabilities": ["logging", "client", "storage", "clock"] },
    });
    ::std::fs::write(dir.join("provider.yaml"), provider.to_string())?;
    ::std::fs::write(dir.join("ksbh.yaml"), config.to_string())?;

    let mut ksbh = Command::new(Path::new(REPO_ROOT).join("target/release/ksbh"))
        .current_dir(&dir)
        .env("KSBH_CONFIG_FILE", dir.join("ksbh.yaml"))
        .spawn()?;
    println!("\nopen http://localhost:{PORT} (Ctrl-C to stop)\n");

    // Ctrl-C reaches ksbh too, as it is in the same process group.
    ::std::thread::spawn(move || {
        let body = "<!doctype html><h1>You solved it. This is the site behind ksbh.</h1>";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        for stream in upstream.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = [0u8; 4096];
            if stream.read(&mut request).is_ok()
                && let Err(error) = stream.write_all(response.as_bytes())
            {
                eprintln!("demo backend: {error}");
            }
        }
    });

    let status = ksbh.wait()?;
    anyhow::ensure!(status.success(), "ksbh exited with {status}");
    Ok(())
}
