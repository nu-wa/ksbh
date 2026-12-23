//! Failure drills: things an operator or a hostile client does to a running KSBH.
//!
//! Every drill starts its own KSBH and states what should happen. A failing drill does not stop
//! the run, so one run lists everything that is wrong.

mod acme;
mod bypass;
mod certs;
mod compression;
mod config;
mod env;
mod everyday;
mod files;
mod grpc;
mod h2;
mod hostile;
mod modules;
mod outage;
mod services;
mod sessions;
mod stalls;
mod static_files;
mod streams;
mod traffic;

use ::std::{collections::VecDeque, future::Future, pin::Pin, sync::Mutex};

use xshell::{Shell, cmd};

use crate::{REPO_ROOT, bench::guests};

type Drill = fn() -> Pin<Box<dyn Future<Output = anyhow::Result<()>>>>;

pub fn run(filter: Option<&str>, group: Option<&str>) -> anyhow::Result<()> {
    let drills: &[(&str, Drill)] = &[
        (
            "cert-renewed-on-disk",
            || Box::pin(certs::renewed_on_disk()),
        ),
        ("cert-with-wrong-key", || Box::pin(certs::wrong_key())),
        ("cert-half-written", || Box::pin(certs::half_written())),
        ("cert-acme-issue-and-renew", || {
            Box::pin(acme::issue_and_renew())
        }),
        ("config-broken-yaml", || Box::pin(config::broken_yaml())),
        ("config-module-typo", || Box::pin(config::module_typo())),
        ("config-bad-module-and-new-site", || {
            Box::pin(config::bad_module_and_new_site())
        }),
        ("config-replaced-atomically", || {
            Box::pin(config::replaced_atomically())
        }),
        ("config-kubernetes-configmap", || {
            Box::pin(config::configmap_update())
        }),
        ("secret-file-rotated", || {
            Box::pin(config::secret_file_rotated())
        }),
        ("cookie-key-changed", || {
            Box::pin(config::cookie_key_changed())
        }),
        ("request-smuggling", || Box::pin(hostile::smuggling())),
        ("spoofed-headers", || Box::pin(hostile::spoofed_headers())),
        ("host-spellings", || Box::pin(hostile::host_spellings())),
        ("huge-headers", || Box::pin(hostile::huge_headers())),
        ("request-head-limit", || Box::pin(h2::head_limit())),
        ("slowloris", || Box::pin(hostile::slowloris())),
        ("backend-down", || Box::pin(outage::backend_down())),
        ("slow-backend", || Box::pin(outage::slow_backend())),
        ("backend-drops-packets", || {
            Box::pin(outage::backend_drops_packets())
        }),
        ("restart-during-requests", || {
            Box::pin(outage::restart_during_requests())
        }),
        ("module-loop", || Box::pin(modules::infinite_loop())),
        ("module-hog", || Box::pin(modules::memory_hog())),
        ("module-panic", || Box::pin(modules::panics())),
        ("module-clock", || {
            Box::pin(modules::clock_without_permission())
        }),
        ("module-chain", || Box::pin(modules::chain())),
        ("response-modules", || Box::pin(modules::response_modules())),
        ("compression", || Box::pin(compression::compression())),
        (
            "environment-lists",
            || Box::pin(config::environment_lists()),
        ),
        ("duplicate-module-file", || {
            Box::pin(config::duplicate_module_file())
        }),
        ("static-files", || Box::pin(static_files::static_files())),
        ("ip-filter", || Box::pin(files::ip_filter())),
        ("module-files", || Box::pin(files::hostile_names())),
        ("module-file-writes", || Box::pin(files::hostile_writes())),
        ("module-sql", || Box::pin(files::hostile_sql())),
        ("ban-list", || Box::pin(files::ban_list())),
        ("websocket-across-reload", || {
            Box::pin(streams::websocket_across_reload())
        }),
        ("streaming-across-reload", || {
            Box::pin(streams::streaming_across_reload())
        }),
        ("stalled-uploads", || Box::pin(streams::stalled_uploads())),
        ("http2-backend", || Box::pin(grpc::http2_backend())),
        ("grpc-status-is-recorded", || {
            Box::pin(grpc::status_is_recorded())
        }),
        ("h2-without-tls", || Box::pin(grpc::h2_without_tls())),
        ("h2-rapid-reset", || Box::pin(h2::rapid_reset())),
        ("h2-stalled-body", || Box::pin(stalls::h2_body())),
        ("open-bodies-per-client", || Box::pin(stalls::per_client())),
        ("client-stops-reading", || Box::pin(stalls::stops_reading())),
        (
            "upgrade-smuggling",
            || Box::pin(bypass::upgrade_smuggling()),
        ),
        (
            "connection-header",
            || Box::pin(bypass::connection_header()),
        ),
        ("query-decoding", || Box::pin(bypass::query_decoding())),
        ("path-parameters", || Box::pin(bypass::path_parameters())),
        ("enforced-module", || Box::pin(bypass::enforced_module())),
        ("https-redirect", || Box::pin(bypass::https_redirect())),
        ("body-module-on-ingress", || {
            Box::pin(bypass::body_module_on_ingress())
        }),
        ("h2-idle-connection", || Box::pin(h2::idle_connection())),
        ("postgres-loss", || Box::pin(services::postgres_loss())),
        ("logout-while-postgres-is-down", || {
            Box::pin(services::logout_while_postgres_is_down())
        }),
        ("cookieless-requests-skip-postgres", || {
            Box::pin(sessions::cookieless_requests())
        }),
        ("oidc-provider-down", || {
            Box::pin(services::oidc_provider_down())
        }),
        ("oidc-session-survives-a-crash", || {
            Box::pin(services::oidc_session_survives_a_crash())
        }),
        ("oidc-wrong-secret", || {
            Box::pin(services::oidc_wrong_secret())
        }),
        (
            "non-ascii-cookie",
            || Box::pin(everyday::non_ascii_cookie()),
        ),
        ("connect-retry", || Box::pin(everyday::connect_retry())),
        ("download-at-shutdown", || {
            Box::pin(everyday::download_at_shutdown())
        }),
        ("compression-left-alone", || {
            Box::pin(everyday::compression_left_alone())
        }),
        ("callback-redirect-opt-out", || {
            Box::pin(everyday::callback_redirect_opt_out())
        }),
        ("gone-before-the-answer", || {
            Box::pin(everyday::gone_before_the_answer())
        }),
        ("silent-backend", || Box::pin(everyday::silent_backend())),
        ("wrong-user", || Box::pin(traffic::wrong_user())),
        ("module-memory", || Box::pin(traffic::module_memory())),
        ("soak", || Box::pin(traffic::soak())),
    ];

    // A child process of the run below: everything is built, run the one drill.
    if ::std::env::var_os("KSBH_DRILL_SLOT").is_some() {
        let Some((_, drill)) = drills.iter().find(|(name, _)| Some(*name) == filter) else {
            anyhow::bail!("no drill matches");
        };
        return tokio::runtime::Runtime::new()?.block_on(drill());
    }

    anyhow::ensure!(
        matches!(group, None | Some("together" | "alone")),
        "the drill group is `together` or `alone`"
    );
    let binary = crate::build::test_binary()?;
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    let modules = ::std::path::Path::new(REPO_ROOT).join("target/drill/modules");
    guests::prepare(&modules)?;
    cmd!(shell, "cargo build --target wasm32-wasip2 --release --manifest-path crates/xtask/drill-module/Cargo.toml --target-dir target/drill/guest").run()?;
    shell.copy_file(
        "target/drill/guest/wasm32-wasip2/release/misbehave.wasm",
        modules.join("misbehave.wasm"),
    )?;
    cmd!(shell, "cargo build --target wasm32-wasip2 --release --features body --manifest-path crates/xtask/drill-module/Cargo.toml --target-dir target/drill/guest-body").run()?;
    shell.copy_file(
        "target/drill/guest-body/wasm32-wasip2/release/misbehave.wasm",
        modules.join("misbehave-body.wasm"),
    )?;

    cmd!(shell, "cargo build --target wasm32-wasip2 --release --features response --manifest-path crates/xtask/drill-module/Cargo.toml --target-dir target/drill/guest-response").run()?;
    shell.copy_file(
        "target/drill/guest-response/wasm32-wasip2/release/misbehave.wasm",
        modules.join("misbehave-response.wasm"),
    )?;

    cmd!(shell, "cargo build --target wasm32-wasip2 --release --features files --manifest-path crates/xtask/drill-module/Cargo.toml --target-dir target/drill/guest-files").run()?;
    shell.copy_file(
        "target/drill/guest-files/wasm32-wasip2/release/misbehave.wasm",
        modules.join("misbehave-files.wasm"),
    )?;

    cmd!(shell, "cargo build --target wasm32-wasip2 --release --features database --manifest-path crates/xtask/drill-module/Cargo.toml --target-dir target/drill/guest-database").run()?;
    shell.copy_file(
        "target/drill/guest-database/wasm32-wasip2/release/misbehave.wasm",
        modules.join("misbehave-database.wasm"),
    )?;

    // Drills with containers share fixed ports, so they run one after another. Drills that
    // measure time, memory or load run alone, after everything else.
    let containers = [
        "cert-acme-issue-and-renew",
        "module-sql",
        "ban-list",
        "postgres-loss",
        "logout-while-postgres-is-down",
        "cookieless-requests-skip-postgres",
        "oidc-provider-down",
        "oidc-session-survives-a-crash",
        "oidc-wrong-secret",
    ];
    let alone = [
        "module-loop",
        "module-hog",
        "module-panic",
        "module-clock",
        "module-memory",
        "slow-backend",
        "wrong-user",
        "h2-rapid-reset",
        "soak",
    ];
    let selected = drills
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| match filter {
            Some(filter) => name.contains(filter),
            // The soak takes half an hour, so it only runs when it is asked for.
            None => *name != "soak",
        });
    let mut queues = [VecDeque::new(), VecDeque::new(), VecDeque::new()];
    for name in selected {
        let runs_alone = alone.contains(&name);
        if group.is_some_and(|group| (group == "alone") != runs_alone) {
            continue;
        }
        let queue = if containers.contains(&name) {
            0
        } else if runs_alone {
            2
        } else {
            1
        };
        if let Some(queue) = queues.get_mut(queue) {
            queue.push_back(name);
        }
    }
    let [containers, shared, alone] = queues.map(Mutex::new);

    let executable = ::std::env::current_exe()?;
    let results = Mutex::new(Vec::new());
    let work = |slot: u16, queue: &Mutex<VecDeque<&str>>| {
        loop {
            let Some(name) = queue.lock().ok().and_then(|mut queue| queue.pop_front()) else {
                return;
            };
            let started = ::std::time::Instant::now();
            let output = ::std::process::Command::new(&executable)
                .args(["drill", name])
                .env("KSBH_DRILL_SLOT", slot.to_string())
                .env("KSBH_DRILL_BINARY", &binary)
                .output();
            let error = match output {
                Ok(output) if output.status.success() => {
                    // What a drill measured, so that a silent drop to nothing shows.
                    eprint!("{}", String::from_utf8_lossy(&output.stderr));
                    None
                }
                Ok(output) => Some(String::from_utf8_lossy(&output.stderr).trim().to_string()),
                Err(error) => Some(error.to_string()),
            };
            let seconds = started.elapsed().as_secs();
            match &error {
                None => println!("  pass  {name} ({seconds}s)"),
                Some(error) => println!("  FAIL  {name} ({seconds}s)\n          {error}"),
            }
            if let Ok(mut results) = results.lock() {
                results.push(error.is_none());
            }
        }
    };
    ::std::thread::scope(|scope| {
        scope.spawn(|| work(0, &containers));
        let workers = ::std::thread::available_parallelism().map_or(2, |cpus| cpus.get() / 2);
        for slot in (1..).take(workers.max(2)) {
            let shared = &shared;
            scope.spawn(move || work(slot, shared));
        }
    });
    work(0, &alone);

    let results = results
        .into_inner()
        .map_err(|_error| anyhow::anyhow!("a drill worker panicked"))?;
    let failed = results.iter().filter(|passed| !**passed).count();
    anyhow::ensure!(!results.is_empty(), "no drill matches");
    anyhow::ensure!(failed == 0, "{failed} of {} drills failed", results.len());
    Ok(())
}
