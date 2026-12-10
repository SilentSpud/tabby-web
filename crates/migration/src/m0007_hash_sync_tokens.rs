//! Sync tokens stored as `sha256:<hex>` instead of the token (`tabby_core::util::hash_sync_token`). Every existing
//! token keeps working; it just can't be shown again. There is no way back: `down` leaves the hashes.
use sea_orm_migration::prelude::*;
use sha2::{Digest, Sha256};

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0007_hash_sync_tokens"
    }
}

#[derive(DeriveIden)]
enum AppUser {
    Table,
    Id,
    ConfigSyncToken,
}

const PREFIX: &str = "sha256:";
const BATCH: u64 = 500;

fn hash(token: &str) -> String {
    format!("{PREFIX}{}", hex::encode(Sha256::digest(token.as_bytes())))
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let mut after = i64::MIN;
        loop {
            let rows = db
                .query_all(
                    &Query::select()
                        .columns([AppUser::Id, AppUser::ConfigSyncToken])
                        .from(AppUser::Table)
                        .and_where(Expr::col(AppUser::Id).gt(after))
                        .order_by(AppUser::Id, Order::Asc)
                        .limit(BATCH)
                        .to_owned(),
                )
                .await?;
            let Some(last) = rows.last() else { return Ok(()) };
            after = last.try_get("", "id")?;
            for row in &rows {
                let token: String = row.try_get("", "config_sync_token")?;
                if token.starts_with(PREFIX) {
                    continue;
                }
                let id: i64 = row.try_get("", "id")?;
                db.execute(
                    &Query::update()
                        .table(AppUser::Table)
                        .value(AppUser::ConfigSyncToken, hash(&token))
                        .and_where(Expr::col(AppUser::Id).eq(id))
                        .to_owned(),
                )
                .await?;
            }
        }
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn same_hash_as_the_server() {
        assert_eq!(super::hash("abc"), "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
