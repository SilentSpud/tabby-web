//! Removes provider credentials nothing reads from `extra_data`: refresh and ID tokens everywhere, and access tokens
//! except GitHub's, which the sponsor check uses. Logins stopped storing them (`oauth::providers::UNUSED_TOKENS`).
use sea_orm_migration::prelude::*;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0008_drop_provider_tokens"
    }
}

#[derive(DeriveIden)]
enum Social {
    #[sea_orm(iden = "social_auth_usersocialauth")]
    Table,
    Id,
    Provider,
    ExtraData,
}

const BATCH: u64 = 500;

/// The row's new `extra_data`, if anything had to go. Unparseable values are left as they are.
fn scrub(provider: &str, extra: &str) -> Option<String> {
    let serde_json::Value::Object(mut map) = serde_json::from_str(extra).ok()? else { return None };
    let before = map.len();
    for key in ["access_token", "refresh_token", "id_token"] {
        if !(provider == "github" && key == "access_token") {
            map.remove(key);
        }
    }
    (map.len() != before).then(|| serde_json::Value::Object(map).to_string())
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let mut after = i32::MIN;
        loop {
            let rows = db
                .query_all(
                    &Query::select()
                        .columns([Social::Id, Social::Provider, Social::ExtraData])
                        .from(Social::Table)
                        .and_where(Expr::col(Social::Id).gt(after))
                        .order_by(Social::Id, Order::Asc)
                        .limit(BATCH)
                        .to_owned(),
                )
                .await?;
            let Some(last) = rows.last() else { return Ok(()) };
            after = last.try_get("", "id")?;
            for row in &rows {
                let provider: String = row.try_get("", "provider")?;
                let extra: String = row.try_get("", "extra_data")?;
                let Some(scrubbed) = scrub(&provider, &extra) else { continue };
                let id: i32 = row.try_get("", "id")?;
                db.execute(
                    &Query::update()
                        .table(Social::Table)
                        .value(Social::ExtraData, scrubbed)
                        .and_where(Expr::col(Social::Id).eq(id))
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
    use serde_json::{Value, json};

    use super::scrub;

    fn parsed(s: Option<String>) -> Value {
        serde_json::from_str(&s.unwrap()).unwrap()
    }

    #[test]
    fn keeps_only_what_is_read() {
        let gh = r#"{"login":"a","access_token":"gho","refresh_token":"r"}"#;
        assert_eq!(parsed(scrub("github", gh)), json!({"login": "a", "access_token": "gho"}));
        let oidc = r#"{"id_token":"x","access_token":"y","groups":["g"]}"#;
        assert_eq!(parsed(scrub("oidc", oidc)), json!({"groups": ["g"]}));
        assert_eq!(scrub("github", r#"{"login":"a","access_token":"gho"}"#), None);
        assert_eq!(scrub("gitlab", "not json"), None);
    }
}
