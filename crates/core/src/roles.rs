//! Roles and connection limits (plan §3.9).
use std::collections::BTreeMap;

use sea_orm::ActiveValue::Set;
use sea_orm::sea_query::{Expr, Func};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, QuerySelect, TransactionSession, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::Settings;
use crate::entities::{social_auth, user};
use crate::sponsors::{self, Sponsors};
use crate::{CoreError, CoreResult, util};

pub mod role {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel, serde::Serialize)]
    #[sea_orm(table_name = "tabby_role")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        #[sea_orm(unique)]
        pub name: String,
        #[sea_orm(column_type = "Text")]
        pub description: String,
        /// `None` is unlimited.
        pub max_connections: Option<i32>,
        #[sea_orm(column_type = "Text")]
        pub upgrade_text: String,
        pub upgrade_url: String,
        pub is_default: bool,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub mod rule {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "tabby_role_rule")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        pub role_id: i64,
        pub kind: String,
        #[sea_orm(column_type = "Text")]
        pub params: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub mod grant {
    use chrono::{DateTime, Utc};
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "tabby_user_role")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub user_id: i64,
        #[sea_orm(primary_key, auto_increment = false)]
        pub role_id: i64,
        pub granted_by: String,
        pub granted_at: DateTime<Utc>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// How a user gets a role without a manual grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuleKind {
    /// A recurring sponsorship of one of `accounts` at `min_monthly_usd` or more, judged per sponsorship (B7).
    GithubSponsor {
        accounts: Vec<String>,
        min_monthly_usd: u32,
    },
    /// `group` in the `groups` the login stored in `extra_data` for `provider`.
    OidcGroup {
        provider: String,
        group: String,
    },
    Staff,
    LoggedIn,
}

impl RuleKind {
    pub fn name(&self) -> &'static str {
        match self {
            RuleKind::GithubSponsor { .. } => "github_sponsor",
            RuleKind::OidcGroup { .. } => "oidc_group",
            RuleKind::Staff => "staff",
            RuleKind::LoggedIn => "logged_in",
        }
    }

    /// One line for the CLI and the admin zone.
    pub fn describe(&self) -> String {
        match self {
            RuleKind::GithubSponsor { accounts, min_monthly_usd } => {
                format!("GitHub sponsor of {} at ${min_monthly_usd}/month or more", accounts.join(" or "))
            }
            RuleKind::OidcGroup { provider, group } => format!("member of {group} at {provider}"),
            RuleKind::Staff => "staff".to_owned(),
            RuleKind::LoggedIn => "signed in".to_owned(),
        }
    }

    fn params(&self) -> String {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(o) = v.as_object_mut() {
            o.remove("kind");
        }
        v.to_string()
    }

    fn from_row(kind: &str, params: &str) -> CoreResult<Self> {
        let mut v: Value = serde_json::from_str(params).unwrap_or_else(|_| Value::Object(Default::default()));
        if let Some(o) = v.as_object_mut() {
            o.insert("kind".into(), Value::String(kind.to_owned()));
        }
        serde_json::from_value(v).map_err(|e| CoreError::Other(anyhow::anyhow!("rule of kind {kind:?}: {e}")))
    }

    /// Lowercases and trims accounts, and refuses rules that could never match.
    pub fn normalized(self) -> CoreResult<Self> {
        match self {
            RuleKind::GithubSponsor { accounts, min_monthly_usd } => {
                let accounts: Vec<String> =
                    accounts.iter().map(|a| a.trim().to_ascii_lowercase()).filter(|a| !a.is_empty()).collect();
                if accounts.is_empty() {
                    return Err(CoreError::field("accounts", "Name at least one GitHub account."));
                }
                Ok(RuleKind::GithubSponsor { accounts, min_monthly_usd })
            }
            RuleKind::OidcGroup { provider, group } => {
                let (provider, group) = (provider.trim().to_owned(), group.trim().to_owned());
                if provider.is_empty() {
                    return Err(CoreError::field("provider", "This field may not be blank."));
                }
                if group.is_empty() {
                    return Err(CoreError::field("group", "This field may not be blank."));
                }
                Ok(RuleKind::OidcGroup { provider, group })
            }
            other => Ok(other),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Rule {
    pub id: i64,
    pub role_id: i64,
    pub kind: RuleKind,
}

#[derive(Clone, Debug, Serialize)]
pub struct RoleInfo {
    pub role: role::Model,
    pub rules: Vec<Rule>,
    pub grants: u64,
}

/// Fields for creating or replacing a role.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RoleFields {
    pub name: String,
    pub description: String,
    pub max_connections: Option<u32>,
    pub upgrade_text: String,
    pub upgrade_url: String,
    pub is_default: bool,
}

/// Why a user holds a role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum Reason {
    Default,
    Rule(Rule),
    Grant { granted_by: String },
}

#[derive(Clone, Debug, Serialize)]
pub struct EffectiveRole {
    pub role: role::Model,
    pub reasons: Vec<Reason>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Resolution {
    /// Default role first, then by name.
    pub roles: Vec<EffectiveRole>,
    /// The most generous limit of `roles`; `None` is unlimited, as is having no roles configured at all.
    pub connection_limit: Option<u32>,
    /// Whether any `github_sponsor` rule matched.
    pub is_sponsor: bool,
}

impl Resolution {
    /// Whether one more connection may open while `open` are.
    pub fn allows_another(&self, open: u32) -> bool {
        self.connection_limit.is_none_or(|limit| open < limit)
    }
}

/// Any unlimited role wins, else the highest limit.
pub fn most_generous(limits: impl IntoIterator<Item = Option<u32>>) -> Option<u32> {
    let mut best = Some(0);
    let mut any = false;
    for l in limits {
        any = true;
        best = match (best, l) {
            (None, _) | (_, None) => None,
            (Some(a), Some(b)) => Some(a.max(b)),
        };
    }
    if any { best } else { None }
}

fn limit_of(role: &role::Model) -> Option<u32> {
    role.max_connections.map(|n| u32::try_from(n).unwrap_or(0))
}

fn rules_of(rows: Vec<rule::Model>) -> CoreResult<Vec<Rule>> {
    rows.into_iter()
        .map(|r| Ok(Rule { id: r.id, role_id: r.role_id, kind: RuleKind::from_row(&r.kind, &r.params)? }))
        .collect()
}

pub async fn list<C: ConnectionTrait>(db: &C) -> CoreResult<Vec<RoleInfo>> {
    let roles =
        role::Entity::find().order_by_desc(role::Column::IsDefault).order_by_asc(role::Column::Name).all(db).await?;
    let mut rules: BTreeMap<i64, Vec<Rule>> = BTreeMap::new();
    for r in rules_of(rule::Entity::find().order_by_asc(rule::Column::Id).all(db).await?)? {
        rules.entry(r.role_id).or_default().push(r);
    }
    let counts: Vec<(i64, i64)> = grant::Entity::find()
        .select_only()
        .column(grant::Column::RoleId)
        .column_as(Expr::from(Func::count(Expr::col(grant::Column::UserId))), "n")
        .group_by(grant::Column::RoleId)
        .into_tuple()
        .all(db)
        .await?;
    let mut grants: BTreeMap<i64, u64> =
        counts.into_iter().map(|(id, n)| (id, u64::try_from(n).unwrap_or(0))).collect();
    Ok(roles
        .into_iter()
        .map(|role| RoleInfo {
            rules: rules.remove(&role.id).unwrap_or_default(),
            grants: grants.remove(&role.id).unwrap_or(0),
            role,
        })
        .collect())
}

pub async fn find<C: ConnectionTrait>(db: &C, name: &str) -> CoreResult<role::Model> {
    role::Entity::find().filter(role::Column::Name.eq(name.trim())).one(db).await?.ok_or(CoreError::NotFound)
}

fn validate(fields: &RoleFields) -> CoreResult<()> {
    let name = fields.name.trim();
    if name.is_empty() {
        return Err(CoreError::field("name", "This field may not be blank."));
    }
    if name.chars().count() > 150 {
        return Err(CoreError::field("name", "Ensure this field has no more than 150 characters."));
    }
    if let Some(n) = fields.max_connections
        && i32::try_from(n).is_err()
    {
        return Err(CoreError::field("max_connections", "Too large."));
    }
    let url = fields.upgrade_url.trim();
    if url.chars().count() > 500 {
        return Err(CoreError::field("upgrade_url", "Ensure this field has no more than 500 characters."));
    }
    if !url.is_empty()
        && !matches!(url::Url::parse(url).map(|u| u.scheme().to_owned()).as_deref(), Ok("http" | "https"))
    {
        return Err(CoreError::field("upgrade_url", "Enter a valid http(s) URL."));
    }
    Ok(())
}

async fn name_taken<C: ConnectionTrait>(db: &C, name: &str, except: Option<i64>) -> CoreResult<bool> {
    let mut q = role::Entity::find().filter(role::Column::Name.eq(name));
    if let Some(id) = except {
        q = q.filter(role::Column::Id.ne(id));
    }
    Ok(q.count(db).await? > 0)
}

async fn clear_default<C: ConnectionTrait>(db: &C, except: i64) -> CoreResult<()> {
    role::Entity::update_many()
        .col_expr(role::Column::IsDefault, sea_orm::sea_query::Expr::value(false))
        .filter(role::Column::Id.ne(except))
        .exec(db)
        .await?;
    Ok(())
}

/// Creates a role. The first role becomes the default whatever `is_default` says: there is always exactly one.
pub async fn create<C: ConnectionTrait + TransactionTrait>(db: &C, fields: RoleFields) -> CoreResult<role::Model> {
    validate(&fields)?;
    let txn = db.begin().await?;
    let name = fields.name.trim().to_owned();
    if name_taken(&txn, &name, None).await? {
        return Err(CoreError::field("name", "A role with this name already exists."));
    }
    let is_default = fields.is_default || role::Entity::find().count(&txn).await? == 0;
    let model = role::ActiveModel {
        name: Set(name),
        description: Set(fields.description),
        max_connections: Set(fields.max_connections.map(|n| n as i32)),
        upgrade_text: Set(fields.upgrade_text),
        upgrade_url: Set(fields.upgrade_url.trim().to_owned()),
        is_default: Set(is_default),
        ..Default::default()
    }
    .insert(&txn)
    .await?;
    if is_default {
        clear_default(&txn, model.id).await?;
    }
    txn.commit().await?;
    Ok(model)
}

/// Replaces a role's fields. Unsetting `is_default` is refused: make another role the default instead.
pub async fn update<C: ConnectionTrait + TransactionTrait>(
    db: &C,
    id: i64,
    fields: RoleFields,
) -> CoreResult<role::Model> {
    validate(&fields)?;
    let txn = db.begin().await?;
    let current = role::Entity::find_by_id(id).one(&txn).await?.ok_or(CoreError::NotFound)?;
    let name = fields.name.trim().to_owned();
    if name_taken(&txn, &name, Some(id)).await? {
        return Err(CoreError::field("name", "A role with this name already exists."));
    }
    if current.is_default && !fields.is_default {
        return Err(CoreError::field("is_default", "Make another role the default instead."));
    }
    let mut active: role::ActiveModel = current.into();
    active.name = Set(name);
    active.description = Set(fields.description);
    active.max_connections = Set(fields.max_connections.map(|n| n as i32));
    active.upgrade_text = Set(fields.upgrade_text);
    active.upgrade_url = Set(fields.upgrade_url.trim().to_owned());
    active.is_default = Set(fields.is_default);
    let model = active.update(&txn).await?;
    if model.is_default {
        clear_default(&txn, model.id).await?;
    }
    txn.commit().await?;
    Ok(model)
}

/// Deletes a role with its rules and grants. The default role can't go.
pub async fn remove<C: ConnectionTrait + TransactionTrait>(db: &C, id: i64) -> CoreResult<role::Model> {
    let txn = db.begin().await?;
    let role = role::Entity::find_by_id(id).one(&txn).await?.ok_or(CoreError::NotFound)?;
    if role.is_default {
        return Err(CoreError::field("is_default", "Make another role the default before removing this one."));
    }
    // Not relying on ON DELETE CASCADE: SQLite only honours it with foreign_keys on
    rule::Entity::delete_many().filter(rule::Column::RoleId.eq(id)).exec(&txn).await?;
    grant::Entity::delete_many().filter(grant::Column::RoleId.eq(id)).exec(&txn).await?;
    role::Entity::delete_by_id(id).exec(&txn).await?;
    txn.commit().await?;
    Ok(role)
}

pub async fn add_rule<C: ConnectionTrait>(db: &C, role_id: i64, kind: RuleKind) -> CoreResult<Rule> {
    let kind = kind.normalized()?;
    role::Entity::find_by_id(role_id).one(db).await?.ok_or(CoreError::NotFound)?;
    let row = rule::ActiveModel {
        role_id: Set(role_id),
        kind: Set(kind.name().to_owned()),
        params: Set(kind.params()),
        ..Default::default()
    }
    .insert(db)
    .await?;
    Ok(Rule { id: row.id, role_id, kind })
}

pub async fn remove_rule<C: ConnectionTrait>(db: &C, rule_id: i64) -> CoreResult<Rule> {
    let row = rule::Entity::find_by_id(rule_id).one(db).await?.ok_or(CoreError::NotFound)?;
    rule::Entity::delete_by_id(rule_id).exec(db).await?;
    Ok(Rule { id: row.id, role_id: row.role_id, kind: RuleKind::from_row(&row.kind, &row.params)? })
}

/// Grants a role by hand; false if the user already had that grant.
pub async fn grant<C: ConnectionTrait>(db: &C, user_id: i64, role_id: i64, granted_by: &str) -> CoreResult<bool> {
    if grant::Entity::find_by_id((user_id, role_id)).one(db).await?.is_some() {
        return Ok(false);
    }
    grant::ActiveModel {
        user_id: Set(user_id),
        role_id: Set(role_id),
        granted_by: Set(granted_by.chars().take(150).collect()),
        granted_at: Set(util::now()),
    }
    .insert(db)
    .await?;
    Ok(true)
}

/// False if there was no such grant. Roles from rules can't be revoked here.
pub async fn revoke<C: ConnectionTrait>(db: &C, user_id: i64, role_id: i64) -> CoreResult<bool> {
    Ok(grant::Entity::delete_by_id((user_id, role_id)).exec(db).await?.rows_affected > 0)
}

/// The facts rules are judged on, loaded once per resolution.
struct Subject<'a> {
    user: &'a user::Model,
    groups: BTreeMap<String, Vec<String>>,
    sponsorships: Option<std::sync::Arc<Vec<sponsors::Sponsorship>>>,
}

impl Subject<'_> {
    fn matches(&self, kind: &RuleKind) -> bool {
        match kind {
            RuleKind::LoggedIn => true,
            RuleKind::Staff => self.user.is_staff,
            RuleKind::OidcGroup { provider, group } => {
                self.groups.get(provider).is_some_and(|gs| gs.iter().any(|g| g == group))
            }
            RuleKind::GithubSponsor { accounts, min_monthly_usd } => {
                self.sponsorships.as_ref().is_some_and(|s| sponsors::qualifies(s, accounts, *min_monthly_usd))
            }
        }
    }
}

/// `extra_data.groups` per provider, as the login stored them (plan §3.9).
async fn groups<C: ConnectionTrait>(db: &C, user_id: i64) -> CoreResult<BTreeMap<String, Vec<String>>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in social_auth::Entity::find().filter(social_auth::Column::UserId.eq(user_id)).all(db).await? {
        if let Some(Value::Array(gs)) = row.extra().get("groups") {
            out.entry(row.provider.clone()).or_default().extend(gs.iter().filter_map(Value::as_str).map(str::to_owned));
        }
    }
    Ok(out)
}

/// A user's roles against GitHub; `None` is an anonymous visitor, who gets the default role.
pub async fn resolve<C: ConnectionTrait>(db: &C, user: Option<&user::Model>) -> CoreResult<Resolution> {
    resolve_with(db, Sponsors::shared(), user).await
}

pub async fn resolve_with<C: ConnectionTrait>(
    db: &C,
    sponsors: &Sponsors,
    user: Option<&user::Model>,
) -> CoreResult<Resolution> {
    let roles =
        role::Entity::find().order_by_desc(role::Column::IsDefault).order_by_asc(role::Column::Name).all(db).await?;
    let mut held: BTreeMap<i64, Vec<Reason>> = BTreeMap::new();
    let mut is_sponsor = false;
    for r in roles.iter().filter(|r| r.is_default) {
        held.entry(r.id).or_default().push(Reason::Default);
    }
    if let Some(user) = user {
        let rules = rules_of(rule::Entity::find().order_by_asc(rule::Column::Id).all(db).await?)?;
        let needs_github = rules.iter().any(|r| matches!(r.kind, RuleKind::GithubSponsor { .. }));
        let needs_groups = rules.iter().any(|r| matches!(r.kind, RuleKind::OidcGroup { .. }));
        let subject = Subject {
            user,
            groups: if needs_groups { groups(db, user.id).await? } else { BTreeMap::new() },
            // GitHub is only asked when a rule needs it, so a deployment without sponsor rules never calls it
            sponsorships: if needs_github { Some(sponsors.sponsorships(db, user.id).await?) } else { None },
        };
        for rule in rules {
            if subject.matches(&rule.kind) {
                is_sponsor |= matches!(rule.kind, RuleKind::GithubSponsor { .. });
                held.entry(rule.role_id).or_default().push(Reason::Rule(rule));
            }
        }
        for g in grant::Entity::find().filter(grant::Column::UserId.eq(user.id)).all(db).await? {
            held.entry(g.role_id).or_default().push(Reason::Grant { granted_by: g.granted_by });
        }
    }
    let roles: Vec<EffectiveRole> = roles
        .into_iter()
        .filter_map(|role| held.remove(&role.id).map(|reasons| EffectiveRole { role, reasons }))
        .collect();
    let connection_limit = most_generous(roles.iter().map(|r| limit_of(&r.role)));
    Ok(Resolution { roles, connection_limit, is_sponsor })
}

/// Roles that would raise the user's limit, for the upgrade dialog: only those with something to show.
pub async fn upgrade_options<C: ConnectionTrait>(db: &C, resolution: &Resolution) -> CoreResult<Vec<role::Model>> {
    let Some(current) = resolution.connection_limit else { return Ok(vec![]) };
    Ok(role::Entity::find()
        .order_by_asc(role::Column::Name)
        .all(db)
        .await?
        .into_iter()
        .filter(|r| !resolution.roles.iter().any(|h| h.role.id == r.id))
        .filter(|r| limit_of(r).is_none_or(|l| l > current))
        .filter(|r| !r.upgrade_text.trim().is_empty() || !r.upgrade_url.trim().is_empty())
        .collect())
}

/// Active users a rule would match, for the admin zone's preview before saving.
pub async fn preview<C: ConnectionTrait>(db: &C, sponsors: &Sponsors, kind: &RuleKind) -> CoreResult<Vec<user::Model>> {
    let kind = kind.clone().normalized()?;
    let mut users = user::Entity::find().filter(user::Column::IsActive.eq(true));
    if let RuleKind::GithubSponsor { .. } | RuleKind::OidcGroup { .. } = &kind {
        let provider = match &kind {
            RuleKind::OidcGroup { provider, .. } => provider.clone(),
            _ => "github".to_owned(),
        };
        let ids: Vec<i64> = social_auth::Entity::find()
            .filter(social_auth::Column::Provider.eq(provider))
            .all(db)
            .await?
            .into_iter()
            .map(|r| r.user_id)
            .collect();
        users = users.filter(user::Column::Id.is_in(ids));
    }
    let mut out = Vec::new();
    for user in users.order_by_asc(user::Column::Username).all(db).await? {
        let subject = Subject {
            user: &user,
            groups: if matches!(kind, RuleKind::OidcGroup { .. }) {
                groups(db, user.id).await?
            } else {
                BTreeMap::new()
            },
            sponsorships: if matches!(kind, RuleKind::GithubSponsor { .. }) {
                Some(sponsors.sponsorships(db, user.id).await?)
            } else {
                None
            },
        };
        if subject.matches(&kind) {
            out.push(user);
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seeded {
    /// Roles existed already; the sponsor variables are ignored.
    AlreadyConfigured,
    /// Names of the roles created, and how many `force_pro` users got the Unlimited role.
    Created { roles: Vec<String>, force_pro_grants: usize },
}

pub const UNLIMITED: &str = "Unlimited";
pub const FORCE_PRO_GRANTOR: &str = "force_pro";

/// At first start, reproduces upstream's rule from the environment so nothing changes for an existing deployment.
pub async fn seed_from_settings(db: &DatabaseConnection, settings: &Settings) -> CoreResult<Seeded> {
    match seed(db, settings).await {
        // Another instance seeding at the same moment trips the unique role name
        Err(_) if role::Entity::find().count(db).await? > 0 => Ok(Seeded::AlreadyConfigured),
        other => other,
    }
}

async fn seed(db: &DatabaseConnection, settings: &Settings) -> CoreResult<Seeded> {
    let txn = db.begin().await?;
    if role::Entity::find().count(&txn).await? > 0 {
        return Ok(Seeded::AlreadyConfigured);
    }
    let accounts = &settings.github_eligible_sponsorships;
    let mut fields = vec![];
    let mut sponsor_rule = None;
    if accounts.is_empty() {
        fields.push(RoleFields {
            name: "Everyone".into(),
            description: "Everyone, signed in or not.".into(),
            is_default: true,
            ..Default::default()
        });
    } else {
        // An unset minimum made Django raise on `>= None` (B8); 0 means any sponsorship counts
        let min = settings.github_sponsors_min_payment.unwrap_or(0);
        let price = if min > 0 { format!(" with ${min}/month or more") } else { String::new() };
        fields.push(RoleFields {
            name: "Everyone".into(),
            description: "Everyone, signed in or not.".into(),
            max_connections: Some(3),
            is_default: true,
            ..Default::default()
        });
        fields.push(RoleFields {
            name: "Sponsor".into(),
            description: format!("GitHub sponsors of {}.", accounts.join(", ")),
            max_connections: None,
            upgrade_text: format!(
                "You can have unlimited parallel connections if you support {} on GitHub{price}.",
                accounts.join(" or ")
            ),
            upgrade_url: format!("https://github.com/sponsors/{}", accounts[0]),
            is_default: false,
        });
        sponsor_rule = Some(RuleKind::GithubSponsor { accounts: accounts.clone(), min_monthly_usd: min });
    }
    fields.push(RoleFields {
        name: UNLIMITED.into(),
        description: "Granted by hand. Users who had force_pro were given it at the upgrade.".into(),
        ..Default::default()
    });
    let mut names = vec![];
    let mut unlimited_id = 0;
    for f in fields {
        validate(&f)?;
        let model = role::ActiveModel {
            name: Set(f.name),
            description: Set(f.description),
            max_connections: Set(f.max_connections.map(|n| n as i32)),
            upgrade_text: Set(f.upgrade_text),
            upgrade_url: Set(f.upgrade_url),
            is_default: Set(f.is_default),
            ..Default::default()
        }
        .insert(&txn)
        .await?;
        if model.name == "Sponsor"
            && let Some(kind) = sponsor_rule.take()
        {
            rule::ActiveModel {
                role_id: Set(model.id),
                kind: Set(kind.name().to_owned()),
                params: Set(kind.params()),
                ..Default::default()
            }
            .insert(&txn)
            .await?;
        }
        if model.name == UNLIMITED {
            unlimited_id = model.id;
        }
        names.push(model.name);
    }
    let force_pro = user::Entity::find().filter(user::Column::ForcePro.eq(true)).all(&txn).await?;
    for u in &force_pro {
        grant(&txn, u.id, unlimited_id, FORCE_PRO_GRANTOR).await?;
    }
    txn.commit().await?;
    Ok(Seeded::Created { roles: names, force_pro_grants: force_pro.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generous() {
        assert_eq!(most_generous([Some(3), Some(10)]), Some(10));
        assert_eq!(most_generous([Some(3), None, Some(10)]), None);
        assert_eq!(most_generous([]), None);
        assert_eq!(most_generous([Some(0)]), Some(0));
    }

    #[test]
    fn rule_round_trip() {
        let kinds = [
            RuleKind::GithubSponsor { accounts: vec!["eugeny".into()], min_monthly_usd: 3 },
            RuleKind::OidcGroup { provider: "oidc".into(), group: "power".into() },
            RuleKind::Staff,
            RuleKind::LoggedIn,
        ];
        for k in kinds {
            assert_eq!(RuleKind::from_row(k.name(), &k.params()).unwrap(), k);
        }
        assert_eq!(RuleKind::Staff.params(), "{}");
    }

    #[test]
    fn normalizing() {
        let k = RuleKind::GithubSponsor { accounts: vec![" Eugeny ".into(), "".into()], min_monthly_usd: 0 };
        assert_eq!(
            k.normalized().unwrap(),
            RuleKind::GithubSponsor { accounts: vec!["eugeny".into()], min_monthly_usd: 0 }
        );
        assert!(RuleKind::GithubSponsor { accounts: vec![], min_monthly_usd: 0 }.normalized().is_err());
        assert!(RuleKind::OidcGroup { provider: "oidc".into(), group: " ".into() }.normalized().is_err());
    }
}
