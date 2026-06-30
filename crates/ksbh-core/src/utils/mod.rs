use notify::Watcher;

/// Get an environment variable
///
/// Either from a file (if it ends with `_FILE`), or directly from the environment.
pub fn get_env(key: &str) -> Result<String, Box<dyn ::std::error::Error + 'static>> {
    let env_value = ::std::env::var(key)?;

    if env_value.is_empty() {
        return Err(format!("{key} is empty!").into());
    }

    if key.ends_with("_FILE") {
        return Ok(::std::fs::read_to_string(env_value)?);
    }

    Ok(env_value)
}

// TODO: cleanup or delete this atrocity.
pub fn get_env_prefer_file(key: &str) -> Result<String, Box<dyn ::std::error::Error + 'static>> {
    let key_file = format!(
        "{}{}",
        key,
        match key.ends_with("_FILE") {
            true => "",
            false => "_FILE",
        }
    );

    match get_env(&key_file) {
        Err(_) => get_env(key),
        Ok(v) => Ok(v),
    }
}

pub fn remove_whitespace(s: &mut String) {
    s.retain(|c| !c.is_whitespace());
}

pub fn create_required_directories(configuration: &crate::Config) -> Result<(), ::std::io::Error> {
    ::std::fs::create_dir_all(&configuration.config_paths.config)?;
    ::std::fs::create_dir_all(&configuration.config_paths.modules)?;

    Ok(())
}

pub async fn watch_directory_files_async<S, FnEntry, FnNotify, FutEntry, FutNotify>(
    path: S,
    entry_fn: FnEntry,
    notify_fn: FnNotify,
    mut shutdown_watch: Option<pingora_core::server::ShutdownWatch>,
) -> Result<(), notify::Error>
where
    FnEntry: Fn(walkdir::DirEntry) -> FutEntry + 'static,
    FnNotify: Fn(notify::Event) -> FutNotify + 'static,
    S: AsRef<::std::path::Path>,
    FutEntry: ::std::future::Future<Output = ()> + Send + 'static,
    FutNotify: ::std::future::Future<Output = ()> + Send + 'static,
{
    for entry in walkdir::WalkDir::new(path.as_ref())
        .into_iter()
        .filter_map(|entry| entry.ok())
    {
        entry_fn(entry).await;
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel(2500);

    let mut watcher = notify::RecommendedWatcher::new(
        move |result: std::result::Result<notify::Event, notify::Error>| {
            if tx.is_closed() {
                return;
            }
            if let Err(e) = tx.blocking_send(result) {
                tracing::debug!("Failed to send event: {}", e);
            }
        },
        notify::Config::default(),
    )?;

    watcher.watch(path.as_ref(), notify::RecursiveMode::Recursive)?;

    loop {
        tokio::select! {
            Some(notify_event) = rx.recv() => {
                match notify_event {
                    Ok(event) => {
                        notify_fn(event).await;
                    }
                    Err(e) => {
                        tracing::error!("Watch error: {e}");
                    }
                }
            }
            _ = async {
                if let Some(shutdown) = &mut shutdown_watch {
                    shutdown.changed().await
                } else {
                    std::future::pending().await
                }
            } => {
                drop(watcher);
                break;
            }

        }
    }

    Ok(())
}

pub fn resolve_client_ip(
    remote_addr: Option<::std::net::IpAddr>,
    headers: &http::HeaderMap,
    trust_forwarded_headers: bool,
) -> Option<::std::net::IpAddr> {
    use ::std::str::FromStr;

    fn parse_forwarded_ip(
        value: &http::header::HeaderValue,
        allow_chain: bool,
    ) -> Option<::std::net::IpAddr> {
        let value = value.to_str().ok()?;
        let candidate = if allow_chain {
            value.split(',').next()?.trim()
        } else {
            value.trim()
        };
        ::std::net::IpAddr::from_str(candidate).ok()
    }

    let mut client_addr = remote_addr;

    let forwarded_for_header = headers.get("x-forwarded-for");
    let real_ip = headers.get("x-real-ip");

    if trust_forwarded_headers && (forwarded_for_header.is_some() || real_ip.is_some()) {
        client_addr = real_ip.and_then(|real_ip| parse_forwarded_ip(real_ip, false));
        if client_addr.is_none() && forwarded_for_header.is_some() {
            client_addr = forwarded_for_header
                .and_then(|forwarded_for| parse_forwarded_ip(forwarded_for, true));
        }
    }

    client_addr
}

pub fn get_client_ip_from_session(
    session: &pingora_proxy::Session,
    trust_forwarded_headers: bool,
) -> Option<::std::net::IpAddr> {
    let remote_addr = session
        .client_addr()
        .and_then(|a| a.as_inet().map(|i| i.ip()));
    resolve_client_ip(
        remote_addr,
        &session.req_header().headers,
        trust_forwarded_headers,
    )
}

#[cfg(test)]
mod tests {
    struct TestSession {
        parts: http::request::Parts,
        client_addr: Option<::std::net::IpAddr>,
    }

    fn build_session(client_addr: &str, headers: &[(&str, &str)]) -> TestSession {
        let mut builder = http::Request::builder()
            .method(http::Method::GET)
            .uri("http://example.test/");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let (parts, _) = builder.body(()).expect("build test request").into_parts();

        TestSession {
            parts,
            client_addr: Some(client_addr.parse().expect("parse client ip")),
        }
    }

    #[test]
    fn forwarded_headers_are_ignored_for_untrusted_proxy() {
        let session = build_session(
            "10.0.0.10",
            &[
                ("X-Real-IP", "203.0.113.8"),
                ("X-Forwarded-For", "198.51.100.5"),
            ],
        );

        assert_eq!(
            super::resolve_client_ip(session.client_addr, &session.parts.headers, false),
            Some("10.0.0.10".parse().expect("parse direct client ip"))
        );
    }

    #[test]
    fn real_ip_takes_precedence_for_trusted_proxy() {
        let session = build_session(
            "10.0.0.10",
            &[
                ("X-Real-IP", "203.0.113.8"),
                ("X-Forwarded-For", "198.51.100.5"),
            ],
        );

        assert_eq!(
            super::resolve_client_ip(session.client_addr, &session.parts.headers, true),
            Some("203.0.113.8".parse().expect("parse x-real-ip"))
        );
    }

    #[test]
    fn forwarded_for_uses_first_hop_for_trusted_proxy() {
        let session = build_session(
            "10.0.0.10",
            &[("X-Forwarded-For", "198.51.100.5, 10.0.0.10")],
        );

        assert_eq!(
            super::resolve_client_ip(session.client_addr, &session.parts.headers, true),
            Some(
                "198.51.100.5"
                    .parse()
                    .expect("parse first x-forwarded-for hop")
            )
        );
    }
}
