//! Unique config_sync_token, regenerating collisions first (B5).
use rand::Rng;
use sea_orm_migration::prelude::*;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0003_sync_token_unique"
    }
}

const INDEX: &str = "app_user_config_sync_token_uniq";

#[derive(DeriveIden)]
enum AppUser {
    Table,
    Id,
    ConfigSyncToken,
}

/// `secrets.token_hex(64)`, as `tabby_core::util::new_sync_token` makes them.
fn new_token() -> String {
    let bytes: [u8; 64] = rand::rng().random();
    hex::encode(bytes)
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let shared = Query::select()
            .column(AppUser::ConfigSyncToken)
            .from(AppUser::Table)
            .group_by_col(AppUser::ConfigSyncToken)
            .and_having(Expr::col(AppUser::Id).count().gt(1))
            .to_owned();
        let mut tokens: Vec<String> = vec![];
        for row in db.query_all(&shared).await? {
            tokens.push(row.try_get("", "config_sync_token")?);
        }
        for token in tokens {
            let ids = Query::select()
                .column(AppUser::Id)
                .from(AppUser::Table)
                .and_where(Expr::col(AppUser::ConfigSyncToken).eq(token))
                .order_by(AppUser::Id, Order::Asc)
                .to_owned();
            // The oldest account keeps the token: there's no telling who copied whom (B5)
            for row in db.query_all(&ids).await?.into_iter().skip(1) {
                let id: i64 = row.try_get("", "id")?;
                let update = Query::update()
                    .table(AppUser::Table)
                    .value(AppUser::ConfigSyncToken, new_token())
                    .and_where(Expr::col(AppUser::Id).eq(id))
                    .to_owned();
                db.execute(&update).await?;
            }
        }
        manager
            .create_index(
                Index::create().name(INDEX).table(AppUser::Table).col(AppUser::ConfigSyncToken).unique().to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.drop_index(Index::drop().name(INDEX).table(AppUser::Table).to_owned()).await
    }
}
