//! Roles, role rules and manual grants (plan §3.9). Seeding needs the environment, so the server does it.
use sea_orm_migration::prelude::*;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0004_roles"
    }
}

#[derive(DeriveIden)]
enum TabbyRole {
    Table,
    Id,
    Name,
    Description,
    MaxConnections,
    UpgradeText,
    UpgradeUrl,
    IsDefault,
}

#[derive(DeriveIden)]
enum TabbyRoleRule {
    Table,
    Id,
    RoleId,
    Kind,
    Params,
}

#[derive(DeriveIden)]
enum TabbyUserRole {
    Table,
    UserId,
    RoleId,
    GrantedBy,
    GrantedAt,
}

#[derive(DeriveIden)]
enum AppUser {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // datetime(6) as Django uses on MySQL: a MySQL `timestamp` stops at 2038 and may auto-update
        let mut granted_at = ColumnDef::new(TabbyUserRole::GrantedAt);
        match manager.get_database_backend() {
            sea_orm::DatabaseBackend::MySql => granted_at.custom(Alias::new("datetime(6)")),
            _ => granted_at.timestamp_with_time_zone(),
        };
        granted_at.not_null();
        manager
            .create_table(
                Table::create()
                    .table(TabbyRole::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(TabbyRole::Id).big_integer().not_null().auto_increment().primary_key())
                    .col(ColumnDef::new(TabbyRole::Name).string_len(150).not_null().unique_key())
                    .col(ColumnDef::new(TabbyRole::Description).text().not_null())
                    .col(ColumnDef::new(TabbyRole::MaxConnections).integer().null())
                    .col(ColumnDef::new(TabbyRole::UpgradeText).text().not_null())
                    .col(ColumnDef::new(TabbyRole::UpgradeUrl).string_len(500).not_null())
                    .col(ColumnDef::new(TabbyRole::IsDefault).boolean().not_null())
                    .to_owned(),
            )
            .await?;
        // params is JSON kept as text, like social_auth's extra_data, so every dialect reads it the same way
        manager
            .create_table(
                Table::create()
                    .table(TabbyRoleRule::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(TabbyRoleRule::Id).big_integer().not_null().auto_increment().primary_key())
                    .col(ColumnDef::new(TabbyRoleRule::RoleId).big_integer().not_null())
                    .col(ColumnDef::new(TabbyRoleRule::Kind).string_len(32).not_null())
                    .col(ColumnDef::new(TabbyRoleRule::Params).text().not_null())
                    .foreign_key(
                        ForeignKey::create()
                            .name("tabby_role_rule_role_id_fk")
                            .from(TabbyRoleRule::Table, TabbyRoleRule::RoleId)
                            .to(TabbyRole::Table, TabbyRole::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(TabbyUserRole::Table)
                    .if_not_exists()
                    .col(ColumnDef::new(TabbyUserRole::UserId).big_integer().not_null())
                    .col(ColumnDef::new(TabbyUserRole::RoleId).big_integer().not_null())
                    .col(ColumnDef::new(TabbyUserRole::GrantedBy).string_len(150).not_null())
                    .col(granted_at)
                    .primary_key(Index::create().col(TabbyUserRole::UserId).col(TabbyUserRole::RoleId))
                    .foreign_key(
                        ForeignKey::create()
                            .name("tabby_user_role_user_id_fk")
                            .from(TabbyUserRole::Table, TabbyUserRole::UserId)
                            .to(AppUser::Table, AppUser::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("tabby_user_role_role_id_fk")
                            .from(TabbyUserRole::Table, TabbyUserRole::RoleId)
                            .to(TabbyRole::Table, TabbyRole::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("tabby_role_rule_role_id")
                    .table(TabbyRoleRule::Table)
                    .col(TabbyRoleRule::RoleId)
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("tabby_user_role_role_id")
                    .table(TabbyUserRole::Table)
                    .col(TabbyUserRole::RoleId)
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for table in [TabbyUserRole::Table.into_iden(), TabbyRoleRule::Table.into_iden(), TabbyRole::Table.into_iden()]
        {
            manager.drop_table(Table::drop().table(table).if_exists().to_owned()).await?;
        }
        Ok(())
    }
}
