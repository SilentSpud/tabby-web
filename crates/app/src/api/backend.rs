//! Every server-side call the UI makes, in one place, over the `tabby_core` services. Signatures are the
//! contract: the server functions in `api` only call these.
//!
//! Callers are identified by [`Viewer`], which the server builds from a **session** only (never a sync token),
//! so a leaked token can't drive the UI or the admin zone (plan §3.7, §4.3). Admin calls go through
//! [`audit::Actor::web`]; the admin services make the finer checks (superuser targets, self-demotion).
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, TransactionTrait};
use serde_json::{Value, json};
use tabby_core::audit::{self, Actor, ActorKind, AuditFilter};
use tabby_core::config::Settings;
use tabby_core::configs::{self, ConfigInput, NAME_MAX};
use tabby_core::entities::{gateway, user};
use tabby_core::roles::{self, Reason, RoleFields, RuleKind};
use tabby_core::storage::Storage;
use tabby_core::users::{self, ProfileUpdate};
use tabby_core::util::drf_datetime;
use tabby_core::versions::{self, Catalog};
use tabby_core::{CoreError, admin, oauth, sponsors};

use super::types::*;
use crate::logic;

/// The session's user id, inserted into request extensions by the server. `None`: anonymous or token-only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Viewer {
    pub user_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendError {
    pub status: u16,
    pub message: String,
}

impl BackendError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        BackendError { status, message: message.into() }
    }
    fn not_logged_in() -> Self {
        Self::new(403, "Authentication credentials were not provided.")
    }
    fn not_found() -> Self {
        Self::new(404, "Not found.")
    }
}

impl From<CoreError> for BackendError {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::NotFound => Self::not_found(),
            CoreError::Forbidden => Self::new(403, "You do not have permission to perform this action."),
            // The UI shows one line; field names add nothing a person needs
            CoreError::Invalid(fields) => Self::new(400, fields.into_values().flatten().collect::<Vec<_>>().join(" ")),
            CoreError::Unavailable(m) => Self::new(503, m),
            other => {
                tracing::error!("UI backend: {other}");
                Self::new(500, "Something went wrong on the server.")
            }
        }
    }
}

pub type BResult<T> = Result<T, BackendError>;

pub const PAGE_SIZE: u64 = 50;

/// Version installs run in the background; the admin page polls them by id.
#[derive(Default)]
struct Jobs {
    next: i64,
    all: BTreeMap<i64, Job>,
}

pub struct Backend {
    db: DatabaseConnection,
    settings: Arc<Settings>,
    storage: Arc<Storage>,
    catalog: Arc<Catalog>,
    jobs: Arc<Mutex<Jobs>>,
}

impl Backend {
    pub fn new(db: DatabaseConnection, settings: Arc<Settings>, storage: Arc<Storage>, catalog: Arc<Catalog>) -> Self {
        Backend { db, settings, storage, catalog, jobs: Arc::default() }
    }

    /// The viewer's row, if they are logged in and still active.
    async fn viewer_user(&self, viewer: &Viewer) -> BResult<Option<user::Model>> {
        let Some(id) = viewer.user_id else { return Ok(None) };
        let u = user::Entity::find_by_id(id).one(&self.db).await.map_err(CoreError::from)?;
        Ok(u.filter(|u| u.is_active))
    }

    async fn logged_in(&self, viewer: &Viewer) -> BResult<user::Model> {
        self.viewer_user(viewer).await?.ok_or_else(BackendError::not_logged_in)
    }

    async fn actor(&self, viewer: &Viewer) -> BResult<(user::Model, Actor)> {
        let u = self.logged_in(viewer).await?;
        let actor = Actor::web(&u)?;
        Ok((u, actor))
    }

    async fn superuser(&self, viewer: &Viewer) -> BResult<(user::Model, Actor)> {
        let (u, actor) = self.actor(viewer).await?;
        actor.require_superuser().map_err(|_| BackendError::new(403, "Changing roles needs a superuser."))?;
        Ok((u, actor))
    }

    async fn public_user(&self, u: user::Model) -> BResult<User> {
        let s = sponsors::check(&self.db, &u).await?;
        Ok(User {
            id: u.id,
            username: u.username,
            active_config: u.active_config_id,
            custom_connection_gateway: u.custom_connection_gateway,
            custom_connection_gateway_token: u.custom_connection_gateway_token,
            config_sync_token: u.config_sync_token,
            is_pro: s.is_pro,
            is_sponsor: s.is_sponsor,
            github_username: s.github_username,
            is_staff: u.is_staff,
            roles: s.roles,
            connection_limit: s.connection_limit,
        })
    }

    async fn version_list(&self) -> BResult<Vec<Version>> {
        let mut out: Vec<Version> = self
            .catalog
            .list()
            .await?
            .iter()
            .map(|v| Version { version: v.version.clone(), plugins: v.plugins.clone() })
            .collect();
        logic::sort_versions(&mut out);
        Ok(out)
    }

    // ----- main view -----

    pub async fn session_state(&self, viewer: &Viewer) -> BResult<SessionState> {
        let user = self.viewer_user(viewer).await?;
        let versions = self.version_list().await?;
        let resolution = roles::resolve(&self.db, user.as_ref()).await?;
        let offers: Vec<RoleOffer> = roles::upgrade_options(&self.db, &resolution)
            .await?
            .into_iter()
            .map(|r| RoleOffer {
                name: r.name,
                max_connections: r.max_connections.map(|n| u32::try_from(n).unwrap_or(0)),
                upgrade_text: r.upgrade_text,
                upgrade_url: Some(r.upgrade_url).filter(|u| !u.trim().is_empty()),
            })
            .collect();
        let (configs, links) = match &user {
            Some(u) => (
                configs::list(&self.db, u.id).await?.into_iter().map(public_config).collect(),
                users::own_links(&self.db, u.id)
                    .await?
                    .into_iter()
                    .map(|l| OwnLink { id: l.id.into(), provider: l.provider, label: l.label })
                    .collect(),
            ),
            None => (vec![], vec![]),
        };
        let user = match user {
            Some(u) => Some(self.public_user(u).await?),
            None => None,
        };
        let limit = resolution.connection_limit;
        Ok(SessionState {
            user,
            configs,
            versions,
            connection_limit: limit,
            upgrade_offers: logic::raising_offers(limit, &offers),
            github_login: oauth::providers(&self.settings).iter().any(|p| p.id == oauth::Backend::Github.name()),
            links,
        })
    }

    pub async fn providers(&self) -> Vec<Provider> {
        oauth::providers(&self.settings)
            .into_iter()
            .map(|p| Provider { id: p.id.into(), name: p.name, icon: p.icon.into(), cls: p.cls.into() })
            .collect()
    }

    /// Makes `id` the active config and records the version it now runs with, in one transaction.
    pub async fn select_config(&self, viewer: &Viewer, id: i64, version: Option<String>) -> BResult<Config> {
        let u = self.logged_in(viewer).await?;
        let txn = self.db.begin().await.map_err(CoreError::from)?;
        let c = match version {
            Some(v) => {
                let input = ConfigInput { last_used_with_version: Some(Some(v)), ..Default::default() };
                configs::update(&txn, u.id, id, input).await?
            }
            None => configs::get(&txn, u.id, id).await?,
        };
        if u.active_config_id != Some(id) {
            users::update_profile(&txn, u, ProfileUpdate { active_config: Some(Some(id)), ..Default::default() })
                .await?;
        }
        txn.commit().await.map_err(CoreError::from)?;
        Ok(public_config(c))
    }

    pub async fn create_config(&self, viewer: &Viewer, version: Option<String>) -> BResult<Config> {
        let u = self.logged_in(viewer).await?;
        let input = ConfigInput { last_used_with_version: Some(version), ..Default::default() };
        Ok(public_config(configs::create(&self.db, u.id, input).await?))
    }

    /// Copies name, version and content server-side, so content never passes through Leptos (§4.3).
    pub async fn duplicate_config(&self, viewer: &Viewer, id: i64) -> BResult<Config> {
        let u = self.logged_in(viewer).await?;
        let src = configs::get(&self.db, u.id, id).await?;
        let input = ConfigInput {
            name: Some(format!("{} (copy)", src.name).chars().take(NAME_MAX).collect()),
            content: Some(src.content),
            last_used_with_version: Some(src.last_used_with_version),
        };
        Ok(public_config(configs::create(&self.db, u.id, input).await?))
    }

    pub async fn delete_config(&self, viewer: &Viewer, id: i64) -> BResult<()> {
        let u = self.logged_in(viewer).await?;
        Ok(configs::delete(&self.db, u.id, id).await?)
    }

    /// Writes only the custom gateway pair (B5: the sync token is not writable here).
    pub async fn update_user(&self, viewer: &Viewer, update: UserUpdate) -> BResult<User> {
        let u = self.logged_in(viewer).await?;
        let update = ProfileUpdate {
            active_config: None,
            custom_connection_gateway: Some(update.custom_connection_gateway),
            custom_connection_gateway_token: Some(update.custom_connection_gateway_token),
        };
        let u = users::update_profile(&self.db, u, update).await?;
        self.public_user(u).await
    }

    pub async fn regenerate_token(&self, viewer: &Viewer) -> BResult<String> {
        let u = self.logged_in(viewer).await?;
        Ok(users::regenerate_sync_token(&self.db, u).await?.config_sync_token)
    }

    /// Removes one of the viewer's own logins; never the last (B15).
    pub async fn disconnect_social(&self, viewer: &Viewer, id: i64) -> BResult<Vec<OwnLink>> {
        let u = self.logged_in(viewer).await?;
        let id = i32::try_from(id).map_err(|_| BackendError::not_found())?;
        users::unlink_own(&self.db, u.id, id).await?;
        Ok(users::own_links(&self.db, u.id)
            .await?
            .into_iter()
            .map(|l| OwnLink { id: l.id.into(), provider: l.provider, label: l.label })
            .collect())
    }

    // ----- admin zone -----

    /// The staff member behind an admin call, or 403.
    pub async fn admin_me(&self, viewer: &Viewer) -> BResult<AdminUser> {
        let (u, _) = self.actor(viewer).await?;
        Ok(admin_user(admin::get_user(&self.db, u.id).await?.summary))
    }

    pub async fn admin_users(&self, viewer: &Viewer, q: String, page: u32) -> BResult<Page<AdminUser>> {
        self.actor(viewer).await?;
        let q = Some(q.trim().to_owned()).filter(|q| !q.is_empty());
        let filter = admin::UserFilter { q, ..Default::default() };
        let p = admin::list_users(&self.db, &filter, admin::PageRequest::new(page.into(), PAGE_SIZE)).await?;
        Ok(page_of(p, admin_user))
    }

    pub async fn admin_user(&self, viewer: &Viewer, id: i64) -> BResult<AdminUserDetail> {
        self.actor(viewer).await?;
        let d = admin::get_user(&self.db, id).await?;
        let model = user::Entity::find_by_id(id).one(&self.db).await.map_err(CoreError::from)?;
        let resolution = roles::resolve(&self.db, model.as_ref()).await?;
        Ok(AdminUserDetail {
            user: admin_user(d.summary),
            custom_connection_gateway: d.custom_connection_gateway,
            has_gateway_token: d.has_custom_gateway_token,
            social: d
                .social
                .into_iter()
                .map(|s| SocialLink { id: s.id.into(), provider: s.provider, uid: s.uid, groups_refreshed_at: None })
                .collect(),
            configs: d
                .configs
                .into_iter()
                .map(|c| AdminConfig {
                    id: c.id,
                    name: c.name,
                    size: c.size,
                    last_used_with_version: c.last_used_with_version,
                    created_at: drf_datetime(&c.created_at),
                    modified_at: drf_datetime(&c.modified_at),
                })
                .collect(),
            roles: resolution
                .roles
                .into_iter()
                .map(|r| EffectiveRole {
                    role_id: r.role.id,
                    name: r.role.name,
                    max_connections: limit_of(r.role.max_connections),
                    source: r.reasons.iter().map(reason_text).collect::<Vec<_>>().join(", "),
                })
                .collect(),
            connection_limit: resolution.connection_limit,
        })
    }

    pub async fn admin_update_user(&self, viewer: &Viewer, id: i64, patch: AdminUserPatch) -> BResult<AdminUser> {
        let (_, actor) = self.actor(viewer).await?;
        let patch = admin::UserPatch {
            is_active: patch.is_active,
            is_staff: patch.is_staff,
            is_superuser: patch.is_superuser,
            force_pro: patch.force_pro,
            custom_connection_gateway: patch.custom_connection_gateway,
            custom_connection_gateway_token: patch.custom_connection_gateway_token,
        };
        Ok(admin_user(admin::update_user(&self.db, &actor, id, patch).await?))
    }

    pub async fn admin_regenerate_token(&self, viewer: &Viewer, id: i64) -> BResult<String> {
        let (_, actor) = self.actor(viewer).await?;
        Ok(admin::regenerate_token(&self.db, &actor, id).await?)
    }

    /// `confirm` must equal the username.
    pub async fn admin_delete_user(&self, viewer: &Viewer, id: i64, confirm: String) -> BResult<()> {
        let (_, actor) = self.actor(viewer).await?;
        let target = user::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(CoreError::from)?
            .ok_or_else(BackendError::not_found)?;
        if target.username != confirm {
            return Err(BackendError::new(400, "Type the username to confirm."));
        }
        Ok(admin::delete_user(&self.db, &actor, id).await?)
    }

    /// Refused when it's the user's last way to log in.
    pub async fn admin_delete_social(&self, viewer: &Viewer, user_id: i64, social_id: i64) -> BResult<()> {
        let (_, actor) = self.actor(viewer).await?;
        let social_id = i32::try_from(social_id).map_err(|_| BackendError::not_found())?;
        Ok(admin::unlink_social(&self.db, &actor, user_id, social_id).await?)
    }

    pub async fn admin_delete_config(&self, viewer: &Viewer, id: i64) -> BResult<()> {
        let (_, actor) = self.actor(viewer).await?;
        Ok(admin::delete_config(&self.db, &actor, id).await?)
    }

    pub async fn admin_roles(&self, viewer: &Viewer) -> BResult<Vec<Role>> {
        self.actor(viewer).await?;
        let infos = roles::list(&self.db).await?;
        let grants = roles::grant::Entity::find().all(&self.db).await.map_err(CoreError::from)?;
        let ids: Vec<i64> = grants.iter().map(|g| g.user_id).collect();
        let names: BTreeMap<i64, String> = user::Entity::find()
            .filter(user::Column::Id.is_in(ids))
            .all(&self.db)
            .await
            .map_err(CoreError::from)?
            .into_iter()
            .map(|u| (u.id, u.username))
            .collect();
        Ok(infos
            .into_iter()
            .map(|info| {
                let grants = grants
                    .iter()
                    .filter(|g| g.role_id == info.role.id)
                    .map(|g| RoleGrant {
                        user_id: g.user_id,
                        username: names.get(&g.user_id).cloned().unwrap_or_default(),
                        granted_by: Some(g.granted_by.clone()).filter(|b| !b.is_empty()),
                        granted_at: drf_datetime(&g.granted_at),
                    })
                    .collect();
                role_of(info.role, info.rules.into_iter().map(role_rule).collect(), grants)
            })
            .collect())
    }

    async fn role(&self, viewer: &Viewer, id: i64) -> BResult<Role> {
        self.admin_roles(viewer).await?.into_iter().find(|r| r.id == id).ok_or_else(BackendError::not_found)
    }

    /// Superuser only; exactly one default.
    pub async fn admin_save_role(&self, viewer: &Viewer, input: RoleInput) -> BResult<Role> {
        let (_, actor) = self.superuser(viewer).await?;
        let fields = RoleFields {
            name: input.name,
            description: input.description,
            max_connections: input.max_connections,
            upgrade_text: input.upgrade_text,
            upgrade_url: input.upgrade_url.unwrap_or_default(),
            is_default: input.is_default,
        };
        // FOLLOW-UP: admin::save_role, which audits in the same transaction
        let (model, action) = match input.id {
            Some(id) => (roles::update(&self.db, id, fields).await?, "role.update"),
            None => (roles::create(&self.db, fields).await?, "role.create"),
        };
        self.record(&actor, action, "role", model.id, json!({"name": model.name})).await?;
        self.role(viewer, model.id).await
    }

    pub async fn admin_delete_role(&self, viewer: &Viewer, id: i64) -> BResult<()> {
        let (_, actor) = self.superuser(viewer).await?;
        // FOLLOW-UP: admin::remove_role
        let role = roles::remove(&self.db, id).await?;
        self.record(&actor, "role.remove", "role", id, json!({"name": role.name})).await
    }

    /// `params` is JSON as typed in the form.
    pub async fn admin_add_rule(&self, viewer: &Viewer, role_id: i64, kind: String, params: String) -> BResult<RoleRule> {
        let (_, actor) = self.superuser(viewer).await?;
        let kind = rule_kind(&kind, &params)?;
        // FOLLOW-UP: admin::add_rule
        let rule = roles::add_rule(&self.db, role_id, kind).await?;
        let out = role_rule(rule);
        self.record(&actor, "role.add_rule", "role", role_id, json!({"rule_id": out.id, "kind": out.kind})).await?;
        Ok(out)
    }

    pub async fn admin_remove_rule(&self, viewer: &Viewer, rule_id: i64) -> BResult<()> {
        let (_, actor) = self.superuser(viewer).await?;
        // FOLLOW-UP: admin::remove_rule
        let rule = roles::remove_rule(&self.db, rule_id).await?;
        let detail = json!({"rule_id": rule_id, "kind": rule.kind.name()});
        self.record(&actor, "role.remove_rule", "role", rule.role_id, detail).await
    }

    /// Usernames the rule would match, before saving it.
    pub async fn admin_preview_rule(&self, viewer: &Viewer, kind: String, params: String) -> BResult<Vec<String>> {
        self.actor(viewer).await?;
        let kind = rule_kind(&kind, &params)?;
        let users = roles::preview(&self.db, sponsors::Sponsors::shared(), &kind).await?;
        Ok(users.into_iter().map(|u| u.username).collect())
    }

    pub async fn admin_grant(&self, viewer: &Viewer, role_id: i64, username: String) -> BResult<RoleGrant> {
        let (me, actor) = self.superuser(viewer).await?;
        let target = admin::find_user(&self.db, username.trim()).await?;
        // FOLLOW-UP: admin::grant_role
        if !roles::grant(&self.db, target.id, role_id, &me.username).await? {
            return Err(BackendError::new(400, format!("{} already has this role by hand.", target.username)));
        }
        self.record(&actor, "role.grant", "user", target.id, json!({"role_id": role_id})).await?;
        Ok(RoleGrant {
            user_id: target.id,
            username: target.username,
            granted_by: Some(me.username),
            granted_at: drf_datetime(&tabby_core::util::now()),
        })
    }

    pub async fn admin_revoke(&self, viewer: &Viewer, role_id: i64, user_id: i64) -> BResult<()> {
        let (_, actor) = self.superuser(viewer).await?;
        // FOLLOW-UP: admin::revoke_role
        if !roles::revoke(&self.db, user_id, role_id).await? {
            return Err(BackendError::not_found());
        }
        self.record(&actor, "role.revoke", "user", user_id, json!({"role_id": role_id})).await
    }

    pub async fn admin_duplicates(&self, viewer: &Viewer) -> BResult<Vec<DuplicatePair>> {
        self.actor(viewer).await?;
        Ok(admin::find_duplicates(&self.db)
            .await?
            .into_iter()
            .map(|p| DuplicatePair {
                reason: p
                    .reasons
                    .iter()
                    .map(|r| match r {
                        admin::DuplicateReason::SameEmail { email } => format!("same email {email}"),
                        admin::DuplicateReason::SameNameSameProvider { name, provider } => {
                            format!("same name \"{name}\" on {provider}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("; "),
                a: admin_user(p.a),
                b: admin_user(p.b),
            })
            .collect())
    }

    pub async fn admin_merge(&self, viewer: &Viewer, loser: i64, survivor: i64) -> BResult<MergeResult> {
        let (_, actor) = self.actor(viewer).await?;
        let r = admin::merge_users(&self.db, &actor, loser, survivor, false).await?;
        Ok(MergeResult {
            survivor_id: r.survivor.id,
            moved_configs: r.configs_moved.len() as u32,
            moved_social: r.social_links_moved.len() as u32,
            loser_token: r.loser_sync_token,
        })
    }

    pub async fn admin_gateways(&self, viewer: &Viewer) -> BResult<Vec<Gateway>> {
        self.actor(viewer).await?;
        Ok(admin::list_gateways(&self.db).await?.into_iter().map(gateway_of).collect())
    }

    pub async fn admin_save_gateway(&self, viewer: &Viewer, input: GatewayInput) -> BResult<Gateway> {
        let (_, actor) = self.actor(viewer).await?;
        let info = match input.id {
            Some(id) => {
                let patch = admin::GatewayPatch {
                    host: Some(input.host),
                    port: Some(input.port.into()),
                    admin_port: Some(input.admin_port.into()),
                    secure: Some(input.secure),
                    enabled: Some(input.enabled),
                };
                admin::edit_gateway(&self.db, &actor, id, patch).await?
            }
            None => {
                let new = admin::NewGateway {
                    host: input.host,
                    port: input.port.into(),
                    admin_port: input.admin_port.into(),
                    secure: input.secure,
                    enabled: input.enabled,
                };
                admin::add_gateway(&self.db, &actor, new).await?
            }
        };
        Ok(gateway_of(info))
    }

    pub async fn admin_delete_gateway(&self, viewer: &Viewer, id: i64) -> BResult<()> {
        let (_, actor) = self.actor(viewer).await?;
        Ok(admin::remove_gateway(&self.db, &actor, id).await?)
    }

    pub async fn admin_probe_gateway(&self, viewer: &Viewer, id: i64) -> BResult<ProbeResult> {
        self.actor(viewer).await?;
        // FOLLOW-UP: admin::probe_gateway
        let g = gateway::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(CoreError::from)?
            .ok_or_else(BackendError::not_found)?;
        let client = tabby_core::gateways::GatewayClient::new(&self.settings.gateway_tls).map_err(CoreError::from)?;
        let start = Instant::now();
        let outcome = client.probe(&g).await;
        let millis = start.elapsed().as_millis() as u64;
        Ok(match outcome {
            Ok(()) => ProbeResult { ok: true, message: "Reachable".into(), millis },
            Err(e) => ProbeResult { ok: false, message: format!("{e:#}"), millis },
        })
    }

    pub async fn admin_versions(&self, viewer: &Viewer) -> BResult<Vec<AdminVersion>> {
        self.actor(viewer).await?;
        // Straight from storage: the catalog may be up to a minute stale
        let mut list: Vec<Version> = versions::list(&self.storage)
            .await?
            .into_iter()
            .map(|v| Version { version: v.version, plugins: v.plugins })
            .collect();
        logic::sort_versions(&mut list);
        Ok(list
            .into_iter()
            .map(|v| AdminVersion { version: v.version, plugins: v.plugins.len() as u32, size: None, installed_at: None })
            .collect())
    }

    /// Starts a background install and returns its job.
    pub async fn admin_install_version(&self, viewer: &Viewer, version: String) -> BResult<Job> {
        let (_, actor) = self.actor(viewer).await?;
        let version = version.trim().to_owned();
        versions::validate(&version)?;
        let job = {
            let mut jobs = self.jobs.lock().expect("jobs lock");
            if jobs.all.values().any(|j| j.version == version && j.state == JobState::Running) {
                return Err(BackendError::new(409, format!("{version} is already being installed.")));
            }
            jobs.next += 1;
            let job = Job {
                id: jobs.next,
                version: version.clone(),
                state: JobState::Running,
                progress: 0,
                message: "Downloading packages".into(),
            };
            jobs.all.insert(job.id, job.clone());
            job
        };
        let (db, storage, catalog, jobs) = (self.db.clone(), self.storage.clone(), self.catalog.clone(), self.jobs.clone());
        let registry = self.settings.npm_registry.clone();
        let id = job.id;
        tokio::spawn(async move {
            let result = versions::add(&storage, &registry, &version).await;
            let (state, message) = match result {
                Ok(()) => {
                    catalog.invalidate().await;
                    // FOLLOW-UP: admin::install_version, which audits itself
                    let detail = json!({"version": version});
                    if let Err(e) = audit::record(&db, &actor, "version.install", "version", Some(version.clone()), detail).await {
                        tracing::error!("auditing version.install: {e}");
                    }
                    (JobState::Done, "Installed".to_owned())
                }
                Err(e) => {
                    tracing::warn!("installing {version}: {e}");
                    (JobState::Failed, BackendError::from(e).message)
                }
            };
            if let Some(j) = jobs.lock().expect("jobs lock").all.get_mut(&id) {
                j.state = state;
                j.progress = 100;
                j.message = message;
            }
        });
        Ok(job)
    }

    pub async fn admin_job(&self, viewer: &Viewer, id: i64) -> BResult<Job> {
        self.actor(viewer).await?;
        self.jobs.lock().expect("jobs lock").all.get(&id).cloned().ok_or_else(BackendError::not_found)
    }

    pub async fn admin_delete_version(&self, viewer: &Viewer, version: String) -> BResult<()> {
        let (_, actor) = self.actor(viewer).await?;
        versions::validate(&version)?;
        if !versions::remove(&self.storage, &version).await? {
            return Err(BackendError::not_found());
        }
        self.catalog.invalidate().await;
        // FOLLOW-UP: admin::remove_version
        audit::record(&self.db, &actor, "version.remove", "version", Some(version.clone()), json!({"version": version}))
            .await?;
        Ok(())
    }

    /// Newest first. `actor` is a username or `cli`; `action` an exact name or a prefix ending in `.`.
    pub async fn admin_audit(&self, viewer: &Viewer, actor: String, action: String, page: u32) -> BResult<Page<AuditEntry>> {
        self.actor(viewer).await?;
        let mut filter = AuditFilter {
            action: Some(action.trim().to_owned()).filter(|a| !a.is_empty()),
            ..Default::default()
        };
        match actor.trim() {
            "" => {}
            "cli" => filter.actor_kind = Some(ActorKind::Cli),
            name => match admin::find_user(&self.db, name).await {
                Ok(u) => filter.actor_id = Some(u.id),
                Err(CoreError::NotFound) => return Ok(Page { items: vec![], page: 1, pages: 1, total: 0 }),
                Err(e) => return Err(e.into()),
            },
        }
        let p = audit::list(&self.db, &filter, admin::PageRequest::new(page.into(), PAGE_SIZE)).await?;
        Ok(page_of(p, |e| AuditEntry {
            id: e.id,
            at: drf_datetime(&e.at),
            actor: e.actor_name.or_else(|| (e.actor_kind == "cli").then(|| "cli".to_owned())),
            actor_kind: e.actor_kind,
            action: e.action,
            target_type: e.target_type,
            target_id: e.target_id.unwrap_or_default(),
            detail: e.detail,
        }))
    }

    async fn record(&self, actor: &Actor, action: &str, target_type: &str, target_id: i64, detail: Value) -> BResult<()> {
        Ok(audit::record(&self.db, actor, action, target_type, Some(target_id.to_string()), detail).await?)
    }
}

fn public_config(c: tabby_core::entities::config::Model) -> Config {
    Config {
        id: c.id,
        name: c.name,
        last_used_with_version: c.last_used_with_version,
        created_at: drf_datetime(&c.created_at),
        modified_at: drf_datetime(&c.modified_at),
    }
}

fn admin_user(s: admin::UserSummary) -> AdminUser {
    AdminUser {
        id: s.id,
        username: s.username,
        email: s.email,
        is_active: s.is_active,
        is_staff: s.is_staff,
        is_superuser: s.is_superuser,
        force_pro: s.force_pro,
        date_joined: drf_datetime(&s.date_joined),
        last_login: s.last_login.as_ref().map(drf_datetime),
        config_count: s.configs as u32,
    }
}

fn page_of<T, U>(p: admin::Page<T>, f: impl FnMut(T) -> U) -> Page<U> {
    let pages = p.pages().max(1) as u32;
    Page { page: p.page as u32, pages, total: p.total, items: p.items.into_iter().map(f).collect() }
}

fn limit_of(n: Option<i32>) -> Option<u32> {
    n.map(|n| u32::try_from(n).unwrap_or(0))
}

fn reason_text(r: &Reason) -> String {
    match r {
        Reason::Default => "default".into(),
        Reason::Rule(rule) => format!("{} #{}", rule.kind.name(), rule.id),
        Reason::Grant { .. } => "manual grant".into(),
    }
}

/// The rule's parameters as the form shows them: its JSON without the `kind` tag.
fn role_rule(r: roles::Rule) -> RoleRule {
    let mut params = serde_json::to_value(&r.kind).unwrap_or(Value::Null);
    if let Some(o) = params.as_object_mut() {
        o.remove("kind");
    }
    RoleRule { id: r.id, kind: r.kind.name().into(), params }
}

fn rule_kind(kind: &str, params: &str) -> BResult<RuleKind> {
    let mut v: Value = if params.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(params).map_err(|e| BackendError::new(400, format!("Parameters aren't valid JSON: {e}")))?
    };
    let o = v.as_object_mut().ok_or_else(|| BackendError::new(400, "Parameters must be a JSON object."))?;
    o.insert("kind".into(), Value::String(kind.trim().to_owned()));
    serde_json::from_value(v).map_err(|e| BackendError::new(400, format!("Parameters don't fit {kind}: {e}")))
}

fn role_of(r: roles::role::Model, rules: Vec<RoleRule>, grants: Vec<RoleGrant>) -> Role {
    Role {
        id: r.id,
        name: r.name,
        description: r.description,
        max_connections: limit_of(r.max_connections),
        upgrade_text: r.upgrade_text,
        upgrade_url: Some(r.upgrade_url).filter(|u| !u.trim().is_empty()),
        is_default: r.is_default,
        rules,
        grants,
    }
}

fn gateway_of(g: admin::GatewayInfo) -> Gateway {
    Gateway {
        id: g.id,
        host: g.host,
        port: u16::try_from(g.port).unwrap_or(0),
        admin_port: u16::try_from(g.admin_port).unwrap_or(0),
        enabled: g.enabled,
        secure: g.secure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_kind_takes_form_json() {
        let k = rule_kind("github_sponsor", r#"{"accounts":["Eugeny"],"min_monthly_usd":5}"#).unwrap();
        assert_eq!(k, RuleKind::GithubSponsor { accounts: vec!["Eugeny".into()], min_monthly_usd: 5 });
        assert_eq!(rule_kind("staff", "").unwrap(), RuleKind::Staff);
        assert_eq!(rule_kind("staff", "[]").unwrap_err().status, 400);
        assert_eq!(rule_kind("oidc_group", "{}").unwrap_err().status, 400);
    }

    #[test]
    fn role_rule_drops_the_tag() {
        let r = role_rule(roles::Rule {
            id: 3,
            role_id: 1,
            kind: RuleKind::OidcGroup { provider: "oidc".into(), group: "ops".into() },
        });
        assert_eq!(r.kind, "oidc_group");
        assert_eq!(r.params, json!({"provider": "oidc", "group": "ops"}));
    }

    #[test]
    fn core_errors_keep_their_status_and_hide_internals() {
        assert_eq!(BackendError::from(CoreError::NotFound).status, 404);
        assert_eq!(BackendError::from(CoreError::Forbidden).status, 403);
        let e = BackendError::from(CoreError::field("social", "This is your last way to log in."));
        assert_eq!((e.status, e.message.as_str()), (400, "This is your last way to log in."));
        let e = BackendError::from(CoreError::Other(anyhow::anyhow!("db password=hunter2")));
        assert_eq!(e.status, 500);
        assert!(!e.message.contains("hunter2"));
    }
}
