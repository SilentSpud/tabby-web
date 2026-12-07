//! `tabby serve | migrate | <admin commands>`. Admin, version and role commands live in their own modules.
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use tabby_core::config::Settings;
use tabby_core::db;

use crate::{AppState, router, session};

pub mod admin;
pub mod roles;
pub mod versions;

#[derive(Parser)]
#[command(name = "tabby", version, about = "Tabby Web server and admin tool")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Run the web server (migrates first unless --no-migrate)
    Serve {
        #[arg(long)]
        no_migrate: bool,
    },
    /// Bring the database schema up to date
    Migrate,
    #[command(flatten)]
    Versions(versions::Command),
    #[command(flatten)]
    Roles(roles::Command),
    #[command(flatten)]
    Admin(admin::Command),
}

pub async fn run(cli: Cli) -> anyhow::Result<()> {
    let settings = Settings::from_process_env().context("reading configuration")?;
    for var in &settings.ignored {
        tracing::warn!("{var} is no longer used and is ignored");
    }
    match cli.command {
        Command::Serve { no_migrate } => serve(settings, !no_migrate).await,
        Command::Migrate => {
            let conn = db::connect(&settings.database_url).await?;
            db::migrate(&conn).await?;
            Ok(())
        }
        Command::Versions(cmd) => versions::run(cmd, settings).await,
        Command::Roles(cmd) => roles::run(cmd, settings).await,
        Command::Admin(cmd) => admin::run(cmd, settings).await,
    }
}

async fn serve(settings: Settings, migrate: bool) -> anyhow::Result<()> {
    tabby_core::storage::Storage::from_url(&settings.app_dist_storage)?;
    let conn = db::connect(&settings.database_url).await.context("connecting to the database")?;
    if migrate {
        db::migrate(&conn).await.context("migrating the database")?;
    }
    roles::startup(&conn, &settings).await;
    let cleanup = conn.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        loop {
            tick.tick().await;
            if let Err(e) = session::delete_expired(&cleanup).await {
                tracing::warn!("expired session cleanup failed: {e}");
            }
        }
    });
    let addr = std::net::SocketAddr::from(([0, 0, 0, 0], settings.port));
    let app = router::build(AppState::new(settings, conn));
    let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("binding {addr}"))?;
    tracing::info!("listening on http://{addr}");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
