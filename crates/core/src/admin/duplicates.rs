//! Finding and merging duplicate accounts, and the email uniqueness that keeps them out afterwards (plan §3.4
//! "Preventing duplicate accounts", parts 4 and 5).
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait,
    IntoActiveModel, QueryFilter, QueryOrder, QuerySelect, TransactionTrait,
};
use serde::Serialize;
use serde_json::json;
use tabby_migration::SchemaManager;

use super::users::{UserSummary, load, summaries};
use crate::audit::{self, Actor};
use crate::entities::{config, social_auth, user};
use crate::roles::{grant, role};
use crate::{CoreError, CoreResult, util};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DuplicateReason {
    /// Same email after trimming and lower-casing.
    SameEmail { email: String },
    /// Same full name, both linked to the same provider: typically one person whose provider email changed.
    SameNameSameProvider { name: String, provider: String },
}

#[derive(Clone, Debug, Serialize)]
pub struct DuplicatePair {
    pub a: UserSummary,
    pub b: UserSummary,
    pub reasons: Vec<DuplicateReason>,
    /// A guess for the admin to confirm: more configs, then the more recent login, then the older account.
    pub suggested_survivor: i64,
}

pub(crate) fn normalize_email(email: &str) -> Option<String> {
    let e = email.trim().to_lowercase();
    (!e.is_empty()).then_some(e)
}

fn full_name(u: &user::Model) -> Option<String> {
    let n = format!("{} {}", u.first_name.trim(), u.last_name.trim()).trim().to_lowercase();
    (!n.is_empty()).then_some(n)
}

/// Candidate pairs, for an admin to review. Nothing here is certain enough to merge automatically.
pub async fn find_duplicates<C: ConnectionTrait>(db: &C) -> CoreResult<Vec<DuplicatePair>> {
    let users = user::Entity::find().order_by_asc(user::Column::Id).all(db).await?;
    let links: Vec<(i64, String)> = social_auth::Entity::find()
        .select_only()
        .column(social_auth::Column::UserId)
        .column(social_auth::Column::Provider)
        .into_tuple()
        .all(db)
        .await?;
    let mut by_user: HashMap<i64, BTreeSet<String>> = HashMap::new();
    for (id, p) in links {
        by_user.entry(id).or_default().insert(p);
    }

    let mut groups: BTreeMap<DuplicateReason, Vec<i64>> = BTreeMap::new();
    for u in &users {
        if let Some(email) = normalize_email(&u.email) {
            groups.entry(DuplicateReason::SameEmail { email }).or_default().push(u.id);
        }
        if let Some(name) = full_name(u) {
            for provider in by_user.get(&u.id).into_iter().flatten() {
                groups
                    .entry(DuplicateReason::SameNameSameProvider { name: name.clone(), provider: provider.clone() })
                    .or_default()
                    .push(u.id);
            }
        }
    }
    let mut pairs: BTreeMap<(i64, i64), Vec<DuplicateReason>> = BTreeMap::new();
    for (reason, ids) in groups {
        for (i, a) in ids.iter().enumerate() {
            for b in &ids[i + 1..] {
                pairs.entry((*a, *b)).or_default().push(reason.clone());
            }
        }
    }
    if pairs.is_empty() {
        return Ok(Vec::new());
    }

    let involved: HashSet<i64> = pairs.keys().flat_map(|(a, b)| [*a, *b]).collect();
    let involved: Vec<user::Model> = users.into_iter().filter(|u| involved.contains(&u.id)).collect();
    let summaries: HashMap<i64, UserSummary> = summaries(db, involved).await?.into_iter().map(|s| (s.id, s)).collect();
    Ok(pairs
        .into_iter()
        .map(|((a, b), reasons)| {
            let (a, b) = (summaries[&a].clone(), summaries[&b].clone());
            let suggested_survivor = suggest(&a, &b);
            DuplicatePair { a, b, reasons, suggested_survivor }
        })
        .collect())
}

fn suggest(a: &UserSummary, b: &UserSummary) -> i64 {
    let key = |u: &UserSummary| (u.configs, u.last_login, std::cmp::Reverse(u.id));
    if key(b) > key(a) { b.id } else { a.id }
}

#[derive(Clone, Debug, Serialize)]
pub struct MovedConfig {
    pub id: i64,
    pub name: String,
    /// Set when the survivor already had a config by that name.
    pub renamed_to: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MergeReport {
    pub dry_run: bool,
    pub loser: UserSummary,
    pub survivor: UserSummary,
    pub configs_moved: Vec<MovedConfig>,
    /// `(id, provider)` of each social link moved to the survivor.
    pub social_links_moved: Vec<(i32, String)>,
    /// Names of the roles the loser held by hand and the survivor now does; ones it already had are dropped.
    pub role_grants_moved: Vec<String>,
    pub survivor_active_config: Option<i64>,
    /// Shown so the admin can tell the loser's owner which desktop app stops syncing; never audited.
    pub loser_sync_token: String,
}

/// Moves the loser's configs and social links to the survivor and deletes the loser. The survivor keeps its own
/// sync token and flags: the loser's staff or pro flags are not carried over (the report shows them).
pub async fn merge_users(
    db: &DatabaseConnection,
    actor: &Actor,
    loser_id: i64,
    survivor_id: i64,
    dry_run: bool,
) -> CoreResult<MergeReport> {
    if loser_id == survivor_id {
        return Err(CoreError::field("survivor", "A user can't be merged into itself."));
    }
    if actor.id == Some(loser_id) {
        return Err(CoreError::field("user", "You can't merge your own account away."));
    }
    let txn = db.begin().await?;
    let loser = load(&txn, loser_id).await?;
    let survivor = load(&txn, survivor_id).await?;
    // No self exemption: merging into a staff account hands the loser's logins its access
    if [&loser, &survivor].iter().any(|u| u.is_staff || u.is_superuser) {
        actor.require_superuser()?;
    }
    let mut before = summaries(&txn, vec![loser.clone(), survivor.clone()]).await?;
    let survivor_before = before.pop().ok_or(CoreError::NotFound)?;
    let loser_before = before.pop().ok_or(CoreError::NotFound)?;

    let mut taken: HashSet<String> = config::Entity::find()
        .filter(config::Column::UserId.eq(survivor_id))
        .all(&txn)
        .await?
        .into_iter()
        .map(|c| c.name)
        .collect();
    let mut configs_moved = Vec::new();
    for c in config::Entity::find()
        .filter(config::Column::UserId.eq(loser_id))
        .order_by_asc(config::Column::Id)
        .all(&txn)
        .await?
    {
        let renamed_to = taken.contains(&c.name).then(|| unique_name(&c.name, &loser.username, &taken));
        let name = renamed_to.clone().unwrap_or_else(|| c.name.clone());
        taken.insert(name.clone());
        configs_moved.push(MovedConfig { id: c.id, name: c.name.clone(), renamed_to });
        let mut am = c.into_active_model();
        am.user_id = Set(survivor_id);
        am.name = Set(name);
        am.update(&txn).await?;
    }

    let links = social_auth::Entity::find()
        .filter(social_auth::Column::UserId.eq(loser_id))
        .order_by_asc(social_auth::Column::Id)
        .all(&txn)
        .await?;
    social_auth::Entity::update_many()
        .col_expr(social_auth::Column::UserId, Expr::value(survivor_id))
        .filter(social_auth::Column::UserId.eq(loser_id))
        .exec(&txn)
        .await?;
    let social_links_moved: Vec<(i32, String)> = links.into_iter().map(|l| (l.id, l.provider)).collect();

    let held: HashSet<i64> = grant::Entity::find()
        .filter(grant::Column::UserId.eq(survivor_id))
        .all(&txn)
        .await?
        .into_iter()
        .map(|g| g.role_id)
        .collect();
    let moving: Vec<i64> = grant::Entity::find()
        .filter(grant::Column::UserId.eq(loser_id))
        .all(&txn)
        .await?
        .into_iter()
        .map(|g| g.role_id)
        .filter(|r| !held.contains(r))
        .collect();
    if !moving.is_empty() {
        grant::Entity::update_many()
            .col_expr(grant::Column::UserId, Expr::value(survivor_id))
            .filter(grant::Column::UserId.eq(loser_id))
            .filter(grant::Column::RoleId.is_in(moving.clone()))
            .exec(&txn)
            .await?;
    }
    grant::Entity::delete_many().filter(grant::Column::UserId.eq(loser_id)).exec(&txn).await?;
    let role_grants_moved: Vec<String> = role::Entity::find()
        .filter(role::Column::Id.is_in(moving))
        .order_by_asc(role::Column::Name)
        .all(&txn)
        .await?
        .into_iter()
        .map(|r| r.name)
        .collect();

    let survivor_active_config =
        survivor.active_config_id.or(loser.active_config_id).or_else(|| configs_moved.first().map(|c| c.id));
    if survivor_active_config != survivor.active_config_id {
        let mut am = survivor.into_active_model();
        am.active_config_id = Set(survivor_active_config);
        am.modified_at = Set(util::now());
        am.update(&txn).await?;
    }
    user::Entity::update_many()
        .col_expr(user::Column::ActiveConfigId, Expr::value(Option::<i64>::None))
        .filter(user::Column::Id.eq(loser_id))
        .exec(&txn)
        .await?;
    user::Entity::delete_by_id(loser_id).exec(&txn).await?;
    crate::users::end_sessions(&txn, loser_id).await?;
    audit::record(
        &txn,
        actor,
        "user.merge",
        "user",
        Some(survivor_id.to_string()),
        json!({
            "loser_id": loser_id,
            "loser_username": loser.username,
            "configs_moved": configs_moved.len(),
            "configs_renamed": configs_moved.iter().filter(|c| c.renamed_to.is_some()).count(),
            "social_links_moved": social_links_moved.len(),
            "role_grants_moved": role_grants_moved,
        }),
    )
    .await?;

    let report = MergeReport {
        dry_run,
        loser: loser_before,
        survivor: survivor_before,
        configs_moved,
        social_links_moved,
        role_grants_moved,
        survivor_active_config,
        loser_sync_token: loser.config_sync_token,
    };
    // A dry run does all the work, so it fails exactly where the real merge would, then throws it away
    if dry_run {
        txn.rollback().await?;
    } else {
        txn.commit().await?;
    }
    Ok(report)
}

fn unique_name(name: &str, from: &str, taken: &HashSet<String>) -> String {
    let base: String = format!("{name} ({from})").chars().take(240).collect();
    let mut candidate = base.clone();
    let mut n = 2;
    while taken.contains(&candidate) {
        candidate = format!("{base} {n}");
        n += 1;
    }
    candidate
}

/// Index name; on MariaDB/MySQL it sits on the generated column [`EMAIL_COLUMN`].
pub const EMAIL_INDEX: &str = "tabby_user_email_lower_uniq";
const EMAIL_COLUMN: &str = "tabby_email_lower";

#[derive(Clone, Debug, Serialize)]
pub struct EmailCollision {
    pub email: String,
    pub user_ids: Vec<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct EmailIndexStatus {
    pub exists: bool,
    /// Emails that would break the index. Empty means it can be created.
    pub collisions: Vec<EmailCollision>,
}

pub async fn email_index_status(db: &DatabaseConnection) -> CoreResult<EmailIndexStatus> {
    let exists = SchemaManager::new(db).has_index("app_user", EMAIL_INDEX).await?;
    let rows: Vec<(i64, String)> = user::Entity::find()
        .select_only()
        .column(user::Column::Id)
        .column(user::Column::Email)
        .order_by_asc(user::Column::Id)
        .into_tuple()
        .all(db)
        .await?;
    let mut by_email: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for (id, email) in rows {
        // Trimmed as well as lower-cased: MariaDB's PAD SPACE collations treat trailing spaces as equal
        if let Some(e) = normalize_email(&email) {
            by_email.entry(e).or_default().push(id);
        }
    }
    let collisions = by_email
        .into_iter()
        .filter(|(_, ids)| ids.len() > 1)
        .map(|(email, user_ids)| EmailCollision { email, user_ids })
        .collect();
    Ok(EmailIndexStatus { exists, collisions })
}

/// Adds the unique index on `lower(email)` for non-empty emails (plan §3.4 part 4). An explicit admin step rather
/// than a migration, because it fails until existing duplicates are merged.
pub async fn create_email_index(db: &DatabaseConnection, actor: &Actor) -> CoreResult<()> {
    actor.require_superuser()?;
    let status = email_index_status(db).await?;
    if status.exists {
        return Ok(());
    }
    if !status.collisions.is_empty() {
        let list: Vec<String> = status.collisions.iter().map(|c| format!("{} {:?}", c.email, c.user_ids)).collect();
        return Err(CoreError::field("email", format!("Merge these duplicates first: {}", list.join(", "))));
    }
    let statements: Vec<String> = match db.get_database_backend() {
        // MariaDB has neither partial nor functional indexes; a NULL in a generated column stays out of uniqueness
        DbBackend::MySql => vec![format!(
            "ALTER TABLE app_user ADD COLUMN {EMAIL_COLUMN} varchar(254) GENERATED ALWAYS AS \
             (CASE WHEN email = '' THEN NULL ELSE lower(email) END) VIRTUAL, \
             ADD UNIQUE INDEX {EMAIL_INDEX} ({EMAIL_COLUMN})"
        )],
        _ => vec![format!("CREATE UNIQUE INDEX {EMAIL_INDEX} ON app_user (lower(email)) WHERE email <> ''")],
    };
    // MariaDB commits DDL implicitly, so the audit entry follows the change instead of sharing a transaction
    for s in statements {
        db.execute_unprepared(&s).await?;
    }
    audit::record(db, actor, "user.email_index", "schema", Some(EMAIL_INDEX.to_owned()), json!({})).await?;
    Ok(())
}
