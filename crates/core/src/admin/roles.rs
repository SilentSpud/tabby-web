//! Roles in the admin zone and CLI (plan §3.9): `core::roles` changes, each audited in its own transaction.
//! Defining roles and rules needs a superuser; granting and revoking is open to staff, like `force_pro` was.
use sea_orm::{ConnectionTrait, DatabaseConnection, EntityTrait, TransactionTrait};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::users::{UserSummary, guard_target, load, summaries};
use crate::audit::{self, Actor, ActorKind};
use crate::roles::{self, Resolution, RoleFields, RoleInfo, Rule, RuleKind, role};
use crate::sponsors::Sponsors;
use crate::{CoreError, CoreResult};

/// A user's effective roles and what would raise their limit.
#[derive(Clone, Debug, Serialize)]
pub struct UserRoles {
    #[serde(flatten)]
    pub resolution: Resolution,
    pub upgrade_options: Vec<role::Model>,
}

fn role_detail(r: &role::Model) -> Value {
    json!({"name": r.name, "max_connections": r.max_connections, "is_default": r.is_default})
}

fn rule_detail(rule: &Rule) -> Value {
    json!({"role_id": rule.role_id, "rule": rule.kind})
}

/// The label stored in `tabby_user_role.granted_by`.
async fn grantor<C: ConnectionTrait>(db: &C, actor: &Actor) -> CoreResult<String> {
    match (actor.kind, actor.id) {
        (ActorKind::Web, Some(id)) => Ok(load(db, id).await?.username),
        _ => Ok(actor.kind.as_str().to_owned()),
    }
}

pub async fn list_roles<C: ConnectionTrait>(db: &C) -> CoreResult<Vec<RoleInfo>> {
    roles::list(db).await
}

pub async fn add_role(db: &DatabaseConnection, actor: &Actor, fields: RoleFields) -> CoreResult<role::Model> {
    actor.require_superuser()?;
    let txn = db.begin().await?;
    let r = roles::create(&txn, fields).await?;
    audit::record(&txn, actor, "role.add", "role", Some(r.id.to_string()), role_detail(&r)).await?;
    txn.commit().await?;
    Ok(r)
}

/// Replaces every field; audits the ones that changed.
pub async fn edit_role(db: &DatabaseConnection, actor: &Actor, id: i64, fields: RoleFields) -> CoreResult<role::Model> {
    actor.require_superuser()?;
    let txn = db.begin().await?;
    let old = role::Entity::find_by_id(id).one(&txn).await?.ok_or(CoreError::NotFound)?;
    let new = roles::update(&txn, id, fields).await?;
    let mut detail = Map::new();
    let pairs = [
        ("name", json!(old.name), json!(new.name)),
        ("description", json!(old.description), json!(new.description)),
        ("max_connections", json!(old.max_connections), json!(new.max_connections)),
        ("upgrade_text", json!(old.upgrade_text), json!(new.upgrade_text)),
        ("upgrade_url", json!(old.upgrade_url), json!(new.upgrade_url)),
        ("is_default", json!(old.is_default), json!(new.is_default)),
    ];
    for (field, before, after) in pairs {
        if before != after {
            detail.insert(field.into(), json!({"old": before, "new": after}));
        }
    }
    if !detail.is_empty() {
        audit::record(&txn, actor, "role.edit", "role", Some(id.to_string()), Value::Object(detail)).await?;
    }
    txn.commit().await?;
    Ok(new)
}

/// Deletes the role with its rules and grants. The default role can't go.
pub async fn remove_role(db: &DatabaseConnection, actor: &Actor, id: i64) -> CoreResult<role::Model> {
    actor.require_superuser()?;
    let txn = db.begin().await?;
    let r = roles::remove(&txn, id).await?;
    audit::record(&txn, actor, "role.remove", "role", Some(id.to_string()), role_detail(&r)).await?;
    txn.commit().await?;
    Ok(r)
}

pub async fn add_role_rule(db: &DatabaseConnection, actor: &Actor, role_id: i64, kind: RuleKind) -> CoreResult<Rule> {
    actor.require_superuser()?;
    let txn = db.begin().await?;
    let rule = roles::add_rule(&txn, role_id, kind).await?;
    audit::record(&txn, actor, "role.rule_add", "role_rule", Some(rule.id.to_string()), rule_detail(&rule)).await?;
    txn.commit().await?;
    Ok(rule)
}

pub async fn remove_role_rule(db: &DatabaseConnection, actor: &Actor, rule_id: i64) -> CoreResult<Rule> {
    actor.require_superuser()?;
    let txn = db.begin().await?;
    let rule = roles::remove_rule(&txn, rule_id).await?;
    audit::record(&txn, actor, "role.rule_remove", "role_rule", Some(rule_id.to_string()), rule_detail(&rule)).await?;
    txn.commit().await?;
    Ok(rule)
}

/// False, and no audit entry, when the user already had that grant.
pub async fn grant_role(db: &DatabaseConnection, actor: &Actor, user_id: i64, role_id: i64) -> CoreResult<bool> {
    let txn = db.begin().await?;
    let u = load(&txn, user_id).await?;
    guard_target(actor, &u)?;
    let r = role::Entity::find_by_id(role_id).one(&txn).await?.ok_or(CoreError::NotFound)?;
    let by = grantor(&txn, actor).await?;
    let granted = roles::grant(&txn, user_id, role_id, &by).await?;
    if granted {
        let detail = json!({"username": u.username, "role_id": role_id, "role": r.name});
        audit::record(&txn, actor, "role.grant", "user", Some(user_id.to_string()), detail).await?;
    }
    txn.commit().await?;
    Ok(granted)
}

/// False, and no audit entry, when there was no manual grant. Roles from rules can't be revoked.
pub async fn revoke_role(db: &DatabaseConnection, actor: &Actor, user_id: i64, role_id: i64) -> CoreResult<bool> {
    let txn = db.begin().await?;
    let u = load(&txn, user_id).await?;
    guard_target(actor, &u)?;
    let r = role::Entity::find_by_id(role_id).one(&txn).await?.ok_or(CoreError::NotFound)?;
    let revoked = roles::revoke(&txn, user_id, role_id).await?;
    if revoked {
        let detail = json!({"username": u.username, "role_id": role_id, "role": r.name});
        audit::record(&txn, actor, "role.revoke", "user", Some(user_id.to_string()), detail).await?;
    }
    txn.commit().await?;
    Ok(revoked)
}

/// Effective roles with the reason for each, the limit, and the roles that would raise it.
pub async fn user_roles<C: ConnectionTrait>(db: &C, user_id: i64) -> CoreResult<UserRoles> {
    user_roles_with(db, Sponsors::shared(), user_id).await
}

pub async fn user_roles_with<C: ConnectionTrait>(db: &C, sponsors: &Sponsors, user_id: i64) -> CoreResult<UserRoles> {
    let u = load(db, user_id).await?;
    let resolution = roles::resolve_with(db, sponsors, Some(&u)).await?;
    let upgrade_options = roles::upgrade_options(db, &resolution).await?;
    Ok(UserRoles { resolution, upgrade_options })
}

/// Active users a rule would match, before saving it.
pub async fn preview_rule<C: ConnectionTrait>(db: &C, kind: &RuleKind) -> CoreResult<Vec<UserSummary>> {
    let users = roles::preview(db, Sponsors::shared(), kind).await?;
    summaries(db, users).await
}
