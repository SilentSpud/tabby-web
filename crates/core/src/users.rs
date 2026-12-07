//! Users: profile updates (plan §3.5).
use std::collections::BTreeMap;

use sea_orm::{ActiveModelTrait, ActiveValue::Set, ConnectionTrait, EntityTrait};

use crate::entities::{config, user};
use crate::{CoreError, CoreResult, util};

pub const GATEWAY_MAX: usize = 255;

/// What `PUT /api/1/user` may change.
#[derive(Clone, Debug, Default)]
pub struct ProfileUpdate {
    pub active_config: Option<Option<i64>>,
    pub custom_connection_gateway: Option<Option<String>>,
    pub custom_connection_gateway_token: Option<Option<String>>,
    pub config_sync_token: Option<String>,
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
        ("config_sync_token", &update.config_sync_token.clone().map(Some)),
    ] {
        if value.as_ref().and_then(|v| v.as_deref()).is_some_and(|v| v.chars().count() > GATEWAY_MAX) {
            errors.insert(
                field.to_owned(),
                vec![format!("Ensure this field has no more than {GATEWAY_MAX} characters.")],
            );
        }
    }
    if let Some(Some(id)) = update.active_config {
        let owned = config::Entity::find_by_id(id).one(db).await?;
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
    if let Some(v) = update.config_sync_token {
        model.config_sync_token = Set(v);
    }
    model.modified_at = Set(util::now());
    Ok(model.update(db).await?)
}
