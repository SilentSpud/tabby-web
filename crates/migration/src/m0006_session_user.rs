//! `tabby_session.user_id`, so a user's sessions can be ended together, filled in from the existing rows.
//! Rows without a user (logins never finished) get the short expiry new ones have.
use sea_orm::prelude::DateTimeUtc;
use sea_orm_migration::prelude::*;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0006_session_user"
    }
}

#[derive(DeriveIden)]
enum TabbySession {
    Table,
    Id,
    Data,
    ExpiryDate,
    UserId,
}

const INDEX: &str = "tabby_session_user_id";
/// `tabby_server::session::PENDING_AGE`.
const PENDING_AGE_SECS: i64 = 3600;

/// Django stored the id as a string; numbers are accepted too, as the session layer does.
fn user_of(data: &str) -> Option<i64> {
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    match value.get("_auth_user_id")? {
        serde_json::Value::String(s) => s.parse().ok(),
        serde_json::Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // No foreign key: a session outliving its user is harmless, and app_user belongs to Django
        manager
            .alter_table(
                Table::alter()
                    .table(TabbySession::Table)
                    .add_column(ColumnDef::new(TabbySession::UserId).big_integer().null())
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(Index::create().name(INDEX).table(TabbySession::Table).col(TabbySession::UserId).to_owned())
            .await?;
        let db = manager.get_connection();
        let rows = db
            .query_all(
                &Query::select()
                    .columns([TabbySession::Id, TabbySession::Data, TabbySession::ExpiryDate])
                    .from(TabbySession::Table)
                    .to_owned(),
            )
            .await?;
        let pending_until = chrono::Utc::now() + chrono::Duration::seconds(PENDING_AGE_SECS);
        for row in rows {
            let id: String = row.try_get("", "id")?;
            let data: String = row.try_get("", "data")?;
            let expiry: DateTimeUtc = row.try_get("", "expiry_date")?;
            let mut update = Query::update();
            update.table(TabbySession::Table).and_where(Expr::col(TabbySession::Id).eq(id));
            // Always written: on MariaDB the column is `ON UPDATE current_timestamp()`, so leaving it out of an
            // UPDATE would expire the session on the spot
            match user_of(&data) {
                Some(user) => update.value(TabbySession::UserId, user).value(TabbySession::ExpiryDate, expiry),
                None if expiry > pending_until => update.value(TabbySession::ExpiryDate, pending_until),
                None => continue,
            };
            db.execute(&update).await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.drop_index(Index::drop().name(INDEX).table(TabbySession::Table).to_owned()).await?;
        manager
            .alter_table(Table::alter().table(TabbySession::Table).drop_column(TabbySession::UserId).to_owned())
            .await
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn user_of() {
        assert_eq!(super::user_of(r#"{"_auth_user_id": "12"}"#), Some(12));
        assert_eq!(super::user_of(r#"{"_auth_user_id": 7}"#), Some(7));
        assert_eq!(super::user_of(r#"{"oauth:github": {}}"#), None);
        assert_eq!(super::user_of("not json"), None);
    }
}
