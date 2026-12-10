//! Users: lookup by sync token, profile updates (plan §3.5, B5, B6).
use std::collections::BTreeMap;

use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, PaginatorTrait,
    QueryFilter, QueryOrder, TransactionTrait,
};

use crate::entities::{config, session, social_auth, user};
use crate::{CoreError, CoreResult, util};

pub const GATEWAY_MAX: usize = 255;

/// The user a sync token belongs to. Tokens are stored hashed and unique (m0003, m0007), so at most one row
/// matches. A plaintext row (written by a rolled-back Django in between) still works once and is hashed then;
/// a stored hash is never accepted as a token.
pub async fn find_by_sync_token(db: &impl ConnectionTrait, token: &str) -> CoreResult<Option<user::Model>> {
    if token.is_empty() || token.starts_with(util::SYNC_TOKEN_HASH_PREFIX) {
        return Ok(None);
    }
    let hashed = util::hash_sync_token(token);
    let found = user::Entity::find().filter(user::Column::ConfigSyncToken.eq(&hashed)).one(db).await?;
    if found.is_some() {
        return Ok(found);
    }
    let Some(legacy) = user::Entity::find().filter(user::Column::ConfigSyncToken.eq(token)).one(db).await? else {
        return Ok(None);
    };
    if !util::secure_eq(&legacy.config_sync_token, token) {
        return Ok(None);
    }
    let mut model: user::ActiveModel = legacy.into();
    model.config_sync_token = Set(hashed);
    Ok(Some(model.update(db).await?))
}

/// Deletes every browser session of `user_id`; sync tokens are untouched. Returns how many there were.
pub async fn end_sessions(db: &impl ConnectionTrait, user_id: i64) -> Result<u64, sea_orm::DbErr> {
    let res = session::Entity::delete_many().filter(session::Column::UserId.eq(user_id)).exec(db).await?;
    Ok(res.rows_affected)
}

/// Issues a new sync token; the old one stops working at once. Returns the token itself, which is shown once:
/// only its hash is stored.
pub async fn regenerate_sync_token(db: &impl ConnectionTrait, user: user::Model) -> CoreResult<(user::Model, String)> {
    let token = util::new_sync_token();
    let mut model: user::ActiveModel = user.into();
    model.config_sync_token = Set(util::hash_sync_token(&token));
    model.modified_at = Set(util::now());
    Ok((model.update(db).await?, token))
}

/// What `PUT /api/1/user` may change. `config_sync_token` is deliberately absent (B5).
#[derive(Clone, Debug, Default)]
pub struct ProfileUpdate {
    pub active_config: Option<Option<i64>>,
    pub custom_connection_gateway: Option<Option<String>>,
    pub custom_connection_gateway_token: Option<Option<String>>,
}

pub async fn update_profile(
    db: &impl ConnectionTrait,
    user: user::Model,
    update: ProfileUpdate,
) -> CoreResult<user::Model> {
    let mut errors = BTreeMap::new();
    for (field, value) in [
        ("custom_connection_gateway", &update.custom_connection_gateway),
        ("custom_connection_gateway_token", &update.custom_connection_gateway_token),
    ] {
        if value.as_ref().and_then(|v| v.as_deref()).is_some_and(|v| v.chars().count() > GATEWAY_MAX) {
            errors.insert(
                field.to_owned(),
                vec![format!("Ensure this field has no more than {GATEWAY_MAX} characters.")],
            );
        }
    }
    // Another user's config is reported exactly like a missing one (B6)
    if let Some(Some(id)) = update.active_config {
        let owned = config::Entity::find_by_id(id).filter(config::Column::UserId.eq(user.id)).one(db).await?;
        if owned.is_none() {
            errors.insert("active_config".to_owned(), vec![format!("Invalid pk \"{id}\" - object does not exist.")]);
        }
    }
    if !errors.is_empty() {
        return Err(CoreError::Invalid(errors));
    }
    let mut model: user::ActiveModel = user.into();
    if let Some(v) = update.active_config {
        model.active_config_id = Set(v);
    }
    if let Some(v) = update.custom_connection_gateway {
        model.custom_connection_gateway = Set(v);
    }
    if let Some(v) = update.custom_connection_gateway_token {
        model.custom_connection_gateway_token = Set(v);
    }
    model.modified_at = Set(util::now());
    Ok(model.update(db).await?)
}

/// One of the caller's own logins, for Settings (B15). `extra_data` stays here: it holds provider tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnLink {
    pub id: i32,
    pub provider: String,
    /// GitHub's login when the provider stored one, else the provider's uid.
    pub label: String,
}

pub async fn own_links(db: &impl ConnectionTrait, user_id: i64) -> CoreResult<Vec<OwnLink>> {
    let rows = social_auth::Entity::find()
        .filter(social_auth::Column::UserId.eq(user_id))
        .order_by_asc(social_auth::Column::Created)
        .order_by_asc(social_auth::Column::Id)
        .all(db)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let login = r.extra().get("login").and_then(|v| v.as_str()).filter(|v| !v.is_empty()).map(str::to_owned);
            OwnLink { id: r.id, label: login.unwrap_or_else(|| r.uid.clone()), provider: r.provider }
        })
        .collect())
}

/// Removes one of the caller's own logins. Refuses the last: without one the account can't be reached.
pub async fn unlink_own(db: &DatabaseConnection, user_id: i64, social_id: i32) -> CoreResult<()> {
    let txn = db.begin().await?;
    social_auth::Entity::find_by_id(social_id)
        .filter(social_auth::Column::UserId.eq(user_id))
        .one(&txn)
        .await?
        .ok_or(CoreError::NotFound)?;
    let count = social_auth::Entity::find().filter(social_auth::Column::UserId.eq(user_id)).count(&txn).await?;
    if count <= 1 {
        return Err(CoreError::field("social", "This is your last way to log in."));
    }
    social_auth::Entity::delete_by_id(social_id).exec(&txn).await?;
    txn.commit().await?;
    Ok(())
}
