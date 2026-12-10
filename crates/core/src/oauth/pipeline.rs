//! social_core's pipeline with the duplicate-account rules (§3.4 parts 1–3), in one transaction.
use sea_orm::sea_query::{Expr, ExprTrait, Func};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection, DbErr, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, SqlErr, TransactionTrait,
};
use serde_json::Value;

use super::{Backend, Identity, LoginError};
use crate::entities::{social_auth, user};
use crate::util;
use crate::{CoreError, CoreResult};

const USERNAME_MAX: usize = 150;
const NAME_MAX: usize = 150;
const UUID_LEN: usize = 16;

/// Finds or creates the user for `id` and links the account. `current` is the logged-in user, if any, who gets
/// the account linked instead ("Connect a GitHub account").
pub async fn complete(db: &DatabaseConnection, id: &Identity, current: Option<i64>) -> Result<user::Model, LoginError> {
    // A concurrent first login can insert the same (provider, uid); social_core re-ran the lookup, so do we
    for attempt in 0..2 {
        let txn = db.begin().await?;
        match run(&txn, id, current).await {
            Ok(user) => {
                txn.commit().await?;
                return Ok(user);
            }
            Err(LoginError::Db(e))
                if attempt == 0 && matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) =>
            {
                txn.rollback().await?;
            }
            Err(e) => {
                txn.rollback().await?;
                return Err(e);
            }
        }
    }
    unreachable!("the second attempt returns")
}

async fn find<C: ConnectionTrait>(db: &C, backend: Backend, uid: &str) -> Result<Option<social_auth::Model>, DbErr> {
    social_auth::Entity::find()
        .filter(social_auth::Column::Provider.eq(backend.name()))
        .filter(social_auth::Column::Uid.eq(uid))
        .one(db)
        .await
}

async fn run<C: ConnectionTrait>(db: &C, id: &Identity, current: Option<i64>) -> Result<user::Model, LoginError> {
    let now = util::now();
    let mut row = find(db, id.backend, &id.uid).await?;
    if row.is_none()
        && let Some(legacy) = id.legacy_uid.as_deref().filter(|l| *l != id.uid)
        && let Some(old) = find(db, id.backend, legacy).await?
    {
        // §3.4 part 2: move the row to the canonical id on its first login after cutover
        let mut active: social_auth::ActiveModel = old.into();
        active.uid = Set(id.uid.clone());
        row = Some(active.update(db).await?);
    }
    let (row, mut account) = match row {
        Some(row) => {
            if current.is_some_and(|c| c != row.user_id) {
                return Err(LoginError::AlreadyAssociated);
            }
            let account = user::Entity::find_by_id(row.user_id).one(db).await?.ok_or(LoginError::Inactive)?;
            (row, account)
        }
        None => {
            let account = match current {
                Some(c) => user::Entity::find_by_id(c).one(db).await?.ok_or(LoginError::Inactive)?,
                None => match by_verified_email(db, id).await? {
                    Some(u) => u,
                    None => create_user(db, id).await?,
                },
            };
            let row = social_auth::ActiveModel {
                provider: Set(id.backend.name().to_owned()),
                uid: Set(id.uid.clone()),
                extra_data: Set("{}".into()),
                user_id: Set(account.id),
                created: Set(now),
                modified: Set(now),
                ..Default::default()
            }
            .insert(db)
            .await?;
            (row, account)
        }
    };
    if !account.is_active {
        return Err(LoginError::Inactive);
    }

    let mut active: social_auth::ActiveModel = row.into();
    active.extra_data = Set(Value::Object(id.extra_data.clone()).to_string());
    active.modified = Set(now);
    active.update(db).await?;

    // `user_details`: only the names; username and email are protected
    let first: String = id.first_name.chars().take(NAME_MAX).collect();
    let last: String = id.last_name.chars().take(NAME_MAX).collect();
    let mut changed: user::ActiveModel = account.clone().into();
    let mut dirty = false;
    if !first.is_empty() && first != account.first_name {
        changed.first_name = Set(first);
        dirty = true;
    }
    if !last.is_empty() && last != account.last_name {
        changed.last_name = Set(last);
        dirty = true;
    }
    if current.is_none() {
        // Django's update_last_login
        changed.last_login = Set(Some(now));
        dirty = true;
    }
    if dirty {
        account = changed.update(db).await?;
    }
    Ok(account)
}

/// §3.4 part 3 (B10): only an address the provider says is verified, and only when exactly one user has it.
async fn by_verified_email<C: ConnectionTrait>(db: &C, id: &Identity) -> Result<Option<user::Model>, LoginError> {
    let Some(email) = id.verified_email.as_deref().map(|e| e.trim().to_lowercase()).filter(|e| !e.is_empty()) else {
        return Ok(None);
    };
    let trimmed_lower = Func::lower(Func::cust("TRIM").arg(Expr::col(user::Column::Email)));
    let mut matches = user::Entity::find().filter(Expr::expr(trimmed_lower).eq(email)).limit(2).all(db).await?;
    match matches.len() {
        0 => Ok(None),
        1 => Ok(matches.pop()),
        _ => Err(LoginError::AmbiguousEmail),
    }
}

/// social_core's `clean_username`: ASCII only, then `[\w.@+-]`.
fn clean_username(raw: &str) -> String {
    raw.chars().filter(|c| c.is_ascii_alphanumeric() || "_.@+-".contains(*c)).take(USERNAME_MAX).collect()
}

async fn username_taken<C: ConnectionTrait>(db: &C, name: &str) -> Result<bool, DbErr> {
    Ok(user::Entity::find().filter(user::Column::Username.eq(name)).one(db).await?.is_some())
}

/// `get_username`: the provider's name, cleaned; while empty or taken, its first 134 characters plus 16 hex.
async fn new_username<C: ConnectionTrait>(db: &C, wanted: &str) -> Result<String, DbErr> {
    let base = if wanted.is_empty() { hex::encode(rand::random::<[u8; 16]>()) } else { wanted.to_owned() };
    let short: String = base.chars().take(USERNAME_MAX - UUID_LEN).collect();
    let mut name = clean_username(&base);
    while name.is_empty() || username_taken(db, &name).await? {
        let suffix = hex::encode(rand::random::<[u8; 8]>());
        name = clean_username(&format!("{short}{suffix}"));
    }
    Ok(name)
}

async fn create_user<C: ConnectionTrait>(db: &C, id: &Identity) -> Result<user::Model, LoginError> {
    let now = util::now();
    let username = new_username(db, &id.username).await?;
    user::ActiveModel {
        password: Set(util::unusable_password()),
        last_login: Set(None),
        is_superuser: Set(false),
        username: Set(username),
        first_name: Set(String::new()),
        last_name: Set(String::new()),
        // Only a verified address: association trusts app_user.email, so an unverified one must never land there
        email: Set(id.verified_email.clone().unwrap_or_default()),
        is_staff: Set(false),
        is_active: Set(true),
        date_joined: Set(now),
        active_version: Set(None),
        custom_connection_gateway: Set(None),
        custom_connection_gateway_token: Set(None),
        created_at: Set(now),
        modified_at: Set(now),
        active_config_id: Set(None),
        // Nobody sees this one: the user generates the token they'll use in Settings
        config_sync_token: Set(util::hash_sync_token(&util::new_sync_token())),
        force_pro: Set(false),
        ..Default::default()
    }
    .insert(db)
    .await
    .map_err(LoginError::from)
}

/// One GitHub account linked to a user.
#[derive(Clone)]
pub struct GithubLink {
    pub uid: String,
    pub login: Option<String>,
    pub access_token: Option<String>,
}

impl std::fmt::Debug for GithubLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubLink")
            .field("uid", &self.uid)
            .field("login", &self.login)
            .field("access_token", &self.access_token.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// The user's GitHub links, oldest first: `github_username` comes from the first, the sponsor check reads all
/// of them (B15).
pub async fn github_links<C: ConnectionTrait>(db: &C, user_id: i64) -> CoreResult<Vec<GithubLink>> {
    let rows = social_auth::Entity::find()
        .filter(social_auth::Column::Provider.eq(Backend::Github.name()))
        .filter(social_auth::Column::UserId.eq(user_id))
        .order_by_asc(social_auth::Column::Created)
        .order_by_asc(social_auth::Column::Id)
        .all(db)
        .await
        .map_err(CoreError::from)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let extra = r.extra();
            let text = |k: &str| extra.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_owned);
            GithubLink { login: text("login"), access_token: text("access_token"), uid: r.uid }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames() {
        assert_eq!(clean_username("John Doe"), "JohnDoe");
        assert_eq!(clean_username("jörg.o'neil+x@y-z"), "jrg.oneil+x@y-z");
        assert_eq!(clean_username("日本"), "");
        assert_eq!(clean_username(&"a".repeat(200)).len(), 150);
    }
}
