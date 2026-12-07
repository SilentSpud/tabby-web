//! Server functions: the UI's whole API, under `/_sf/` (plan §4.3). Bodies only call [`backend`].
#[cfg(feature = "ssr")]
pub mod backend;
pub mod types;

use leptos::prelude::*;
use types::*;

#[cfg(feature = "ssr")]
mod ctx {
    use std::sync::Arc;

    use leptos::prelude::*;

    use super::backend::{Backend, BackendError, Viewer};

    /// The backend and the session viewer, from the context `server::router` provides.
    pub fn get() -> Result<(Arc<Backend>, Viewer), ServerFnError> {
        let backend = use_context::<Arc<Backend>>()
            .ok_or_else(|| ServerFnError::new("backend missing from context"))?;
        let viewer = use_context::<http::request::Parts>()
            .and_then(|p| p.extensions.get::<Viewer>().copied())
            .unwrap_or_default();
        Ok((backend, viewer))
    }

    /// Carries the backend's status onto the response, for server-function calls and SSR alike.
    pub fn err(e: BackendError) -> ServerFnError {
        if let Some(res) = use_context::<leptos_axum::ResponseOptions>() {
            res.set_status(
                http::StatusCode::from_u16(e.status)
                    .unwrap_or(http::StatusCode::INTERNAL_SERVER_ERROR),
            );
        }
        ServerFnError::ServerError(e.message)
    }
}

/// The message a failed call shows, without the transport's prefix.
pub fn error_text(e: &ServerFnError) -> String {
    match e {
        ServerFnError::ServerError(m) => m.clone(),
        other => other.to_string(),
    }
}

#[server(prefix = "/_sf", endpoint = "session_state")]
pub async fn get_session_state() -> Result<SessionState, ServerFnError> {
    let (b, v) = ctx::get()?;
    let mut state = b.session_state(&v).await.map_err(ctx::err)?;
    // A signed-in user always has a config once a version exists (the old ConfigService did this on load)
    if state.user.is_some() && state.configs.is_empty() && !state.versions.is_empty() {
        let newest = state.versions.first().map(|v| v.version.clone());
        state
            .configs
            .push(b.create_config(&v, newest).await.map_err(ctx::err)?);
    }
    Ok(state)
}

#[server(prefix = "/_sf", endpoint = "providers")]
pub async fn get_providers() -> Result<Vec<Provider>, ServerFnError> {
    let (b, _) = ctx::get()?;
    Ok(b.providers().await)
}

/// Whether the caller is signed in, so `/login` can redirect (F15).
#[server(prefix = "/_sf", endpoint = "login_state")]
pub async fn get_login_state() -> Result<(bool, Vec<Provider>), ServerFnError> {
    let (b, v) = ctx::get()?;
    let logged_in = b.session_state(&v).await.map_err(ctx::err)?.user.is_some();
    Ok((logged_in, b.providers().await))
}

#[server(prefix = "/_sf", endpoint = "select_config")]
pub async fn select_config(id: i64, version: Option<String>) -> Result<Config, ServerFnError> {
    let (b, v) = ctx::get()?;
    b.select_config(&v, id, version).await.map_err(ctx::err)
}

#[server(prefix = "/_sf", endpoint = "create_config")]
pub async fn create_config(version: Option<String>) -> Result<Config, ServerFnError> {
    let (b, v) = ctx::get()?;
    b.create_config(&v, version).await.map_err(ctx::err)
}

#[server(prefix = "/_sf", endpoint = "duplicate_config")]
pub async fn duplicate_config(id: i64) -> Result<Config, ServerFnError> {
    let (b, v) = ctx::get()?;
    b.duplicate_config(&v, id).await.map_err(ctx::err)
}

#[server(prefix = "/_sf", endpoint = "delete_config")]
pub async fn delete_config(id: i64) -> Result<(), ServerFnError> {
    let (b, v) = ctx::get()?;
    b.delete_config(&v, id).await.map_err(ctx::err)
}

#[server(prefix = "/_sf", endpoint = "update_user")]
pub async fn update_user(update: UserUpdate) -> Result<User, ServerFnError> {
    let (b, v) = ctx::get()?;
    b.update_user(&v, update).await.map_err(ctx::err)
}

#[server(prefix = "/_sf", endpoint = "regenerate_token")]
pub async fn regenerate_token() -> Result<String, ServerFnError> {
    let (b, v) = ctx::get()?;
    b.regenerate_token(&v).await.map_err(ctx::err)
}

/// Removes one of the viewer's own logins and returns those left; the last one is refused (B15).
#[server(prefix = "/_sf", endpoint = "disconnect_social")]
pub async fn disconnect_social(id: i64) -> Result<Vec<OwnLink>, ServerFnError> {
    let (b, v) = ctx::get()?;
    b.disconnect_social(&v, id).await.map_err(ctx::err)
}

pub mod admin {
    //! `/_sf/admin/*`: staff only, checked in every backend call.
    use leptos::prelude::*;

    #[cfg(feature = "ssr")]
    use super::ctx;
    use super::types::*;

    #[server(prefix = "/_sf/admin", endpoint = "me")]
    pub async fn me() -> Result<AdminUser, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_me(&v).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "users")]
    pub async fn users(q: String, page: u32) -> Result<Page<AdminUser>, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_users(&v, q, page).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "user")]
    pub async fn user_detail(id: i64) -> Result<AdminUserDetail, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_user(&v, id).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "update_user")]
    pub async fn update_user(id: i64, patch: AdminUserPatch) -> Result<AdminUser, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_update_user(&v, id, patch).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "regenerate_token")]
    pub async fn regenerate_token(id: i64) -> Result<String, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_regenerate_token(&v, id).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "delete_user")]
    pub async fn delete_user(id: i64, confirm: String) -> Result<(), ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_delete_user(&v, id, confirm).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "delete_social")]
    pub async fn delete_social(user_id: i64, social_id: i64) -> Result<(), ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_delete_social(&v, user_id, social_id)
            .await
            .map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "delete_config")]
    pub async fn delete_config(id: i64) -> Result<(), ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_delete_config(&v, id).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "roles")]
    pub async fn roles() -> Result<Vec<Role>, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_roles(&v).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "save_role")]
    pub async fn save_role(input: RoleInput) -> Result<Role, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_save_role(&v, input).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "delete_role")]
    pub async fn delete_role(id: i64) -> Result<(), ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_delete_role(&v, id).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "add_rule")]
    pub async fn add_rule(
        role_id: i64,
        kind: String,
        params: String,
    ) -> Result<RoleRule, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_add_rule(&v, role_id, kind, params)
            .await
            .map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "remove_rule")]
    pub async fn remove_rule(rule_id: i64) -> Result<(), ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_remove_rule(&v, rule_id).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "preview_rule")]
    pub async fn preview_rule(kind: String, params: String) -> Result<Vec<String>, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_preview_rule(&v, kind, params)
            .await
            .map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "grant")]
    pub async fn grant(role_id: i64, username: String) -> Result<RoleGrant, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_grant(&v, role_id, username).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "revoke")]
    pub async fn revoke(role_id: i64, user_id: i64) -> Result<(), ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_revoke(&v, role_id, user_id).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "duplicates")]
    pub async fn duplicates() -> Result<Vec<DuplicatePair>, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_duplicates(&v).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "merge")]
    pub async fn merge(loser: i64, survivor: i64) -> Result<MergeResult, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_merge(&v, loser, survivor).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "gateways")]
    pub async fn gateways() -> Result<Vec<Gateway>, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_gateways(&v).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "save_gateway")]
    pub async fn save_gateway(input: GatewayInput) -> Result<Gateway, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_save_gateway(&v, input).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "delete_gateway")]
    pub async fn delete_gateway(id: i64) -> Result<(), ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_delete_gateway(&v, id).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "probe_gateway")]
    pub async fn probe_gateway(id: i64) -> Result<ProbeResult, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_probe_gateway(&v, id).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "versions")]
    pub async fn versions() -> Result<Vec<AdminVersion>, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_versions(&v).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "install_version")]
    pub async fn install_version(version: String) -> Result<Job, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_install_version(&v, version).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "job")]
    pub async fn job_status(id: i64) -> Result<Job, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_job(&v, id).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "delete_version")]
    pub async fn delete_version(version: String) -> Result<(), ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_delete_version(&v, version).await.map_err(ctx::err)
    }

    #[server(prefix = "/_sf/admin", endpoint = "audit")]
    pub async fn audit(
        actor: String,
        action: String,
        page: u32,
    ) -> Result<Page<AuditEntry>, ServerFnError> {
        let (b, v) = ctx::get()?;
        b.admin_audit(&v, actor, action, page)
            .await
            .map_err(ctx::err)
    }
}
