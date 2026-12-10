use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sea_orm::sea_query::{Expr, Func};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, EntityTrait,
    ExprTrait, IntoActiveModel, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{Page, PageRequest};
use crate::audit::{self, Actor};
use crate::entities::{config, social_auth, user};
use crate::{CoreError, CoreResult, roles, util};

#[derive(Clone, Debug, Serialize)]
pub struct UserSummary {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub first_name: String,
    pub last_name: String,
    pub is_active: bool,
    pub is_staff: bool,
    pub is_superuser: bool,
    pub force_pro: bool,
    pub last_login: Option<DateTime<Utc>>,
    pub date_joined: DateTime<Utc>,
    pub configs: u64,
    /// Providers the user has linked, sorted.
    pub providers: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SocialLink {
    pub id: i32,
    pub provider: String,
    pub uid: String,
    pub created: DateTime<Utc>,
    pub modified: DateTime<Utc>,
}

/// A config's metadata. Content never leaves the service.
#[derive(Clone, Debug, Serialize)]
pub struct ConfigInfo {
    pub id: i64,
    pub name: String,
    pub size: u64,
    pub last_used_with_version: Option<String>,
    pub created_at: DateTime<Utc>,
    pub modified_at: DateTime<Utc>,
    pub active: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct UserDetail {
    #[serde(flatten)]
    pub summary: UserSummary,
    pub active_version: Option<String>,
    pub active_config_id: Option<i64>,
    pub custom_connection_gateway: Option<String>,
    pub has_custom_gateway_token: bool,
    pub created_at: DateTime<Utc>,
    pub modified_at: DateTime<Utc>,
    pub social: Vec<SocialLink>,
    pub configs: Vec<ConfigInfo>,
    /// Effective roles, default first, each with the rule or grant that gives it.
    pub roles: Vec<roles::EffectiveRole>,
    /// The most generous limit of `roles`; `None` is unlimited.
    pub connection_limit: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct UserFilter {
    /// Case-insensitive substring of username, email, first or last name.
    pub q: Option<String>,
    pub staff_only: bool,
    pub inactive_only: bool,
}

/// Fields the admin may change. `None` leaves a field alone; `Some(None)` clears a nullable one.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct UserPatch {
    pub is_active: Option<bool>,
    pub is_staff: Option<bool>,
    pub is_superuser: Option<bool>,
    pub force_pro: Option<bool>,
    #[serde(default, with = "double_option")]
    pub custom_connection_gateway: Option<Option<String>>,
    #[serde(default, with = "double_option")]
    pub custom_connection_gateway_token: Option<Option<String>>,
}

/// Tells a missing field (leave alone) from an explicit `null` (clear).
mod double_option {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
        Option::<String>::deserialize(d).map(Some)
    }
}

pub(super) async fn summaries<C: ConnectionTrait>(db: &C, users: Vec<user::Model>) -> CoreResult<Vec<UserSummary>> {
    let ids: Vec<i64> = users.iter().map(|u| u.id).collect();
    let mut counts: HashMap<i64, u64> = HashMap::new();
    let mut providers: HashMap<i64, Vec<String>> = HashMap::new();
    if !ids.is_empty() {
        let rows: Vec<(i64, i64)> = config::Entity::find()
            .select_only()
            .column(config::Column::UserId)
            .column_as(Expr::from(Func::count(Expr::col(config::Column::Id))), "n")
            .filter(config::Column::UserId.is_in(ids.clone()))
            .group_by(config::Column::UserId)
            .into_tuple()
            .all(db)
            .await?;
        counts.extend(rows.into_iter().map(|(id, n)| (id, u64::try_from(n).unwrap_or(0))));
        let rows: Vec<(i64, String)> = social_auth::Entity::find()
            .select_only()
            .column(social_auth::Column::UserId)
            .column(social_auth::Column::Provider)
            .filter(social_auth::Column::UserId.is_in(ids))
            .into_tuple()
            .all(db)
            .await?;
        for (id, p) in rows {
            providers.entry(id).or_default().push(p);
        }
    }
    Ok(users
        .into_iter()
        .map(|u| {
            let mut p = providers.remove(&u.id).unwrap_or_default();
            p.sort();
            p.dedup();
            UserSummary {
                configs: counts.get(&u.id).copied().unwrap_or(0),
                providers: p,
                id: u.id,
                username: u.username,
                email: u.email,
                first_name: u.first_name,
                last_name: u.last_name,
                is_active: u.is_active,
                is_staff: u.is_staff,
                is_superuser: u.is_superuser,
                force_pro: u.force_pro,
                last_login: u.last_login,
                date_joined: u.date_joined,
            }
        })
        .collect())
}

pub async fn list_users<C: ConnectionTrait>(
    db: &C,
    filter: &UserFilter,
    page: PageRequest,
) -> CoreResult<Page<UserSummary>> {
    let mut q = user::Entity::find();
    if let Some(text) = filter.q.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        let pattern = format!("%{}%", text.to_lowercase());
        let mut any = Condition::any();
        for col in [user::Column::Username, user::Column::Email, user::Column::FirstName, user::Column::LastName] {
            any = any.add(Expr::expr(Func::lower(Expr::col(col))).like(pattern.as_str()));
        }
        q = q.filter(any);
    }
    if filter.staff_only {
        q = q.filter(user::Column::IsStaff.eq(true));
    }
    if filter.inactive_only {
        q = q.filter(user::Column::IsActive.eq(false));
    }
    let total = q.clone().count(db).await?;
    let users = q.order_by_asc(user::Column::Id).offset(page.offset()).limit(page.per_page()).all(db).await?;
    Ok(Page::new(summaries(db, users).await?, total, page))
}

/// Resolves a CLI argument: an exact username first, then a numeric id.
pub async fn find_user<C: ConnectionTrait>(db: &C, key: &str) -> CoreResult<user::Model> {
    if let Some(u) = user::Entity::find().filter(user::Column::Username.eq(key)).one(db).await? {
        return Ok(u);
    }
    match key.parse::<i64>() {
        Ok(id) => load(db, id).await,
        Err(_) => Err(CoreError::NotFound),
    }
}

pub(super) async fn load<C: ConnectionTrait>(db: &C, id: i64) -> CoreResult<user::Model> {
    user::Entity::find_by_id(id).one(db).await?.ok_or(CoreError::NotFound)
}

pub async fn get_user<C: ConnectionTrait>(db: &C, id: i64) -> CoreResult<UserDetail> {
    let u = load(db, id).await?;
    let social = list_social(db, id).await?;
    let configs = list_configs(db, id).await?;
    let summary = summaries(db, vec![u.clone()]).await?.remove(0);
    let resolution = roles::resolve(db, Some(&u)).await?;
    Ok(UserDetail {
        summary,
        active_version: u.active_version,
        active_config_id: u.active_config_id,
        custom_connection_gateway: u.custom_connection_gateway,
        has_custom_gateway_token: u.custom_connection_gateway_token.is_some_and(|t| !t.is_empty()),
        created_at: u.created_at,
        modified_at: u.modified_at,
        social,
        configs,
        roles: resolution.roles,
        connection_limit: resolution.connection_limit,
    })
}

pub async fn list_social<C: ConnectionTrait>(db: &C, user_id: i64) -> CoreResult<Vec<SocialLink>> {
    Ok(social_auth::Entity::find()
        .filter(social_auth::Column::UserId.eq(user_id))
        .order_by_asc(social_auth::Column::Id)
        .all(db)
        .await?
        .into_iter()
        .map(|s| SocialLink { id: s.id, provider: s.provider, uid: s.uid, created: s.created, modified: s.modified })
        .collect())
}

pub async fn list_configs<C: ConnectionTrait>(db: &C, user_id: i64) -> CoreResult<Vec<ConfigInfo>> {
    let active = load(db, user_id).await?.active_config_id;
    Ok(config::Entity::find()
        .filter(config::Column::UserId.eq(user_id))
        .order_by_asc(config::Column::Id)
        .all(db)
        .await?
        .into_iter()
        .map(|c| ConfigInfo {
            active: active == Some(c.id),
            size: c.content.len() as u64,
            id: c.id,
            name: c.name,
            last_used_with_version: c.last_used_with_version,
            created_at: c.created_at,
            modified_at: c.modified_at,
        })
        .collect())
}

fn check_text(field: &str, value: &Option<String>) -> CoreResult<()> {
    match value {
        Some(v) if v.trim().is_empty() => Err(CoreError::field(field, "May not be blank; clear it instead.")),
        Some(v) if v.chars().count() > 255 => {
            Err(CoreError::field(field, "Ensure this field has no more than 255 characters."))
        }
        _ => Ok(()),
    }
}

/// Staff and superuser accounts can only be changed by a superuser, so plain staff can't act on each other.
/// Their own account is theirs to manage; the self-demotion and self-delete checks still apply.
pub(super) fn guard_target(actor: &Actor, target: &user::Model) -> CoreResult<()> {
    let privileged = target.is_staff || target.is_superuser;
    if privileged && actor.id != Some(target.id) { actor.require_superuser() } else { Ok(()) }
}

pub async fn update_user(db: &DatabaseConnection, actor: &Actor, id: i64, patch: UserPatch) -> CoreResult<UserSummary> {
    check_text("custom_connection_gateway", patch.custom_connection_gateway.as_ref().unwrap_or(&None))?;
    check_text("custom_connection_gateway_token", patch.custom_connection_gateway_token.as_ref().unwrap_or(&None))?;
    let txn = db.begin().await?;
    let u = load(&txn, id).await?;
    guard_target(actor, &u)?;

    let mut staff = patch.is_staff;
    let mut superuser = patch.is_superuser;
    // A superuser outside staff can't reach the admin zone, so the two move together
    if superuser == Some(true) {
        staff = Some(true);
    }
    if staff == Some(false) {
        superuser = Some(false);
    }
    if (staff.is_some_and(|s| s != u.is_staff)) || (superuser.is_some_and(|s| s != u.is_superuser)) {
        actor.require_superuser()?;
    }
    if actor.id == Some(id) && (patch.is_active == Some(false) || staff == Some(false) || superuser == Some(false)) {
        return Err(CoreError::field("user", "You can't disable or demote your own account."));
    }

    let mut detail = Map::new();
    let mut am = u.clone().into_active_model();
    let mut flag = |name: &str, old: bool, new: Option<bool>| -> Option<bool> {
        let new = new.filter(|n| *n != old)?;
        detail.insert(name.to_owned(), json!({"old": old, "new": new}));
        Some(new)
    };
    if let Some(v) = flag("is_active", u.is_active, patch.is_active) {
        am.is_active = Set(v);
    }
    if let Some(v) = flag("is_staff", u.is_staff, staff) {
        am.is_staff = Set(v);
    }
    if let Some(v) = flag("is_superuser", u.is_superuser, superuser) {
        am.is_superuser = Set(v);
    }
    if let Some(v) = flag("force_pro", u.force_pro, patch.force_pro) {
        am.force_pro = Set(v);
    }
    // Gateway values are recorded only as set or cleared: the URL may embed credentials
    if let Some(v) = patch.custom_connection_gateway.filter(|v| *v != u.custom_connection_gateway) {
        detail.insert("custom_connection_gateway".into(), json!(if v.is_some() { "set" } else { "cleared" }));
        am.custom_connection_gateway = Set(v);
    }
    if let Some(v) = patch.custom_connection_gateway_token.filter(|v| *v != u.custom_connection_gateway_token) {
        detail.insert("custom_connection_gateway_token".into(), json!(if v.is_some() { "set" } else { "cleared" }));
        am.custom_connection_gateway_token = Set(v);
    }
    let updated = if detail.is_empty() {
        u
    } else {
        am.modified_at = Set(util::now());
        let updated = am.update(&txn).await?;
        // A disabled account is refused at every request anyway; this drops the rows with it
        if !updated.is_active && u.is_active {
            crate::users::end_sessions(&txn, id).await?;
        }
        audit::record(&txn, actor, "user.update", "user", Some(id.to_string()), Value::Object(detail)).await?;
        updated
    };
    let summary = summaries(&txn, vec![updated]).await?.remove(0);
    txn.commit().await?;
    Ok(summary)
}

/// Returns the new token for the caller to hand over. Old desktop apps stop syncing until they get it.
pub async fn regenerate_token(db: &DatabaseConnection, actor: &Actor, id: i64) -> CoreResult<String> {
    let txn = db.begin().await?;
    let u = load(&txn, id).await?;
    guard_target(actor, &u)?;
    let token = crate::users::regenerate_sync_token(&txn, u).await?.config_sync_token;
    audit::record(&txn, actor, "user.regenerate_token", "user", Some(id.to_string()), json!({})).await?;
    txn.commit().await?;
    Ok(token)
}

/// Removes everything a user owns. Callers should have confirmed it: nothing here can be undone.
pub async fn delete_user(db: &DatabaseConnection, actor: &Actor, id: i64) -> CoreResult<()> {
    let txn = db.begin().await?;
    let u = load(&txn, id).await?;
    guard_target(actor, &u)?;
    if actor.id == Some(id) {
        return Err(CoreError::field("user", "You can't delete your own account."));
    }
    let grants =
        roles::grant::Entity::delete_many().filter(roles::grant::Column::UserId.eq(id)).exec(&txn).await?.rows_affected;
    // Break the user -> active config -> user cycle first; MariaDB checks foreign keys per statement
    user::Entity::update_many()
        .col_expr(user::Column::ActiveConfigId, Expr::value(Option::<i64>::None))
        .filter(user::Column::Id.eq(id))
        .exec(&txn)
        .await?;
    let configs = config::Entity::delete_many().filter(config::Column::UserId.eq(id)).exec(&txn).await?.rows_affected;
    let social =
        social_auth::Entity::delete_many().filter(social_auth::Column::UserId.eq(id)).exec(&txn).await?.rows_affected;
    user::Entity::delete_by_id(id).exec(&txn).await?;
    crate::users::end_sessions(&txn, id).await?;
    audit::record(
        &txn,
        actor,
        "user.delete",
        "user",
        Some(id.to_string()),
        json!({"username": u.username, "configs": configs, "social_links": social, "role_grants": grants}),
    )
    .await?;
    txn.commit().await?;
    Ok(())
}

/// Refuses to remove the last link: without one the user has no way to log in.
pub async fn unlink_social(db: &DatabaseConnection, actor: &Actor, user_id: i64, social_id: i32) -> CoreResult<()> {
    let txn = db.begin().await?;
    let u = load(&txn, user_id).await?;
    guard_target(actor, &u)?;
    let link = social_auth::Entity::find_by_id(social_id)
        .filter(social_auth::Column::UserId.eq(user_id))
        .one(&txn)
        .await?
        .ok_or(CoreError::NotFound)?;
    let count = social_auth::Entity::find().filter(social_auth::Column::UserId.eq(user_id)).count(&txn).await?;
    if count <= 1 {
        return Err(CoreError::field("social", "This is the user's last way to log in."));
    }
    social_auth::Entity::delete_by_id(social_id).exec(&txn).await?;
    audit::record(
        &txn,
        actor,
        "user.unlink_social",
        "user",
        Some(user_id.to_string()),
        json!({"social_id": social_id, "provider": link.provider}),
    )
    .await?;
    txn.commit().await?;
    Ok(())
}

pub async fn delete_config(db: &DatabaseConnection, actor: &Actor, config_id: i64) -> CoreResult<()> {
    let txn = db.begin().await?;
    let c = config::Entity::find_by_id(config_id).one(&txn).await?.ok_or(CoreError::NotFound)?;
    let owner = load(&txn, c.user_id).await?;
    guard_target(actor, &owner)?;
    user::Entity::update_many()
        .col_expr(user::Column::ActiveConfigId, Expr::value(Option::<i64>::None))
        .filter(user::Column::ActiveConfigId.eq(config_id))
        .exec(&txn)
        .await?;
    config::Entity::delete_by_id(config_id).exec(&txn).await?;
    audit::record(
        &txn,
        actor,
        "config.delete",
        "config",
        Some(config_id.to_string()),
        json!({"user_id": c.user_id, "name": c.name}),
    )
    .await?;
    txn.commit().await?;
    Ok(())
}
