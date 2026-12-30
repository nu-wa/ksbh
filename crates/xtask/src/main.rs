use facet::Facet;
use figue::{self as args, FigueBuiltins};

mod bench;
mod build;
mod changelog;
mod chart;
mod crd;
mod css;
mod demo;
mod dev_cluster;
mod docs;
mod drill;
mod e2e;
mod helm_repo;
mod image;
mod lab;
mod metrics_snapshot;
mod pingora;
mod publish;
mod registry_cleanup;
mod release;

/// The repository root, used as the working directory for cargo and helm commands.
pub const REPO_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

#[derive(Facet, Debug)]
#[repr(u8)]
pub enum Command {
    /// Build the workspace with cargo
    Build {
        /// Build with the release profile
        #[facet(args::named)]
        release: bool,
    },
    /// Run end-to-end tests for one lane: `binary`, `kind`, `authentik` or `conformance`
    E2e {
        /// Lane to run: binary, kind or authentik
        #[facet(args::positional)]
        lane: String,
    },
    /// Run what to run before pushing: unit tests, the binary e2e tests and the drills
    Check,
    /// Generate the ModuleConfiguration CRD into the Helm chart
    Crd,
    /// Lint the Helm chart and render it in both provider modes
    Chart,
    /// Check that vendor/ is Pingora from crates.io plus vendor/patches and nothing else
    Pingora,
    /// Regenerate the docs and UI stylesheets from shared.css
    Css,
    /// Build the docs site into docs/public
    Docs {
        /// Serve the site with live reload instead of building it
        #[facet(args::named)]
        serve: bool,
    },
    /// Build the release Docker image for this machine, tagged ksbh:local
    Image,
    /// Create or delete a kind cluster for manual testing: `up` or `down`
    Kind {
        /// up or down
        #[facet(args::positional)]
        action: String,
    },
    /// Real applications behind ksbh in a local kind cluster: `up`, `test` or `down`
    Lab {
        /// up, test or down
        #[facet(args::positional)]
        action: String,
        /// Only run checks whose name contains this
        #[facet(args::positional)]
        filter: Option<String>,
    },
    /// Run ksbh locally with the proof-of-work challenge in front of a test page
    Demo,
    /// Print the changelog for everything since the last tag
    Changelog,
    /// Set the ksbh and chart version and regenerate CHANGELOG.md
    Release {
        /// New version, e.g. 0.2.0 or 0.2.0-beta.2
        #[facet(args::positional)]
        version: String,
    },
    /// Build the static Helm repository into dist/helm-repo, keeping published versions
    HelmRepo,
    /// Build and push the release, docs and charts images (used by CI)
    Publish {
        /// Build the docs and Helm repository, then print the images instead of pushing
        #[facet(args::named)]
        dry_run: bool,
    },
    /// Run failure drills against a real ksbh: broken configs, rotated certificates and so on
    Drill {
        /// Only run drills whose name contains this
        #[facet(args::positional)]
        name: Option<String>,
        /// Only run the drills that can run `together`, or the ones that must run `alone`
        #[facet(args::named)]
        group: Option<String>,
    },
    /// Build the Wasm modules that the e2e tests and drills load into target/drill/modules, for CI
    DrillModules,
    /// Save the proxy's performance numbers from VictoriaMetrics or Prometheus as JSON, to share
    MetricsSnapshot {
        /// Base URL of the query API, like http://localhost:8428; or set KSBH_METRICS_URL
        #[facet(args::named)]
        url: Option<String>,
        /// How far back from the end to look, like 30m, 1h or 7d; 1h when left out
        #[facet(args::named)]
        range: Option<String>,
        /// Unix time, in seconds, where the window ends; now when left out. Use it to look at an older version
        #[facet(args::named)]
        end: Option<String>,
        /// Where to write the file; target/metrics-snapshot/ when left out
        #[facet(args::named)]
        output: Option<String>,
    },
    /// Run load benchmarks; optionally only the scenario with this name
    Bench {
        /// Only scenarios whose name contains this, or `compare` to compare the last two saved runs
        #[facet(args::positional)]
        scenario: Option<String>,
        /// Benchmark this ksbh binary instead of building target/release/ksbh
        #[facet(args::named)]
        binary: Option<String>,
        /// About 10 minutes instead of half a minute: more scenarios, longer runs, unpinned runs, nginx for
        /// reference, and the highest rate k6 reached (limited by the client, not by ksbh)
        #[facet(args::named)]
        full: bool,
    },
}

#[derive(Facet, Debug)]
pub struct Args {
    #[facet(args::subcommand)]
    command: Command,

    /// Standard CLI options (--help, --version, --completions)
    #[facet(flatten)]
    builtins: FigueBuiltins,
}

fn main() -> anyhow::Result<()> {
    let args: Args = figue::from_std_args::<Args>().into_result()?.value;

    match args.command {
        Command::Build { release } => build::run(release),
        Command::E2e { lane } => e2e::run(&lane),
        Command::Check => {
            let shell = xshell::Shell::new()?;
            shell.change_dir(REPO_ROOT);
            let started = ::std::time::Instant::now();
            xshell::cmd!(shell, "cargo nextest run --workspace").run()?;
            e2e::run("binary")?;
            drill::run(None, None)?;
            println!("all checks passed in {}s", started.elapsed().as_secs());
            Ok(())
        }
        Command::Crd => crd::run(),
        Command::Chart => chart::run(),
        Command::Pingora => pingora::run(),
        Command::Css => css::run(),
        Command::Docs { serve } => docs::run(&xshell::Shell::new()?, serve),
        Command::Image => image::run(),
        Command::Kind { action } => dev_cluster::run(&action),
        Command::Lab { action, filter } => lab::run(&action, filter.as_deref()),
        Command::Demo => demo::run(),
        Command::Changelog => changelog::run(),
        Command::Release { version } => release::run(&version),
        Command::HelmRepo => helm_repo::run(&xshell::Shell::new()?, true, None).map(|_| ()),
        Command::Publish { dry_run } => publish::run(dry_run),
        Command::Drill { name, group } => drill::run(name.as_deref(), group.as_deref()),
        Command::DrillModules => drill::wasm::prepare(),
        Command::MetricsSnapshot {
            url,
            range,
            end,
            output,
        } => metrics_snapshot::run(
            url.as_deref(),
            range.as_deref(),
            end.as_deref(),
            output.as_deref(),
        ),
        Command::Bench {
            scenario,
            binary,
            full,
        } => bench::run(scenario.as_deref(), binary.as_deref(), full),
    }
}
