//! Takes over the tables Django created, or creates them identically on an empty database, so the tagged Django
//! image can still run against the same database during the transition (plan §3.1).
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, Statement};

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0001_adopt_django_schema"
    }
}

/// The last Django migration the schema below matches.
const DJANGO_HEAD: (&str, &str) = ("app", "0006_config_name");

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.has_table("django_migrations").await? {
            let conn = manager.get_connection();
            let backend = conn.get_database_backend();
            let sql = match backend {
                DbBackend::Postgres => "SELECT COUNT(*) AS n FROM django_migrations WHERE app = $1 AND name = $2",
                _ => "SELECT COUNT(*) AS n FROM django_migrations WHERE app = ? AND name = ?",
            };
            let row = conn
                .query_one_raw(Statement::from_sql_and_values(
                    backend,
                    sql,
                    [DJANGO_HEAD.0.into(), DJANGO_HEAD.1.into()],
                ))
                .await?
                .ok_or_else(|| DbErr::Custom("django_migrations count returned no row".into()))?;
            let applied: i64 = row.try_get("", "n")?;
            if applied == 0 {
                return Err(DbErr::Custom(format!(
                    "this database was created by Django but {}.{} is not applied; run the last Django release's \
                     migrations first",
                    DJANGO_HEAD.0, DJANGO_HEAD.1
                )));
            }
            return Ok(());
        }
        if manager.has_table("app_user").await? {
            return Err(DbErr::Custom(
                "app_user exists without django_migrations; refusing to guess its schema".into(),
            ));
        }
        let script = match manager.get_database_backend() {
            DbBackend::MySql => include_str!("sql/adopt_mysql.sql"),
            DbBackend::Postgres => include_str!("sql/adopt_postgres.sql"),
            _ => include_str!("sql/adopt_sqlite.sql"),
        };
        crate::run_script(manager, script).await
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom("the adopted Django schema is never dropped".into()))
    }
}
