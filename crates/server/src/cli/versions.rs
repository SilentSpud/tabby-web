//! `add-version` and `remove-version`: manage the Tabby builds in `APP_DIST_STORAGE`.
use anyhow::{anyhow, bail};
use clap::Subcommand;
use tabby_core::CoreError;
use tabby_core::config::Settings;
use tabby_core::storage::Storage;
use tabby_core::versions;

#[derive(Subcommand)]
pub enum Command {
    /// Download a Tabby version's packages from NPM_REGISTRY and install it, replacing any copy already there
    AddVersion { version: String },
    /// Delete an installed Tabby version
    RemoveVersion { version: String },
}

pub async fn run(cmd: Command, settings: Settings) -> anyhow::Result<()> {
    let storage = Storage::from_url(&settings.app_dist_storage)?;
    match cmd {
        Command::AddVersion { version } => {
            versions::add(&storage, &settings.npm_registry, &version).await.map_err(describe)?;
            println!("installed {version}");
        }
        Command::RemoveVersion { version } => {
            if !versions::remove(&storage, &version).await.map_err(describe)? {
                bail!("{version} is not installed");
            }
            println!("removed {version}");
        }
    }
    Ok(())
}

/// Field errors carry the useful message; `CoreError`'s own text is only "invalid input".
fn describe(e: CoreError) -> anyhow::Error {
    match e {
        CoreError::Invalid(fields) => anyhow!(fields.into_values().flatten().collect::<Vec<_>>().join("; ")),
        other => other.into(),
    }
}
