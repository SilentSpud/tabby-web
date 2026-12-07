//! user, gateway and audit commands (admin area). PLACEHOLDER: filled in by its area's branch.
use clap::Subcommand;
use tabby_core::config::Settings;

#[derive(Subcommand)]
pub enum Command {}

pub async fn run(cmd: Command, _settings: Settings) -> anyhow::Result<()> {
    match cmd {}
}
