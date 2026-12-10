//! Schema migrations. Never edit one that has shipped: add a new file.
pub use sea_orm_migration::prelude::*;

mod m0001_adopt_django_schema;
mod m0002_sessions;
mod m0003_sync_token_unique;
mod m0004_roles;
mod m0005_admin_audit;
mod m0006_session_user;
mod m0007_hash_sync_tokens;
mod m0008_drop_provider_tokens;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m0001_adopt_django_schema::Migration),
            Box::new(m0002_sessions::Migration),
            Box::new(m0003_sync_token_unique::Migration),
            Box::new(m0004_roles::Migration),
            Box::new(m0005_admin_audit::Migration),
            Box::new(m0006_session_user::Migration),
            Box::new(m0007_hash_sync_tokens::Migration),
            Box::new(m0008_drop_provider_tokens::Migration),
        ]
    }
}

/// Runs a file of `;`-terminated statements one at a time; not every driver accepts several in one call.
pub(crate) async fn run_script(manager: &SchemaManager<'_>, script: &str) -> Result<(), DbErr> {
    let conn = manager.get_connection();
    let body: String = script.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
    for statement in body.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        conn.execute_unprepared(statement).await?;
    }
    Ok(())
}
