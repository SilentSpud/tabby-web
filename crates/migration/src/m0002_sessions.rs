//! Browser sessions. Django's are not carried over: cutover logs everyone out once (plan §3.3).
use sea_orm_migration::prelude::*;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0002_sessions"
    }
}

#[derive(DeriveIden)]
enum TabbySession {
    Table,
    Id,
    Data,
    ExpiryDate,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(TabbySession::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(TabbySession::Id).string_len(64).not_null().primary_key())
                    .col(ColumnDef::new(TabbySession::Data).text().not_null())
                    .col(ColumnDef::new(TabbySession::ExpiryDate).timestamp_with_time_zone().not_null())
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("tabby_session_expiry_date")
                    .table(TabbySession::Table)
                    .col(TabbySession::ExpiryDate)
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.drop_table(Table::drop().table(TabbySession::Table).to_owned()).await
    }
}
