//! Social login: providers, the pipeline and the duplicate-account rules (plan §3.4).
//!
//! [`OAuth::start`] builds the provider redirect, [`OAuth::finish`] turns the callback into an [`Identity`], and
//! [`complete`] finds or creates the user. The rules are in `tests/fixtures/oauth/social-core-rules.md`.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::config::Settings;

mod http;
mod oidc;
mod pipeline;
mod providers;
mod redirect;

pub use pipeline::complete;
pub use redirect::safe_next;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Backend {
    Github,
    Gitlab,
    Google,
    MicrosoftGraph,
    AzureTenant,
    Auth0,
    Oidc,
}

/// `PROVIDER_CONFIG` order, which is the order of the login buttons.
pub const BACKENDS: [Backend; 7] = [
    Backend::Github,
    Backend::Gitlab,
    Backend::Google,
    Backend::MicrosoftGraph,
    Backend::AzureTenant,
    Backend::Auth0,
    Backend::Oidc,
];

impl Backend {
    /// The `provider` column and the URL segment; must never change.
    pub fn name(self) -> &'static str {
        match self {
            Backend::Github => "github",
            Backend::Gitlab => "gitlab",
            Backend::Google => "google-oauth2",
            Backend::MicrosoftGraph => "microsoft-graph",
            Backend::AzureTenant => "azuread-tenant-oauth2",
            Backend::Auth0 => "auth0",
            Backend::Oidc => "oidc",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        BACKENDS.into_iter().find(|b| b.name() == name)
    }

    /// `SOCIAL_AUTH_<prefix>_*`.
    fn prefix(self) -> &'static str {
        match self {
            Backend::Github => "GITHUB",
            Backend::Gitlab => "GITLAB",
            Backend::Google => "GOOGLE_OAUTH2",
            Backend::MicrosoftGraph => "MICROSOFT_GRAPH",
            Backend::AzureTenant => "AZUREAD_TENANT_OAUTH2",
            Backend::Auth0 => "AUTH0",
            Backend::Oidc => "OIDC",
        }
    }

    fn setting(self, settings: &Settings, key: &str) -> Option<String> {
        settings.social(&format!("{}_{key}", self.prefix())).map(str::to_owned)
    }

    /// `is_provider_configured`: key and secret, plus the one extra setting some providers can't work without.
    pub fn is_configured(self, settings: &Settings) -> bool {
        let has = |k: &str| self.setting(settings, k).is_some();
        has("KEY")
            && has("SECRET")
            && match self {
                Backend::Auth0 => has("DOMAIN"),
                Backend::Oidc => has("OIDC_ENDPOINT"),
                Backend::AzureTenant => has("TENANT_ID"),
                _ => true,
            }
    }

    fn button(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Backend::Github => ("GitHub", "github", "btn-primary"),
            Backend::Gitlab => ("GitLab", "gitlab", "btn-warning"),
            Backend::Google => ("Google", "google", "btn-secondary"),
            Backend::MicrosoftGraph => ("Microsoft", "microsoft", "btn-light"),
            Backend::AzureTenant => ("Azure AD", "microsoft", "btn-light"),
            Backend::Auth0 => ("Auth0", "key", "btn-dark"),
            Backend::Oidc => ("SSO", "openid", "btn-info"),
        }
    }
}

/// One login button, as `/api/1/auth/providers` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderInfo {
    pub id: &'static str,
    pub name: String,
    pub icon: &'static str,
    pub cls: &'static str,
}

pub fn providers(settings: &Settings) -> Vec<ProviderInfo> {
    BACKENDS
        .into_iter()
        .filter(|b| b.is_configured(settings))
        .map(|b| {
            let (name, icon, cls) = b.button();
            ProviderInfo { id: b.name(), name: b.setting(settings, "NAME").unwrap_or_else(|| name.to_owned()), icon, cls }
        })
        .collect()
}

/// What the login step keeps in the session for the callback.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier: Option<String>,
    /// Already checked by [`safe_next`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// The provider's account, normalised: what the pipeline needs to find or create the user.
#[derive(Clone, Debug)]
pub struct Identity {
    pub backend: Backend,
    /// The immutable subject id (§3.4 part 1).
    pub uid: String,
    /// What social_core stored instead, when it differs (Google's email).
    pub legacy_uid: Option<String>,
    pub username: String,
    pub email: String,
    /// Set only when the provider asserts the address is verified (B10).
    pub verified_email: Option<String>,
    pub first_name: String,
    pub last_name: String,
    /// Replaces the row's `extra_data` on every login, as `load_extra_data` did.
    pub extra_data: Map<String, Value>,
    /// ID token claims (merged with userinfo) for the OIDC-based providers; empty for the others.
    pub claims: Map<String, Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error("this provider is not configured")]
    NotConfigured,
    #[error("the login session is missing or doesn't match; start the login again")]
    State,
    #[error("the login was cancelled at the provider")]
    Cancelled,
    #[error("the provider failed: {0}")]
    Provider(String),
    #[error("the provider's ID token is invalid: {0}")]
    IdToken(String),
    #[error("this account is already in use")]
    AlreadyAssociated,
    #[error("more than one account has this email address; contact your administrator")]
    AmbiguousEmail,
    #[error("this account is disabled")]
    Inactive,
    #[error("database error: {0}")]
    Db(#[from] sea_orm::DbErr),
}

type Cached<T> = Mutex<HashMap<String, (std::time::Instant, Arc<T>)>>;

/// Talks to the providers. One per process: it caches OIDC discovery documents and JWKS.
pub struct OAuth {
    settings: Arc<Settings>,
    http: reqwest::Client,
    /// URL prefixes swapped on server-to-server calls only, never in the browser redirect. Tests point the real
    /// provider URLs at a mock this way.
    rewrites: Vec<(String, String)>,
    discovery: Cached<oidc::Discovery>,
    jwks: Cached<jsonwebtoken::jwk::JwkSet>,
}

impl OAuth {
    pub fn new(settings: Arc<Settings>) -> Self {
        let http = reqwest::Client::builder()
            // api.github.com refuses requests without a User-Agent
            .user_agent(concat!("tabby-web/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("reqwest client");
        OAuth { settings, http, rewrites: vec![], discovery: Mutex::default(), jwks: Mutex::default() }
    }

    pub fn with_rewrite(mut self, from: impl Into<String>, to: impl Into<String>) -> Self {
        self.rewrites.push((from.into(), to.into()));
        self
    }

    fn key(&self, backend: Backend, key: &str) -> Result<String, LoginError> {
        backend.setting(&self.settings, key).ok_or(LoginError::NotConfigured)
    }

    /// The provider's authorize URL and what the callback will need.
    pub async fn start(&self, backend: Backend, redirect_uri: &str) -> Result<(String, Pending), LoginError> {
        // social-core 4.1.0's OpenIdConnectAuth has no name, so `oidc` 404ed (B14)
        if !backend.is_configured(&self.settings) || backend == Backend::Oidc {
            return Err(LoginError::NotConfigured);
        }
        providers::start(self, backend, redirect_uri).await
    }

    /// Checks `state`, exchanges `code` and reads the account. `pending` is what [`OAuth::start`] returned.
    pub async fn finish(
        &self,
        backend: Backend,
        redirect_uri: &str,
        params: &HashMap<String, String>,
        pending: &Pending,
    ) -> Result<Identity, LoginError> {
        if !backend.is_configured(&self.settings) || backend == Backend::Oidc {
            return Err(LoginError::NotConfigured);
        }
        let state = params.get("state").map(String::as_str).unwrap_or_default();
        if !crate::util::secure_eq(state, &pending.state) {
            return Err(LoginError::State);
        }
        if params.contains_key("error") {
            return Err(LoginError::Cancelled);
        }
        let code = params.get("code").filter(|c| !c.is_empty()).ok_or(LoginError::State)?;
        providers::finish(self, backend, redirect_uri, code, pending).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn settings(pairs: &[(&str, &str)]) -> Settings {
        let mut map: BTreeMap<String, String> =
            [("DATABASE_URL", "sqlite://"), ("SECRET_KEY", "k")].iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
        map.extend(pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        Settings::from_env(&move |k| map.get(k).cloned()).unwrap()
    }

    #[test]
    fn configured() {
        let s = settings(&[
            ("SOCIAL_AUTH_GITHUB_KEY", "k"),
            ("SOCIAL_AUTH_GITHUB_SECRET", "s"),
            ("SOCIAL_AUTH_GITLAB_KEY", "k"),
            ("SOCIAL_AUTH_AUTH0_KEY", "k"),
            ("SOCIAL_AUTH_AUTH0_SECRET", "s"),
            ("SOCIAL_AUTH_AZUREAD_TENANT_OAUTH2_KEY", "k"),
            ("SOCIAL_AUTH_AZUREAD_TENANT_OAUTH2_SECRET", "s"),
            ("SOCIAL_AUTH_AZUREAD_TENANT_OAUTH2_TENANT_ID", "t"),
            ("SOCIAL_AUTH_OIDC_KEY", "k"),
            ("SOCIAL_AUTH_OIDC_SECRET", "s"),
            ("SOCIAL_AUTH_OIDC_OIDC_ENDPOINT", "https://id.test"),
            ("SOCIAL_AUTH_OIDC_NAME", "Company SSO"),
        ]);
        let ids: Vec<_> = providers(&s).into_iter().map(|p| (p.id, p.name)).collect();
        assert_eq!(
            ids,
            vec![
                ("github", "GitHub".to_owned()),
                ("azuread-tenant-oauth2", "Azure AD".to_owned()),
                ("oidc", "Company SSO".to_owned()),
            ]
        );
        assert!(!Backend::Gitlab.is_configured(&s), "no secret");
        assert!(!Backend::Auth0.is_configured(&s), "no domain");
        assert_eq!(Backend::from_name("google-oauth2"), Some(Backend::Google));
        assert_eq!(Backend::from_name("azuread-oauth2"), None);
    }
}
