//! The admin audit log (plan §3.7). `detail` holds field names and non-secret values only: never tokens, gateway
//! tokens or config content.
use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, QuerySelect,
};
use serde::Serialize;
use serde_json::Value;

use crate::CoreResult;
use crate::entities::user;
use crate::util;

pub mod entity {
    use chrono::{DateTime, Utc};
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "tabby_admin_audit")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        pub at: DateTime<Utc>,
        pub actor_id: Option<i64>,
        pub actor_kind: String,
        pub action: String,
        pub target_type: String,
        pub target_id: Option<String>,
        #[sea_orm(column_type = "Text")]
        pub detail: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub use entity::Entity as AuditLog;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ActorKind {
    Web,
    Cli,
}

impl ActorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ActorKind::Web => "web",
            ActorKind::Cli => "cli",
        }
    }
}

/// Who performs an admin action. Build one with [`Actor::cli`] or [`Actor::web`]; the services trust it.
#[derive(Clone, Debug)]
pub struct Actor {
    pub id: Option<i64>,
    pub kind: ActorKind,
    pub is_superuser: bool,
}

impl Actor {
    /// Shell access to the server already means full control, so the CLI acts as a superuser.
    pub fn cli() -> Self {
        Actor { id: None, kind: ActorKind::Cli, is_superuser: true }
    }

    /// The admin zone's actor: a logged-in, active staff user (session auth only, never a sync token).
    pub fn web(user: &user::Model) -> CoreResult<Self> {
        if !(user.is_active && user.is_staff) {
            return Err(crate::CoreError::Forbidden);
        }
        Ok(Actor { id: Some(user.id), kind: ActorKind::Web, is_superuser: user.is_superuser })
    }

    pub fn require_superuser(&self) -> CoreResult<()> {
        if self.is_superuser { Ok(()) } else { Err(crate::CoreError::Forbidden) }
    }
}

/// Writes one entry. Call it inside the transaction that made the change, so neither exists without the other.
pub async fn record<C: ConnectionTrait>(
    db: &C,
    actor: &Actor,
    action: &str,
    target_type: &str,
    target_id: Option<String>,
    detail: Value,
) -> CoreResult<()> {
    entity::ActiveModel {
        at: Set(util::now()),
        actor_id: Set(actor.id),
        actor_kind: Set(actor.kind.as_str().to_owned()),
        action: Set(action.to_owned()),
        target_type: Set(target_type.to_owned()),
        target_id: Set(target_id),
        detail: Set(detail.to_string()),
        ..Default::default()
    }
    .insert(db)
    .await?;
    Ok(())
}

#[derive(Clone, Debug, Default)]
pub struct AuditFilter {
    pub actor_id: Option<i64>,
    pub actor_kind: Option<ActorKind>,
    /// Exact action name, or a prefix ending in `.` (`user.` matches every user action).
    pub action: Option<String>,
    pub target_type: Option<String>,
    pub target_id: Option<String>,
    pub since: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AuditEntry {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub actor_id: Option<i64>,
    /// The actor's current username; `None` for the CLI or a since-deleted user.
    pub actor_name: Option<String>,
    pub actor_kind: String,
    pub action: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub detail: Value,
}

/// Newest first.
pub async fn list<C: ConnectionTrait>(
    db: &C,
    filter: &AuditFilter,
    page: crate::admin::PageRequest,
) -> CoreResult<crate::admin::Page<AuditEntry>> {
    let mut q = AuditLog::find();
    if let Some(id) = filter.actor_id {
        q = q.filter(entity::Column::ActorId.eq(id));
    }
    if let Some(kind) = filter.actor_kind {
        q = q.filter(entity::Column::ActorKind.eq(kind.as_str()));
    }
    if let Some(action) = &filter.action {
        q = if action.ends_with('.') {
            q.filter(entity::Column::Action.starts_with(action.as_str()))
        } else {
            q.filter(entity::Column::Action.eq(action.as_str()))
        };
    }
    if let Some(t) = &filter.target_type {
        q = q.filter(entity::Column::TargetType.eq(t.as_str()));
    }
    if let Some(t) = &filter.target_id {
        q = q.filter(entity::Column::TargetId.eq(t.as_str()));
    }
    if let Some(since) = filter.since {
        q = q.filter(entity::Column::At.gte(since));
    }
    let total = q.clone().count(db).await?;
    let rows = q
        .order_by_desc(entity::Column::At)
        .order_by_desc(entity::Column::Id)
        .offset(page.offset())
        .limit(page.per_page())
        .all(db)
        .await?;
    let actor_ids: Vec<i64> = rows.iter().filter_map(|r| r.actor_id).collect();
    let names: std::collections::HashMap<i64, String> = if actor_ids.is_empty() {
        Default::default()
    } else {
        user::Entity::find()
            .filter(user::Column::Id.is_in(actor_ids))
            .all(db)
            .await?
            .into_iter()
            .map(|u| (u.id, u.username))
            .collect()
    };
    let items = rows
        .into_iter()
        .map(|r| AuditEntry {
            actor_name: r.actor_id.and_then(|id| names.get(&id).cloned()),
            detail: serde_json::from_str(&r.detail).unwrap_or(Value::Null),
            id: r.id,
            at: r.at,
            actor_id: r.actor_id,
            actor_kind: r.actor_kind,
            action: r.action,
            target_type: r.target_type,
            target_id: r.target_id,
        })
        .collect();
    Ok(crate::admin::Page::new(items, total, page))
}
