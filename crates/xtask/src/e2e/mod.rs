pub mod binary;
mod kind;
mod postgres;

/// Storage backend for one e2e run. Every lane runs once with Postgres and once without it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Storage {
    Postgres,
    None,
}

pub fn run(lane: &str) -> anyhow::Result<()> {
    if !matches!(lane, "binary" | "kind" | "authentik") {
        anyhow::bail!("unknown e2e lane `{lane}`; expected `binary`, `kind` or `authentik`");
    }
    let runtime = tokio::runtime::Runtime::new()?;
    // Authentik takes minutes to start, so this lane runs once, without Postgres.
    if lane == "authentik" {
        return runtime.block_on(binary::authentik::run());
    }
    for storage in [Storage::Postgres, Storage::None] {
        match lane {
            "binary" => runtime.block_on(binary::run(storage))?,
            _ => kind::run(storage)?,
        }
    }
    Ok(())
}
