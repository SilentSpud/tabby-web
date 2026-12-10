//! What server functions send and receive. Shapes follow the REST API (plan §1.1) plus roles (§3.9); config
//! content is never among them (§4.3).
use serde::{Deserialize, Serialize};

/// `GET /api/1/user`, plus `is_staff`, `roles` and `connection_limit`, without `config_sync_token` (stored hashed).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub active_config: Option<i64>,
    pub custom_connection_gateway: Option<String>,
    pub custom_connection_gateway_token: Option<String>,
    pub is_pro: bool,
    pub is_sponsor: bool,
    pub github_username: Option<String>,
    pub is_staff: bool,
    pub roles: Vec<String>,
    /// `None`: unlimited.
    pub connection_limit: Option<u32>,
}

/// A config without its content. Temporary (anonymous) configs have negative ids and never reach the server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub id: i64,
    pub name: String,
    pub last_used_with_version: Option<String>,
    pub created_at: String,
    pub modified_at: String,
}

impl Config {
    pub fn is_temporary(&self) -> bool {
        self.id < 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub version: String,
    pub plugins: Vec<String>,
}

/// `GET /api/1/auth/providers`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub cls: String,
}

/// A role that would raise the viewer's connection limit, for the upgrade dialog (F13).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleOffer {
    pub name: String,
    pub max_connections: Option<u32>,
    pub upgrade_text: String,
    pub upgrade_url: Option<String>,
}

/// Everything the main view needs, in one round trip during SSR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionState {
    pub user: Option<User>,
    pub configs: Vec<Config>,
    /// The one bundled app version, or none when the app wasn't built.
    pub versions: Vec<Version>,
    /// Applies to anonymous visitors too (the default role).
    pub connection_limit: Option<u32>,
    pub upgrade_offers: Vec<RoleOffer>,
    /// Whether a GitHub login exists, for "Connect a GitHub account".
    pub github_login: bool,
    /// The viewer's own logins, for Settings (B15).
    pub links: Vec<OwnLink>,
}

/// One of the viewer's logins. Never carries `extra_data` (provider tokens live there).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnLink {
    pub id: i64,
    pub provider: String,
    pub label: String,
}

/// Settings → Apply. `None` clears the field.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserUpdate {
    pub custom_connection_gateway: Option<String>,
    pub custom_connection_gateway_token: Option<String>,
}

// ----- admin zone (§3.7) -----

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub page: u32,
    pub pages: u32,
    pub total: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminUser {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub is_active: bool,
    pub is_staff: bool,
    pub is_superuser: bool,
    pub force_pro: bool,
    pub date_joined: String,
    pub last_login: Option<String>,
    pub config_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialLink {
    pub id: i64,
    pub provider: String,
    pub uid: String,
    /// When the OIDC groups claim was last read, if this provider sends one.
    pub groups_refreshed_at: Option<String>,
}

/// Never carries content (§3.7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminConfig {
    pub id: i64,
    pub name: String,
    pub size: u64,
    pub last_used_with_version: Option<String>,
    pub created_at: String,
    pub modified_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectiveRole {
    pub role_id: i64,
    pub name: String,
    pub max_connections: Option<u32>,
    /// "default", "manual grant", or the rule that matched, e.g. "github_sponsor #3".
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminUserDetail {
    pub user: AdminUser,
    pub custom_connection_gateway: Option<String>,
    pub has_gateway_token: bool,
    pub social: Vec<SocialLink>,
    pub configs: Vec<AdminConfig>,
    pub roles: Vec<EffectiveRole>,
    pub connection_limit: Option<u32>,
}

/// `PATCH users/<id>`: only the fields that are `Some` change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminUserPatch {
    pub is_active: Option<bool>,
    pub is_staff: Option<bool>,
    pub is_superuser: Option<bool>,
    pub force_pro: Option<bool>,
    /// `Some(None)` clears the gateway and its token.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "double_option")]
    pub custom_connection_gateway: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "double_option")]
    pub custom_connection_gateway_token: Option<Option<String>>,
}

/// `None` is a missing field and `Some(None)` a `null`; plain serde reads both as `None`.
mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer, T: Serialize>(value: &Option<Option<T>>, s: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(inner) => inner.serialize(s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleRule {
    pub id: i64,
    /// `github_sponsor`, `oidc_group`, `staff`, `logged_in`.
    pub kind: String,
    pub params: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleGrant {
    pub user_id: i64,
    pub username: String,
    pub granted_by: Option<String>,
    pub granted_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Role {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub max_connections: Option<u32>,
    pub upgrade_text: String,
    pub upgrade_url: Option<String>,
    pub is_default: bool,
    pub rules: Vec<RoleRule>,
    pub grants: Vec<RoleGrant>,
}

/// Create (`id: None`) or edit a role's own fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleInput {
    pub id: Option<i64>,
    pub name: String,
    pub description: String,
    pub max_connections: Option<u32>,
    pub upgrade_text: String,
    pub upgrade_url: Option<String>,
    pub is_default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicatePair {
    pub a: AdminUser,
    pub b: AdminUser,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeResult {
    pub survivor_id: i64,
    pub moved_configs: u32,
    pub moved_social: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gateway {
    pub id: i64,
    pub host: String,
    pub port: u16,
    pub admin_port: u16,
    pub enabled: bool,
    pub secure: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayInput {
    pub id: Option<i64>,
    pub host: String,
    pub port: u16,
    pub admin_port: u16,
    pub enabled: bool,
    pub secure: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeResult {
    pub ok: bool,
    pub message: String,
    pub millis: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: i64,
    pub at: String,
    pub actor: Option<String>,
    /// `web` or `cli`.
    pub actor_kind: String,
    pub action: String,
    pub target_type: String,
    pub target_id: String,
    /// Field names and old/new flags; never tokens or content.
    pub detail: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_tells_clearing_from_keeping() {
        let clear = AdminUserPatch {
            custom_connection_gateway: Some(None),
            custom_connection_gateway_token: Some(None),
            ..Default::default()
        };
        let keep = AdminUserPatch { is_active: Some(false), ..Default::default() };
        for patch in [clear, keep, AdminUserPatch::default()] {
            let json = serde_json::to_string(&patch).unwrap();
            assert_eq!(serde_json::from_str::<AdminUserPatch>(&json).unwrap(), patch, "{json}");
        }
        let set = AdminUserPatch { custom_connection_gateway: Some(Some("wss://gw".into())), ..Default::default() };
        let json = serde_json::to_value(&set).unwrap();
        assert_eq!(json["custom_connection_gateway"], "wss://gw");
        assert!(json.get("custom_connection_gateway_token").is_none());
    }
}
