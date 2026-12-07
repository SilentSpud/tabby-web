//! The admin audit log (plan §3.7).
use sea_orm_migration::prelude::*;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0005_admin_audit"
    }
}

#[derive(DeriveIden)]
enum TabbyAdminAudit {
    Table,
    Id,
    At,
    ActorId,
    ActorKind,
    Action,
    TargetType,
    TargetId,
    Detail,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // actor_id has no foreign key: entries must outlive the users they mention
        manager
            .create_table(
                Table::create()
                    .table(TabbyAdminAudit::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(TabbyAdminAudit::Id).big_integer().not_null().auto_increment().primary_key())
                    .col(ColumnDef::new(TabbyAdminAudit::At).timestamp_with_time_zone().not_null())
                    .col(ColumnDef::new(TabbyAdminAudit::ActorId).big_integer().null())
                    .col(ColumnDef::new(TabbyAdminAudit::ActorKind).string_len(8).not_null())
                    .col(ColumnDef::new(TabbyAdminAudit::Action).string_len(64).not_null())
                    .col(ColumnDef::new(TabbyAdminAudit::TargetType).string_len(32).not_null())
                    .col(ColumnDef::new(TabbyAdminAudit::TargetId).string_len(64).null())
                    // JSON as text: MariaDB, Postgres and SQLite disagree on a native JSON type
                    .col(ColumnDef::new(TabbyAdminAudit::Detail).text().not_null())
                    .to_owned(),
            )
            .await?;
        for (name, col) in [
            ("tabby_admin_audit_at", TabbyAdminAudit::At),
            ("tabby_admin_audit_actor_id", TabbyAdminAudit::ActorId),
            ("tabby_admin_audit_action", TabbyAdminAudit::Action),
        ] {
            manager.create_index(Index::create().name(name).table(TabbyAdminAudit::Table).col(col).to_owned()).await?;
        }
        manager
            .create_index(
                Index::create()
                    .name("tabby_admin_audit_target")
                    .table(TabbyAdminAudit::Table)
                    .col(TabbyAdminAudit::TargetType)
                    .col(TabbyAdminAudit::TargetId)
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.drop_table(Table::drop().table(TabbyAdminAudit::Table).if_exists().to_owned()).await
    }
}
