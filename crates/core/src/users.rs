//! Users: lookup by sync token, profile updates (plan §3.5, B5, B6).
use std::collections::BTreeMap;

use sea_orm::{ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter};

use crate::entities::{config, user};
use crate::{CoreError, CoreResult, util};

pub const GATEWAY_MAX: usize = 255;

/// The user a sync token belongs to. Tokens are unique (m0003), so at most one row matches.
pub async fn find_by_sync_token(db: &impl ConnectionTrait, token: &str) -> CoreResult<Option<user::Model>> {
    if token.is_empty() {
        return Ok(None);
    }
    let found = user::Entity::find().filter(user::Column::ConfigSyncToken.eq(token)).one(db).await?;
    Ok(found.filter(|u| util::secure_eq(&u.config_sync_token, token)))
}

/// Issues a new sync token; the old one stops working at once.
pub async fn regenerate_sync_token(db: &impl ConnectionTrait, user: user::Model) -> CoreResult<user::Model> {
    let mut model: user::ActiveModel = user.into();
    model.config_sync_token = Set(util::new_sync_token());
    model.modified_at = Set(util::now());
    Ok(model.update(db).await?)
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
