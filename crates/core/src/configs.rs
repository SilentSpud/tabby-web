//! Config CRUD, always scoped to the owner (plan §3.5).
use std::collections::BTreeMap;

use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, TransactionTrait,
};

use crate::entities::{config, user};
use crate::{CoreError, CoreResult, util};

pub const NAME_MAX: usize = 255;
pub const VERSION_MAX: usize = 32;

/// Fields a caller may set; `None` leaves a field as it is (or at its default on create).
#[derive(Clone, Debug, Default)]
pub struct ConfigInput {
    pub name: Option<String>,
    pub content: Option<String>,
    pub last_used_with_version: Option<Option<String>>,
}

impl ConfigInput {
    fn validate(&self) -> CoreResult<()> {
        let mut errors = BTreeMap::new();
        let mut check = |field: &str, value: Option<&str>, max: usize| {
            if let Some(v) = value
                && v.chars().count() > max
            {
                errors.insert(field.to_owned(), vec![format!("Ensure this field has no more than {max} characters.")]);
            }
        };
        check("name", self.name.as_deref(), NAME_MAX);
        check("last_used_with_version", self.last_used_with_version.as_ref().and_then(|v| v.as_deref()), VERSION_MAX);
        if errors.is_empty() { Ok(()) } else { Err(CoreError::Invalid(errors)) }
    }
}

/// `Config.save()` named a blank config after the day it was saved.
pub fn default_name() -> String {
    format!("Unnamed config ({})", util::now().format("%Y-%m-%d"))
}

pub async fn list(db: &impl ConnectionTrait, user_id: i64) -> CoreResult<Vec<config::Model>> {
    Ok(config::Entity::find()
        .filter(config::Column::UserId.eq(user_id))
        .order_by_asc(config::Column::Id)
        .all(db)
        .await?)
}

pub async fn get(db: &impl ConnectionTrait, user_id: i64, id: i64) -> CoreResult<config::Model> {
    config::Entity::find_by_id(id).filter(config::Column::UserId.eq(user_id)).one(db).await?.ok_or(CoreError::NotFound)
}

pub async fn create(db: &impl ConnectionTrait, user_id: i64, input: ConfigInput) -> CoreResult<config::Model> {
    input.validate()?;
    let now = util::now();
    let model = config::ActiveModel {
        user_id: Set(user_id),
        name: Set(input.name.filter(|n| !n.is_empty()).unwrap_or_else(default_name)),
        content: Set(input.content.unwrap_or_else(|| "{}".to_owned())),
        last_used_with_version: Set(input.last_used_with_version.flatten()),
        created_at: Set(now),
        modified_at: Set(now),
        ..Default::default()
    };
    Ok(model.insert(db).await?)
}

pub async fn update(db: &impl ConnectionTrait, user_id: i64, id: i64, input: ConfigInput) -> CoreResult<config::Model> {
    let existing = get(db, user_id, id).await?;
    input.validate()?;
    let mut model: config::ActiveModel = existing.into();
    if let Some(name) = input.name {
        model.name = Set(if name.is_empty() { default_name() } else { name });
    }
    if let Some(content) = input.content {
        model.content = Set(content);
    }
    if let Some(version) = input.last_used_with_version {
        model.last_used_with_version = Set(version);
    }
    model.modified_at = Set(util::now());
    Ok(model.update(db).await?)
}

/// Deletes a config and clears any `active_config` pointing at it (Django's `SET_NULL`, done in the ORM, so
/// the database constraint doesn't do it for us).
pub async fn delete(db: &DatabaseConnection, user_id: i64, id: i64) -> CoreResult<()> {
    let txn = db.begin().await?;
    get(&txn, user_id, id).await?;
    user::Entity::update_many()
        .col_expr(user::Column::ActiveConfigId, sea_orm::sea_query::Expr::value(Option::<i64>::None))
        .filter(user::Column::ActiveConfigId.eq(id))
        .exec(&txn)
        .await?;
    config::Entity::delete_by_id(id).exec(&txn).await?;
    txn.commit().await?;
    Ok(())
}
