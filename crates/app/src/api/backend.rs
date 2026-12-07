//! Every server-side call the UI makes, in one place. Today an in-memory fake; each body says which `tabby_core`
//! service replaces it (`// MERGE:`). Signatures are the contract: the server functions in `api` only call these.
//!
//! Callers are identified by [`Viewer`], which the server builds from a **session** only (never a sync token),
//! so a leaked token can't drive the UI or the admin zone (plan §3.7, §4.3).
use std::collections::BTreeMap;
use std::sync::Mutex;

use chrono::Utc;
use serde_json::json;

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
        BackendError {
            status,
            message: message.into(),
        }
    }
    fn forbidden() -> Self {
        Self::new(403, "You do not have permission to perform this action.")
    }
    fn not_logged_in() -> Self {
        Self::new(403, "Authentication credentials were not provided.")
    }
    fn not_found() -> Self {
        Self::new(404, "Not found.")
    }
}

pub type BResult<T> = Result<T, BackendError>;

pub const PAGE_SIZE: usize = 50;

// ----- fake storage -----

#[derive(Clone)]
struct FakeUser {
    id: i64,
    username: String,
    email: String,
    is_active: bool,
    is_staff: bool,
    is_superuser: bool,
    force_pro: bool,
    date_joined: String,
    last_login: Option<String>,
    active_config: Option<i64>,
    custom_connection_gateway: Option<String>,
    custom_connection_gateway_token: Option<String>,
    config_sync_token: String,
    github_username: Option<String>,
    social: Vec<SocialLink>,
}

#[derive(Clone)]
struct FakeConfig {
    id: i64,
    user_id: i64,
    name: String,
    content_len: u64,
    last_used_with_version: Option<String>,
    created_at: String,
    modified_at: String,
}

struct Fake {
    next_id: i64,
    users: Vec<FakeUser>,
    configs: Vec<FakeConfig>,
    versions: Vec<Version>,
    versions_hidden: bool,
    providers: usize,
    roles: Vec<Role>,
    gateways: Vec<Gateway>,
    jobs: BTreeMap<i64, Job>,
    audit: Vec<AuditEntry>,
}

/// What every server function holds. MERGE: replace `fake` with `db: DatabaseConnection`,
/// `settings: Arc<Settings>` and the service caches (versions, roles), built once in the server's `AppState`.
pub struct Backend {
    fake: Mutex<Fake>,
}

fn now() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
}

fn token(seed: i64) -> String {
    // Fake only; core makes real ones with `secrets.token_hex(64)` parity
    format!(
        "{:0128x}",
        (seed as u128).wrapping_mul(0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c834)
    )
}

const ALL_PROVIDERS: &[(&str, &str, &str, &str)] = &[
    ("github", "GitHub", "github", "btn-primary"),
    ("gitlab", "GitLab", "gitlab", "btn-warning"),
    ("google-oauth2", "Google", "google", "btn-secondary"),
    ("microsoft-graph", "Microsoft", "microsoft", "btn-light"),
    ("oidc", "SSO", "openid", "btn-info"),
];

impl Default for Backend {
    fn default() -> Self {
        Self::fake()
    }
}

impl Backend {
    /// Seeded demo data: `alice` (superuser), `dave` (GitHub, two configs), `dave.k` (dave's duplicate), `erin`.
    pub fn fake() -> Self {
        let t = "2026-11-02T09:14:00.000000Z".to_owned();
        let user = |id: i64, name: &str, email: &str| FakeUser {
            id,
            username: name.into(),
            email: email.into(),
            is_active: true,
            is_staff: false,
            is_superuser: false,
            force_pro: false,
            date_joined: t.clone(),
            last_login: Some(t.clone()),
            active_config: None,
            custom_connection_gateway: None,
            custom_connection_gateway_token: None,
            config_sync_token: token(id),
            github_username: None,
            social: vec![],
        };
        let mut alice = user(1, "alice", "alice@example.com");
        alice.is_staff = true;
        alice.is_superuser = true;
        alice.social.push(SocialLink {
            id: 1,
            provider: "oidc".into(),
            uid: "a1f3".into(),
            groups_refreshed_at: Some(t.clone()),
        });
        let mut dave = user(4, "dave", "dave@example.com");
        dave.github_username = Some("dave".into());
        dave.active_config = Some(11);
        dave.social.push(SocialLink {
            id: 2,
            provider: "github".into(),
            uid: "583231".into(),
            groups_refreshed_at: None,
        });
        let mut dave2 = user(5, "dave.k", "Dave@Example.com");
        dave2.social.push(SocialLink {
            id: 3,
            provider: "google-oauth2".into(),
            uid: "dave@example.com".into(),
            groups_refreshed_at: None,
        });
        let mut erin = user(6, "erin", "erin@example.com");
        erin.force_pro = true;
        let config = |id, user_id, name: &str, v: &str| FakeConfig {
            id,
            user_id,
            name: name.into(),
            content_len: 2048,
            last_used_with_version: Some(v.into()),
            created_at: t.clone(),
            modified_at: t.clone(),
        };
        let plugins = |v: &str| Version {
            version: v.into(),
            plugins: [
                "tabby-core",
                "tabby-settings",
                "tabby-terminal",
                "tabby-ssh",
                "tabby-community-color-schemes",
                "tabby-web",
            ]
            .map(String::from)
            .to_vec(),
        };
        let fake = Fake {
            next_id: 100,
            users: vec![alice, dave, dave2, erin],
            configs: vec![
                config(10, 1, "Unnamed config (2026-11-02)", "1.0.187-nightly.1"),
                config(11, 4, "Work", "1.0.187-nightly.1"),
                config(12, 4, "Home lab", "1.0.163"),
                config(13, 6, "Unnamed config (2026-11-02)", "1.0.187-nightly.1"),
            ],
            versions: vec![plugins("1.0.170"), plugins("1.0.187-nightly.1")],
            versions_hidden: false,
            providers: 3,
            roles: vec![
                Role {
                    id: 1,
                    name: "Everyone".into(),
                    description: "Applies to every visitor".into(),
                    max_connections: Some(3),
                    upgrade_text: String::new(),
                    upgrade_url: None,
                    is_default: true,
                    rules: vec![],
                    grants: vec![],
                },
                Role {
                    id: 2,
                    name: "Sponsor".into(),
                    description: "GitHub sponsors of the instance owner".into(),
                    max_connections: None,
                    upgrade_text: "Sponsor the instance owner on GitHub with $3/month or more."
                        .into(),
                    upgrade_url: Some("https://github.com/sponsors/Eugeny".into()),
                    is_default: false,
                    rules: vec![RoleRule {
                        id: 1,
                        kind: "github_sponsor".into(),
                        params: json!({"accounts": ["Eugeny"], "min_monthly_usd": 3}),
                    }],
                    grants: vec![],
                },
                Role {
                    id: 3,
                    name: "Power users".into(),
                    description: "IdP group tabby-power-users".into(),
                    max_connections: Some(10),
                    upgrade_text: "Ask IT to add you to tabby-power-users.".into(),
                    upgrade_url: None,
                    is_default: false,
                    rules: vec![RoleRule {
                        id: 2,
                        kind: "oidc_group".into(),
                        params: json!({"provider": "oidc", "group": "tabby-power-users"}),
                    }],
                    grants: vec![RoleGrant {
                        user_id: 6,
                        username: "erin".into(),
                        granted_by: Some("alice".into()),
                        granted_at: t.clone(),
                    }],
                },
            ],
            gateways: vec![
                Gateway {
                    id: 1,
                    host: "gw1.example.com".into(),
                    port: 1234,
                    admin_port: 1235,
                    enabled: true,
                    secure: true,
                },
                Gateway {
                    id: 2,
                    host: "gw2.example.com".into(),
                    port: 1234,
                    admin_port: 1235,
                    enabled: false,
                    secure: true,
                },
            ],
            jobs: BTreeMap::new(),
            audit: vec![AuditEntry {
                id: 1,
                at: t.clone(),
                actor: None,
                actor_kind: "cli".into(),
                action: "user.set_staff".into(),
                target_type: "user".into(),
                target_id: "1".into(),
                detail: json!({"is_staff": [false, true]}),
            }],
        };
        Backend {
            fake: Mutex::new(fake),
        }
    }

    #[doc(hidden)]
    /// Dev server scenarios only.
    pub fn dev_set_scenario(&self, versions: bool, providers: usize) {
        let mut f = self.fake.lock().unwrap();
        f.versions_hidden = !versions;
        f.providers = providers.min(ALL_PROVIDERS.len());
    }

    fn with<T>(&self, f: impl FnOnce(&mut Fake) -> T) -> T {
        f(&mut self.fake.lock().unwrap())
    }

    // ----- main view -----

    /// MERGE: call tabby_core::users (user by id + roles::resolve for limit/roles), configs::list, versions::list
    /// (cached, sorted with `logic::sort_versions`), oauth::providers, roles::offers.
    pub async fn session_state(&self, viewer: &Viewer) -> BResult<SessionState> {
        self.with(|f| {
            let user = viewer
                .user_id
                .and_then(|id| f.users.iter().find(|u| u.id == id && u.is_active))
                .cloned();
            let mut versions = if f.versions_hidden {
                vec![]
            } else {
                f.versions.clone()
            };
            logic::sort_versions(&mut versions);
            let configs = user
                .as_ref()
                .map(|u| {
                    f.configs
                        .iter()
                        .filter(|c| c.user_id == u.id)
                        .map(public_config)
                        .collect()
                })
                .unwrap_or_default();
            let limit = user
                .as_ref()
                .map(|u| connection_limit(f, u))
                .unwrap_or_else(|| default_limit(f));
            let offers = f
                .roles
                .iter()
                .filter(|r| !r.upgrade_text.is_empty())
                .map(|r| RoleOffer {
                    name: r.name.clone(),
                    max_connections: r.max_connections,
                    upgrade_text: r.upgrade_text.clone(),
                    upgrade_url: r.upgrade_url.clone(),
                })
                .collect::<Vec<_>>();
            Ok(SessionState {
                user: user.map(|u| public_user(f, &u)),
                configs,
                versions,
                connection_limit: limit,
                upgrade_offers: logic::raising_offers(limit, &offers),
                github_login: f.providers > 0,
            })
        })
    }

    /// MERGE: call tabby_core::oauth::providers(&settings).
    pub async fn providers(&self) -> Vec<Provider> {
        self.with(|f| {
            ALL_PROVIDERS[..f.providers]
                .iter()
                .map(|(id, name, icon, cls)| Provider {
                    id: (*id).into(),
                    name: (*name).into(),
                    icon: (*icon).into(),
                    cls: (*cls).into(),
                })
                .collect()
        })
    }

    /// Makes `id` the active config and records the version it now runs with.
    /// MERGE: call tabby_core::users::set_active_config (ownership-checked, B6) and configs::update
    /// (`last_used_with_version`) in one transaction.
    pub async fn select_config(
        &self,
        viewer: &Viewer,
        id: i64,
        version: Option<String>,
    ) -> BResult<Config> {
        let uid = viewer.user_id.ok_or_else(BackendError::not_logged_in)?;
        self.with(|f| {
            let c = f
                .configs
                .iter_mut()
                .find(|c| c.id == id && c.user_id == uid)
                .ok_or_else(BackendError::not_found)?;
            if version.is_some() {
                c.last_used_with_version = version;
                c.modified_at = now();
            }
            let out = public_config(c);
            if let Some(u) = f.users.iter_mut().find(|u| u.id == uid) {
                u.active_config = Some(id);
            }
            Ok(out)
        })
    }

    /// MERGE: call tabby_core::configs::create (default name `Unnamed config (YYYY-MM-DD)`, content `{}`).
    pub async fn create_config(&self, viewer: &Viewer, version: Option<String>) -> BResult<Config> {
        let uid = viewer.user_id.ok_or_else(BackendError::not_logged_in)?;
        self.with(|f| {
            f.next_id += 1;
            let c = FakeConfig {
                id: f.next_id,
                user_id: uid,
                name: format!("Unnamed config ({})", Utc::now().format("%Y-%m-%d")),
                content_len: 2,
                last_used_with_version: version,
                created_at: now(),
                modified_at: now(),
            };
            f.configs.push(c.clone());
            Ok(public_config(&c))
        })
    }

    /// Copies name (with " (copy)"), version and content server-side, so content never passes through Leptos.
    /// MERGE: call tabby_core::configs::duplicate (owner-scoped).
    pub async fn duplicate_config(&self, viewer: &Viewer, id: i64) -> BResult<Config> {
        let uid = viewer.user_id.ok_or_else(BackendError::not_logged_in)?;
        self.with(|f| {
            let src = f
                .configs
                .iter()
                .find(|c| c.id == id && c.user_id == uid)
                .cloned()
                .ok_or_else(BackendError::not_found)?;
            f.next_id += 1;
            let c = FakeConfig {
                id: f.next_id,
                name: format!("{} (copy)", src.name),
                created_at: now(),
                modified_at: now(),
                ..src
            };
            f.configs.push(c.clone());
            Ok(public_config(&c))
        })
    }

    /// MERGE: call tabby_core::configs::delete (owner-scoped; `active_config` is SET NULL by the FK).
    pub async fn delete_config(&self, viewer: &Viewer, id: i64) -> BResult<()> {
        let uid = viewer.user_id.ok_or_else(BackendError::not_logged_in)?;
        self.with(|f| {
            let before = f.configs.len();
            f.configs.retain(|c| !(c.id == id && c.user_id == uid));
            if f.configs.len() == before {
                return Err(BackendError::not_found());
            }
            for u in f.users.iter_mut().filter(|u| u.active_config == Some(id)) {
                u.active_config = None;
            }
            Ok(())
        })
    }

    /// Writes only the custom gateway pair (B5: the sync token is not writable here).
    /// MERGE: call tabby_core::users::update_gateway.
    pub async fn update_user(&self, viewer: &Viewer, update: UserUpdate) -> BResult<User> {
        let uid = viewer.user_id.ok_or_else(BackendError::not_logged_in)?;
        self.with(|f| {
            let u = f
                .users
                .iter_mut()
                .find(|u| u.id == uid)
                .ok_or_else(BackendError::not_logged_in)?;
            u.custom_connection_gateway = update.custom_connection_gateway;
            u.custom_connection_gateway_token = update.custom_connection_gateway_token;
            let u = u.clone();
            Ok(public_user(f, &u))
        })
    }

    /// MERGE: call tabby_core::users::regenerate_token (unique, B5).
    pub async fn regenerate_token(&self, viewer: &Viewer) -> BResult<String> {
        let uid = viewer.user_id.ok_or_else(BackendError::not_logged_in)?;
        self.with(|f| {
            f.next_id += 1;
            let t = token(f.next_id * 7919);
            let u = f
                .users
                .iter_mut()
                .find(|u| u.id == uid)
                .ok_or_else(BackendError::not_logged_in)?;
            u.config_sync_token = t.clone();
            Ok(t)
        })
    }

    // ----- admin zone -----

    /// The staff member behind an admin call, or 403. MERGE: call tabby_core::admin::require_staff.
    pub async fn admin_me(&self, viewer: &Viewer) -> BResult<AdminUser> {
        self.with(|f| staff(f, viewer).map(|u| admin_user(f, &u)))
    }

    /// MERGE: call tabby_core::admin::list_users(q, page).
    pub async fn admin_users(
        &self,
        viewer: &Viewer,
        q: String,
        page: u32,
    ) -> BResult<Page<AdminUser>> {
        self.with(|f| {
            staff(f, viewer)?;
            let q = q.trim().to_lowercase();
            let rows: Vec<_> = f
                .users
                .iter()
                .filter(|u| {
                    q.is_empty()
                        || u.username.to_lowercase().contains(&q)
                        || u.email.to_lowercase().contains(&q)
                })
                .map(|u| admin_user(f, u))
                .collect();
            Ok(paginate(rows, page))
        })
    }

    /// MERGE: call tabby_core::admin::user_detail (+ roles::explain).
    pub async fn admin_user(&self, viewer: &Viewer, id: i64) -> BResult<AdminUserDetail> {
        self.with(|f| {
            staff(f, viewer)?;
            let u = f
                .users
                .iter()
                .find(|u| u.id == id)
                .cloned()
                .ok_or_else(BackendError::not_found)?;
            let configs = f
                .configs
                .iter()
                .filter(|c| c.user_id == id)
                .map(|c| AdminConfig {
                    id: c.id,
                    name: c.name.clone(),
                    size: c.content_len,
                    last_used_with_version: c.last_used_with_version.clone(),
                    created_at: c.created_at.clone(),
                    modified_at: c.modified_at.clone(),
                })
                .collect();
            Ok(AdminUserDetail {
                user: admin_user(f, &u),
                custom_connection_gateway: u.custom_connection_gateway.clone(),
                has_gateway_token: u.custom_connection_gateway_token.is_some(),
                social: u.social.clone(),
                configs,
                roles: effective_roles(f, &u),
                connection_limit: connection_limit(f, &u),
            })
        })
    }

    /// Staff flags need a superuser. MERGE: call tabby_core::admin::update_user (audited).
    pub async fn admin_update_user(
        &self,
        viewer: &Viewer,
        id: i64,
        patch: AdminUserPatch,
    ) -> BResult<AdminUser> {
        self.with(|f| {
            let actor = staff(f, viewer)?;
            if (patch.is_staff.is_some() || patch.is_superuser.is_some()) && !actor.is_superuser {
                return Err(BackendError::new(
                    403,
                    "Changing staff flags needs a superuser.",
                ));
            }
            let u = f
                .users
                .iter_mut()
                .find(|u| u.id == id)
                .ok_or_else(BackendError::not_found)?;
            let mut detail = serde_json::Map::new();
            let mut flag = |name: &str, field: &mut bool, new: Option<bool>| {
                if let Some(new) = new.filter(|n| n != field) {
                    detail.insert(name.into(), json!([*field, new]));
                    *field = new;
                }
            };
            flag("is_active", &mut u.is_active, patch.is_active);
            flag("is_staff", &mut u.is_staff, patch.is_staff);
            flag("is_superuser", &mut u.is_superuser, patch.is_superuser);
            flag("force_pro", &mut u.force_pro, patch.force_pro);
            if let Some(gw) = patch.custom_connection_gateway {
                detail.insert("custom_connection_gateway".into(), json!("changed"));
                if gw.is_none() {
                    u.custom_connection_gateway_token = None;
                }
                u.custom_connection_gateway = gw;
            }
            if let Some(t) = patch.custom_connection_gateway_token {
                detail.insert("custom_connection_gateway_token".into(), json!("changed"));
                u.custom_connection_gateway_token = t;
            }
            let u = u.clone();
            audit(
                f,
                &actor,
                "user.update",
                "user",
                id,
                serde_json::Value::Object(detail),
            );
            Ok(admin_user(f, &u))
        })
    }

    /// Returns the new token for the admin to pass on. MERGE: call tabby_core::admin::regenerate_token (audited).
    pub async fn admin_regenerate_token(&self, viewer: &Viewer, id: i64) -> BResult<String> {
        self.with(|f| {
            let actor = staff(f, viewer)?;
            f.next_id += 1;
            let t = token(f.next_id * 104_729);
            let u = f
                .users
                .iter_mut()
                .find(|u| u.id == id)
                .ok_or_else(BackendError::not_found)?;
            u.config_sync_token = t.clone();
            audit(f, &actor, "user.regenerate_token", "user", id, json!({}));
            Ok(t)
        })
    }

    /// `confirm` must equal the username. MERGE: call tabby_core::admin::delete_user (audited).
    pub async fn admin_delete_user(
        &self,
        viewer: &Viewer,
        id: i64,
        confirm: String,
    ) -> BResult<()> {
        self.with(|f| {
            let actor = staff(f, viewer)?;
            let u = f
                .users
                .iter()
                .find(|u| u.id == id)
                .cloned()
                .ok_or_else(BackendError::not_found)?;
            if u.username != confirm {
                return Err(BackendError::new(400, "Type the username to confirm."));
            }
            if u.id == actor.id {
                return Err(BackendError::new(400, "You can't delete yourself."));
            }
            f.users.retain(|x| x.id != id);
            f.configs.retain(|c| c.user_id != id);
            audit(
                f,
                &actor,
                "user.delete",
                "user",
                id,
                json!({"username": u.username}),
            );
            Ok(())
        })
    }

    /// Refused when it's the user's last way to log in. MERGE: call tabby_core::admin::delete_social (audited).
    pub async fn admin_delete_social(
        &self,
        viewer: &Viewer,
        user_id: i64,
        social_id: i64,
    ) -> BResult<()> {
        self.with(|f| {
            let actor = staff(f, viewer)?;
            let u = f
                .users
                .iter_mut()
                .find(|u| u.id == user_id)
                .ok_or_else(BackendError::not_found)?;
            if !u.social.iter().any(|s| s.id == social_id) {
                return Err(BackendError::not_found());
            }
            if u.social.len() == 1 {
                return Err(BackendError::new(
                    400,
                    "This is the user's last way to log in.",
                ));
            }
            u.social.retain(|s| s.id != social_id);
            audit(
                f,
                &actor,
                "social.delete",
                "user",
                user_id,
                json!({"social_id": social_id}),
            );
            Ok(())
        })
    }

    /// MERGE: call tabby_core::admin::delete_config (audited).
    pub async fn admin_delete_config(&self, viewer: &Viewer, id: i64) -> BResult<()> {
        self.with(|f| {
            let actor = staff(f, viewer)?;
            let before = f.configs.len();
            f.configs.retain(|c| c.id != id);
            if before == f.configs.len() {
                return Err(BackendError::not_found());
            }
            audit(f, &actor, "config.delete", "config", id, json!({}));
            Ok(())
        })
    }

    /// MERGE: call tabby_core::roles::list (with rules and grants).
    pub async fn admin_roles(&self, viewer: &Viewer) -> BResult<Vec<Role>> {
        self.with(|f| {
            staff(f, viewer)?;
            Ok(f.roles.clone())
        })
    }

    /// Superuser only; exactly one default. MERGE: call tabby_core::roles::save (audited).
    pub async fn admin_save_role(&self, viewer: &Viewer, input: RoleInput) -> BResult<Role> {
        self.with(|f| {
            let actor = superuser(f, viewer)?;
            let name = input.name.trim().to_owned();
            if name.is_empty() {
                return Err(BackendError::new(400, "A role needs a name."));
            }
            if f.roles
                .iter()
                .any(|r| r.name == name && Some(r.id) != input.id)
            {
                return Err(BackendError::new(400, "A role with this name exists."));
            }
            if input.is_default {
                f.roles.iter_mut().for_each(|r| r.is_default = false);
            }
            let id = match input.id {
                Some(id) => id,
                None => {
                    f.next_id += 1;
                    f.roles.push(Role {
                        id: f.next_id,
                        name: String::new(),
                        description: String::new(),
                        max_connections: None,
                        upgrade_text: String::new(),
                        upgrade_url: None,
                        is_default: false,
                        rules: vec![],
                        grants: vec![],
                    });
                    f.next_id
                }
            };
            let r = f
                .roles
                .iter_mut()
                .find(|r| r.id == id)
                .ok_or_else(BackendError::not_found)?;
            r.name = name;
            r.description = input.description;
            r.max_connections = input.max_connections;
            r.upgrade_text = input.upgrade_text;
            r.upgrade_url = input.upgrade_url.filter(|u| !u.trim().is_empty());
            r.is_default = input.is_default || r.is_default;
            let r = r.clone();
            if !f.roles.iter().any(|r| r.is_default) {
                f.roles[0].is_default = true;
            }
            audit(
                f,
                &actor,
                "role.save",
                "role",
                id,
                json!({"max_connections": r.max_connections}),
            );
            Ok(r)
        })
    }

    /// The default role can't go. MERGE: call tabby_core::roles::delete (audited).
    pub async fn admin_delete_role(&self, viewer: &Viewer, id: i64) -> BResult<()> {
        self.with(|f| {
            let actor = superuser(f, viewer)?;
            let r = f
                .roles
                .iter()
                .find(|r| r.id == id)
                .ok_or_else(BackendError::not_found)?;
            if r.is_default {
                return Err(BackendError::new(
                    400,
                    "Make another role the default first.",
                ));
            }
            f.roles.retain(|r| r.id != id);
            audit(f, &actor, "role.delete", "role", id, json!({}));
            Ok(())
        })
    }

    /// `params` is JSON as typed in the form. MERGE: call tabby_core::roles::add_rule (validates per kind, audited).
    pub async fn admin_add_rule(
        &self,
        viewer: &Viewer,
        role_id: i64,
        kind: String,
        params: String,
    ) -> BResult<RoleRule> {
        self.with(|f| {
            let actor = superuser(f, viewer)?;
            let params = parse_rule(&kind, &params)?;
            f.next_id += 1;
            let rule = RoleRule {
                id: f.next_id,
                kind,
                params,
            };
            let r = f
                .roles
                .iter_mut()
                .find(|r| r.id == role_id)
                .ok_or_else(BackendError::not_found)?;
            r.rules.push(rule.clone());
            audit(
                f,
                &actor,
                "role.rule_add",
                "role",
                role_id,
                json!({"kind": rule.kind}),
            );
            Ok(rule)
        })
    }

    /// MERGE: call tabby_core::roles::remove_rule (audited).
    pub async fn admin_remove_rule(&self, viewer: &Viewer, rule_id: i64) -> BResult<()> {
        self.with(|f| {
            let actor = superuser(f, viewer)?;
            let role = f
                .roles
                .iter_mut()
                .find(|r| r.rules.iter().any(|x| x.id == rule_id))
                .ok_or_else(BackendError::not_found)?;
            role.rules.retain(|x| x.id != rule_id);
            let role_id = role.id;
            audit(
                f,
                &actor,
                "role.rule_remove",
                "role",
                role_id,
                json!({"rule_id": rule_id}),
            );
            Ok(())
        })
    }

    /// Usernames the rule would match, before saving it. MERGE: call tabby_core::roles::preview_rule.
    pub async fn admin_preview_rule(
        &self,
        viewer: &Viewer,
        kind: String,
        params: String,
    ) -> BResult<Vec<String>> {
        self.with(|f| {
            staff(f, viewer)?;
            parse_rule(&kind, &params)?;
            Ok(f.users
                .iter()
                .filter(|u| match kind.as_str() {
                    "staff" => u.is_staff,
                    "logged_in" => true,
                    "github_sponsor" => u.github_username.is_some() && u.force_pro,
                    _ => u.social.iter().any(|s| s.groups_refreshed_at.is_some()),
                })
                .map(|u| u.username.clone())
                .collect())
        })
    }

    /// MERGE: call tabby_core::roles::grant (audited).
    pub async fn admin_grant(
        &self,
        viewer: &Viewer,
        role_id: i64,
        username: String,
    ) -> BResult<RoleGrant> {
        self.with(|f| {
            let actor = superuser(f, viewer)?;
            let u = f
                .users
                .iter()
                .find(|u| u.username == username.trim())
                .cloned()
                .ok_or_else(|| BackendError::new(404, "No such user."))?;
            let grant = RoleGrant {
                user_id: u.id,
                username: u.username.clone(),
                granted_by: Some(actor.username.clone()),
                granted_at: now(),
            };
            let r = f
                .roles
                .iter_mut()
                .find(|r| r.id == role_id)
                .ok_or_else(BackendError::not_found)?;
            if r.grants.iter().any(|g| g.user_id == u.id) {
                return Err(BackendError::new(400, "Already granted."));
            }
            r.grants.push(grant.clone());
            audit(
                f,
                &actor,
                "role.grant",
                "role",
                role_id,
                json!({"user_id": u.id}),
            );
            Ok(grant)
        })
    }

    /// MERGE: call tabby_core::roles::revoke (audited).
    pub async fn admin_revoke(&self, viewer: &Viewer, role_id: i64, user_id: i64) -> BResult<()> {
        self.with(|f| {
            let actor = superuser(f, viewer)?;
            let r = f
                .roles
                .iter_mut()
                .find(|r| r.id == role_id)
                .ok_or_else(BackendError::not_found)?;
            r.grants.retain(|g| g.user_id != user_id);
            audit(
                f,
                &actor,
                "role.revoke",
                "role",
                role_id,
                json!({"user_id": user_id}),
            );
            Ok(())
        })
    }

    /// MERGE: call tabby_core::admin::duplicates (same verified email, or same name on one provider).
    pub async fn admin_duplicates(&self, viewer: &Viewer) -> BResult<Vec<DuplicatePair>> {
        self.with(|f| {
            staff(f, viewer)?;
            let mut out = vec![];
            for (i, a) in f.users.iter().enumerate() {
                for b in &f.users[i + 1..] {
                    if !a.email.is_empty() && a.email.trim().eq_ignore_ascii_case(b.email.trim()) {
                        out.push(DuplicatePair {
                            a: admin_user(f, a),
                            b: admin_user(f, b),
                            reason: format!("same email {}", a.email.to_lowercase()),
                        });
                    }
                }
            }
            Ok(out)
        })
    }

    /// MERGE: call tabby_core::admin::merge(loser, survivor) (§3.4 step 5, audited).
    pub async fn admin_merge(
        &self,
        viewer: &Viewer,
        loser: i64,
        survivor: i64,
    ) -> BResult<MergeResult> {
        self.with(|f| {
            let actor = staff(f, viewer)?;
            if loser == survivor {
                return Err(BackendError::new(400, "Pick two different users."));
            }
            let l = f
                .users
                .iter()
                .find(|u| u.id == loser)
                .cloned()
                .ok_or_else(BackendError::not_found)?;
            if !f.users.iter().any(|u| u.id == survivor) {
                return Err(BackendError::not_found());
            }
            let mut moved_configs = 0;
            for c in f.configs.iter_mut().filter(|c| c.user_id == loser) {
                c.user_id = survivor;
                moved_configs += 1;
            }
            let s = f
                .users
                .iter_mut()
                .find(|u| u.id == survivor)
                .ok_or_else(BackendError::not_found)?;
            s.social.extend(l.social.iter().cloned());
            if s.active_config.is_none() {
                s.active_config = l.active_config;
            }
            f.users.retain(|u| u.id != loser);
            audit(
                f,
                &actor,
                "user.merge",
                "user",
                survivor,
                json!({"loser": loser}),
            );
            Ok(MergeResult {
                survivor_id: survivor,
                moved_configs,
                moved_social: l.social.len() as u32,
                loser_token: l.config_sync_token,
            })
        })
    }

    /// MERGE: call tabby_core::gateways::list.
    pub async fn admin_gateways(&self, viewer: &Viewer) -> BResult<Vec<Gateway>> {
        self.with(|f| {
            staff(f, viewer)?;
            Ok(f.gateways.clone())
        })
    }

    /// MERGE: call tabby_core::gateways::save (audited).
    pub async fn admin_save_gateway(
        &self,
        viewer: &Viewer,
        input: GatewayInput,
    ) -> BResult<Gateway> {
        self.with(|f| {
            let actor = staff(f, viewer)?;
            let host = input.host.trim().to_owned();
            if host.is_empty() || host.contains('/') {
                return Err(BackendError::new(
                    400,
                    "Enter a host name, without a scheme or path.",
                ));
            }
            let id = input.id.unwrap_or_else(|| {
                f.next_id += 1;
                f.next_id
            });
            let gw = Gateway {
                id,
                host,
                port: input.port,
                admin_port: input.admin_port,
                enabled: input.enabled,
                secure: input.secure,
            };
            match f.gateways.iter_mut().find(|g| g.id == id) {
                Some(g) => *g = gw.clone(),
                None => f.gateways.push(gw.clone()),
            }
            audit(
                f,
                &actor,
                "gateway.save",
                "gateway",
                id,
                json!({"enabled": gw.enabled}),
            );
            Ok(gw)
        })
    }

    /// MERGE: call tabby_core::gateways::delete (audited).
    pub async fn admin_delete_gateway(&self, viewer: &Viewer, id: i64) -> BResult<()> {
        self.with(|f| {
            let actor = staff(f, viewer)?;
            f.gateways.retain(|g| g.id != id);
            audit(f, &actor, "gateway.delete", "gateway", id, json!({}));
            Ok(())
        })
    }

    /// TLS + websocket connect only, no token issued. MERGE: call tabby_core::gateways::probe.
    pub async fn admin_probe_gateway(&self, viewer: &Viewer, id: i64) -> BResult<ProbeResult> {
        self.with(|f| {
            staff(f, viewer)?;
            let g = f
                .gateways
                .iter()
                .find(|g| g.id == id)
                .ok_or_else(BackendError::not_found)?;
            Ok(if g.enabled {
                ProbeResult {
                    ok: true,
                    message: format!("TLS and websocket OK at wss://{}:{}", g.host, g.admin_port),
                    millis: 42,
                }
            } else {
                ProbeResult {
                    ok: false,
                    message: format!("Connection refused by {}:{}", g.host, g.admin_port),
                    millis: 5000,
                }
            })
        })
    }

    /// MERGE: call tabby_core::versions::list_detailed (size and install date from storage).
    pub async fn admin_versions(&self, viewer: &Viewer) -> BResult<Vec<AdminVersion>> {
        self.with(|f| {
            staff(f, viewer)?;
            let mut v = f.versions.clone();
            logic::sort_versions(&mut v);
            Ok(v.into_iter()
                .map(|v| AdminVersion {
                    version: v.version,
                    plugins: v.plugins.len() as u32,
                    size: Some(48_200_000),
                    installed_at: Some("2026-11-02T09:14:00.000000Z".into()),
                })
                .collect())
        })
    }

    /// Starts a background install and returns its job. MERGE: call tabby_core::versions::install (job registry).
    pub async fn admin_install_version(&self, viewer: &Viewer, version: String) -> BResult<Job> {
        self.with(|f| {
            let actor = staff(f, viewer)?;
            let version = version.trim().to_owned();
            if semver::Version::parse(&version).is_err() {
                return Err(BackendError::new(400, "Not a semver version."));
            }
            f.next_id += 1;
            let job = Job {
                id: f.next_id,
                version: version.clone(),
                state: JobState::Running,
                progress: 0,
                message: "Downloading packages".into(),
            };
            f.jobs.insert(job.id, job.clone());
            audit(
                f,
                &actor,
                "version.install",
                "version",
                0,
                json!({"version": version}),
            );
            Ok(job)
        })
    }

    /// MERGE: call tabby_core::versions::job(id).
    pub async fn admin_job(&self, viewer: &Viewer, id: i64) -> BResult<Job> {
        self.with(|f| {
            staff(f, viewer)?;
            // The fake advances a quarter per poll so the UI's progress bar can be seen moving
            let job = f.jobs.get_mut(&id).ok_or_else(BackendError::not_found)?;
            if job.state == JobState::Running {
                job.progress = (job.progress + 25).min(100);
                if job.progress == 100 {
                    job.state = JobState::Done;
                    job.message = "Installed".into();
                }
            }
            let job = job.clone();
            if job.state == JobState::Done && !f.versions.iter().any(|v| v.version == job.version) {
                let plugins = f
                    .versions
                    .first()
                    .map(|v| v.plugins.clone())
                    .unwrap_or_default();
                f.versions.push(Version {
                    version: job.version.clone(),
                    plugins,
                });
            }
            Ok(job)
        })
    }

    /// MERGE: call tabby_core::versions::remove (audited).
    pub async fn admin_delete_version(&self, viewer: &Viewer, version: String) -> BResult<()> {
        self.with(|f| {
            let actor = staff(f, viewer)?;
            f.versions.retain(|v| v.version != version);
            audit(
                f,
                &actor,
                "version.delete",
                "version",
                0,
                json!({"version": version}),
            );
            Ok(())
        })
    }

    /// Newest first. MERGE: call tabby_core::audit::list(actor, action, page).
    pub async fn admin_audit(
        &self,
        viewer: &Viewer,
        actor: String,
        action: String,
        page: u32,
    ) -> BResult<Page<AuditEntry>> {
        self.with(|f| {
            staff(f, viewer)?;
            let (actor, action) = (actor.trim().to_lowercase(), action.trim().to_lowercase());
            let rows: Vec<_> = f
                .audit
                .iter()
                .rev()
                .filter(|e| {
                    actor.is_empty()
                        || e.actor
                            .as_deref()
                            .is_some_and(|a| a.to_lowercase().contains(&actor))
                })
                .filter(|e| action.is_empty() || e.action.contains(&action))
                .cloned()
                .collect();
            Ok(paginate(rows, page))
        })
    }
}

fn staff(f: &Fake, viewer: &Viewer) -> BResult<FakeUser> {
    let id = viewer.user_id.ok_or_else(BackendError::not_logged_in)?;
    f.users
        .iter()
        .find(|u| u.id == id && u.is_active && u.is_staff)
        .cloned()
        .ok_or_else(BackendError::forbidden)
}

fn superuser(f: &Fake, viewer: &Viewer) -> BResult<FakeUser> {
    let u = staff(f, viewer)?;
    if u.is_superuser {
        Ok(u)
    } else {
        Err(BackendError::new(403, "Changing roles needs a superuser."))
    }
}

fn audit(
    f: &mut Fake,
    actor: &FakeUser,
    action: &str,
    target_type: &str,
    target_id: i64,
    detail: serde_json::Value,
) {
    f.next_id += 1;
    f.audit.push(AuditEntry {
        id: f.next_id,
        at: now(),
        actor: Some(actor.username.clone()),
        actor_kind: "web".into(),
        action: action.into(),
        target_type: target_type.into(),
        target_id: target_id.to_string(),
        detail,
    });
}

fn parse_rule(kind: &str, params: &str) -> BResult<serde_json::Value> {
    let v: serde_json::Value = if params.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(params)
            .map_err(|e| BackendError::new(400, format!("Parameters aren't JSON: {e}")))?
    };
    let need = |key: &str| {
        v.get(key)
            .is_some()
            .then_some(())
            .ok_or_else(|| BackendError::new(400, format!("{kind} needs \"{key}\"")))
    };
    match kind {
        "github_sponsor" => need("accounts")?,
        "oidc_group" => {
            need("provider")?;
            need("group")?
        }
        "staff" | "logged_in" => {}
        _ => return Err(BackendError::new(400, "Unknown rule kind.")),
    }
    Ok(v)
}

fn paginate<T>(rows: Vec<T>, page: u32) -> Page<T> {
    let total = rows.len() as u64;
    let pages = rows.len().div_ceil(PAGE_SIZE).max(1) as u32;
    let page = page.clamp(1, pages);
    let items = rows
        .into_iter()
        .skip((page as usize - 1) * PAGE_SIZE)
        .take(PAGE_SIZE)
        .collect();
    Page {
        items,
        page,
        pages,
        total,
    }
}

fn public_config(c: &FakeConfig) -> Config {
    Config {
        id: c.id,
        name: c.name.clone(),
        last_used_with_version: c.last_used_with_version.clone(),
        created_at: c.created_at.clone(),
        modified_at: c.modified_at.clone(),
    }
}

fn admin_user(f: &Fake, u: &FakeUser) -> AdminUser {
    AdminUser {
        id: u.id,
        username: u.username.clone(),
        email: u.email.clone(),
        is_active: u.is_active,
        is_staff: u.is_staff,
        is_superuser: u.is_superuser,
        force_pro: u.force_pro,
        date_joined: u.date_joined.clone(),
        last_login: u.last_login.clone(),
        config_count: f.configs.iter().filter(|c| c.user_id == u.id).count() as u32,
    }
}

fn default_limit(f: &Fake) -> Option<u32> {
    f.roles
        .iter()
        .find(|r| r.is_default)
        .and_then(|r| r.max_connections)
}

fn effective_roles(f: &Fake, u: &FakeUser) -> Vec<EffectiveRole> {
    let mut out = vec![];
    for r in &f.roles {
        let source = if r.is_default {
            Some("default".to_owned())
        } else if r.grants.iter().any(|g| g.user_id == u.id) {
            Some("manual grant".to_owned())
        } else {
            r.rules
                .iter()
                .find(|rule| match rule.kind.as_str() {
                    "staff" => u.is_staff,
                    "logged_in" => true,
                    _ => false,
                })
                .map(|rule| format!("{} #{}", rule.kind, rule.id))
        };
        if let Some(source) = source {
            out.push(EffectiveRole {
                role_id: r.id,
                name: r.name.clone(),
                max_connections: r.max_connections,
                source,
            });
        }
    }
    out
}

/// The most generous role wins; any unlimited one makes it unlimited (§3.9).
fn connection_limit(f: &Fake, u: &FakeUser) -> Option<u32> {
    let roles = effective_roles(f, u);
    if roles.iter().any(|r| r.max_connections.is_none()) {
        return None;
    }
    roles.iter().filter_map(|r| r.max_connections).max()
}

fn public_user(f: &Fake, u: &FakeUser) -> User {
    let limit = connection_limit(f, u);
    User {
        id: u.id,
        username: u.username.clone(),
        active_config: u.active_config,
        custom_connection_gateway: u.custom_connection_gateway.clone(),
        custom_connection_gateway_token: u.custom_connection_gateway_token.clone(),
        config_sync_token: u.config_sync_token.clone(),
        is_pro: limit.is_none(),
        is_sponsor: false,
        github_username: u.github_username.clone(),
        is_staff: u.is_staff,
        roles: effective_roles(f, u).into_iter().map(|r| r.name).collect(),
        connection_limit: limit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run<T>(fut: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(fut)
    }

    const ALICE: Viewer = Viewer { user_id: Some(1) };
    const DAVE: Viewer = Viewer { user_id: Some(4) };

    #[test]
    fn configs_are_owner_scoped() {
        let b = Backend::fake();
        run(async {
            assert_eq!(b.delete_config(&DAVE, 10).await.unwrap_err().status, 404);
            assert_eq!(
                b.select_config(&DAVE, 13, None).await.unwrap_err().status,
                404
            );
            assert!(
                b.select_config(&DAVE, 12, Some("1.0.170".into()))
                    .await
                    .is_ok()
            );
        });
    }

    #[test]
    fn admin_refused_for_non_staff_and_anonymous() {
        let b = Backend::fake();
        run(async {
            assert_eq!(
                b.admin_users(&DAVE, String::new(), 1)
                    .await
                    .unwrap_err()
                    .status,
                403
            );
            assert_eq!(
                b.admin_users(&Viewer::default(), String::new(), 1)
                    .await
                    .unwrap_err()
                    .status,
                403
            );
            assert_eq!(
                b.admin_users(&ALICE, String::new(), 1).await.unwrap().total,
                4
            );
        });
    }

    #[test]
    fn delete_user_needs_typed_username_and_is_audited() {
        let b = Backend::fake();
        run(async {
            assert_eq!(
                b.admin_delete_user(&ALICE, 6, "eri".into())
                    .await
                    .unwrap_err()
                    .status,
                400
            );
            b.admin_delete_user(&ALICE, 6, "erin".into()).await.unwrap();
            let log = b
                .admin_audit(&ALICE, String::new(), "user.delete".into(), 1)
                .await
                .unwrap();
            assert_eq!(log.items.len(), 1);
        });
    }

    #[test]
    fn merge_moves_configs_and_reports_loser_token() {
        let b = Backend::fake();
        run(async {
            let dups = b.admin_duplicates(&ALICE).await.unwrap();
            assert_eq!(dups.len(), 1);
            let r = b.admin_merge(&ALICE, 5, 4).await.unwrap();
            assert_eq!(r.survivor_id, 4);
            assert_eq!(r.loser_token.len(), 128);
            assert!(b.admin_duplicates(&ALICE).await.unwrap().is_empty());
        });
    }

    #[test]
    fn session_state_sorts_versions_and_offers_upgrades() {
        let b = Backend::fake();
        run(async {
            let s = b.session_state(&Viewer::default()).await.unwrap();
            assert_eq!(s.versions[0].version, "1.0.187-nightly.1");
            assert_eq!(s.connection_limit, Some(3));
            assert_eq!(s.upgrade_offers.len(), 2);
            assert!(s.user.is_none() && s.configs.is_empty());
        });
    }
}
