//! Per-provider endpoints and account mapping, following social_core 4.1.0's backends.
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::http::with_query;
use super::{Backend, Identity, LoginError, OAuth, Pending};
use crate::util::random_string;

const GITHUB_AUTHORIZE: &str = "https://github.com/login/oauth/authorize";
const GITHUB_TOKEN: &str = "https://github.com/login/oauth/access_token";
const GITHUB_API: &str = "https://api.github.com";
const GITLAB: &str = "https://gitlab.com";
const GOOGLE_AUTHORIZE: &str = "https://accounts.google.com/o/oauth2/auth";
const GOOGLE_TOKEN: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO: &str = "https://www.googleapis.com/oauth2/v3/userinfo";
const MICROSOFT_LOGIN: &str = "https://login.microsoftonline.com";
const GRAPH_ME: &str = "https://graph.microsoft.com/v1.0/me";
const OIDC_SCOPE: &str = "openid profile email";

fn s(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// A claim that is `true` or `"true"` (some IdPs send strings).
fn truthy(v: &Value, key: &str) -> bool {
    matches!(v.get(key), Some(Value::Bool(true))) || matches!(v.get(key), Some(Value::String(s)) if s == "true")
}

/// social_core's `get_user_names`: split a full name at the first space when no parts are given.
fn names(full: &str, first: &str, last: &str) -> (String, String) {
    if !full.is_empty() && first.is_empty() && last.is_empty() {
        return match full.split_once(' ') {
            Some((f, l)) => (f.trim().to_owned(), l.trim().to_owned()),
            None => (full.to_owned(), String::new()),
        };
    }
    (first.to_owned(), last.to_owned())
}

/// A groups claim: a list of strings, or one string (some IdPs flatten a single group).
fn groups(claim: Option<&Value>) -> Vec<String> {
    match claim {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        Some(Value::String(one)) if !one.is_empty() => vec![one.clone()],
        _ => vec![],
    }
}

fn local_part(email: &str) -> String {
    email.split('@').next().unwrap_or_default().to_owned()
}

fn non_empty(v: String) -> Option<String> {
    Some(v).filter(|v| !v.is_empty())
}

/// Copies `keys` from the token response; `(name, alias)` stores `name` under `alias`.
fn copy(out: &mut Map<String, Value>, from: &Value, keys: &[(&str, &str)], drop_empty: bool) {
    for (name, alias) in keys {
        let v = from.get(*name).cloned().unwrap_or(Value::Null);
        let empty = v.is_null() || v.as_str() == Some("");
        if !(drop_empty && empty) {
            out.insert((*alias).to_owned(), v);
        }
    }
}

fn base_extra(token: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("auth_time".into(), json!(chrono::Utc::now().timestamp()));
    copy(&mut m, token, &[("access_token", "access_token"), ("token_type", "token_type")], false);
    m
}

fn gitlab_base(oauth: &OAuth) -> String {
    oauth.settings.social("GITLAB_API_URL").unwrap_or(GITLAB).trim_end_matches('/').to_owned()
}

/// Discovery base for the providers that use it. Azure's tenant document is v1, the endpoints social_core used.
fn oidc_base(oauth: &OAuth, backend: Backend) -> Result<String, LoginError> {
    Ok(match backend {
        Backend::Oidc => oauth.key(backend, "OIDC_ENDPOINT")?,
        Backend::Auth0 => {
            let domain = oauth.key(backend, "DOMAIN")?;
            if domain.starts_with("https://") { domain } else { format!("https://{domain}") }
        }
        Backend::AzureTenant => format!("{MICROSOFT_LOGIN}/{}", oauth.key(backend, "TENANT_ID")?),
        _ => unreachable!("not an OIDC backend"),
    })
}

fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub(super) async fn start(
    oauth: &OAuth,
    backend: Backend,
    redirect_uri: &str,
) -> Result<(String, Pending), LoginError> {
    let client_id = oauth.key(backend, "KEY")?;
    let state = random_string(32);
    let (authorize, scope, pkce, nonce) = match backend {
        // No PKCE: keeps the URL identical to social_core's (the contract fixture)
        Backend::Github => (GITHUB_AUTHORIZE.to_owned(), "read:user,user:email", false, false),
        Backend::Gitlab => (format!("{}/oauth/authorize", gitlab_base(oauth)), "read_user", true, false),
        Backend::Google => (GOOGLE_AUTHORIZE.to_owned(), "openid email profile", true, false),
        Backend::MicrosoftGraph => {
            (format!("{MICROSOFT_LOGIN}/common/oauth2/v2.0/authorize"), "User.Read", true, false)
        }
        // The v1 endpoint predates PKCE support
        Backend::AzureTenant => {
            (oauth.discover(&oidc_base(oauth, backend)?).await?.authorization_endpoint.clone(), OIDC_SCOPE, false, true)
        }
        Backend::Auth0 | Backend::Oidc => {
            (oauth.discover(&oidc_base(oauth, backend)?).await?.authorization_endpoint.clone(), OIDC_SCOPE, true, true)
        }
    };
    let verifier = pkce.then(|| random_string(64));
    let nonce = nonce.then(|| random_string(32));
    let challenge = verifier.as_deref().map(pkce_challenge);
    let mut params = vec![
        ("client_id", client_id.as_str()),
        ("redirect_uri", redirect_uri),
        ("state", state.as_str()),
        ("response_type", "code"),
        ("scope", scope),
    ];
    if let Some(c) = &challenge {
        params.extend([("code_challenge", c.as_str()), ("code_challenge_method", "S256")]);
    }
    if let Some(n) = &nonce {
        params.push(("nonce", n.as_str()));
    }
    if backend == Backend::AzureTenant {
        // v1 issues tokens for one resource; Graph rather than social_core's retired graph.windows.net
        params.push(("resource", "https://graph.microsoft.com/"));
    }
    Ok((with_query(&authorize, &params), Pending { state, nonce, verifier, next: None }))
}

pub(super) async fn finish(
    oauth: &OAuth,
    backend: Backend,
    redirect_uri: &str,
    code: &str,
    pending: &Pending,
) -> Result<Identity, LoginError> {
    let client_id = oauth.key(backend, "KEY")?;
    let secret = oauth.key(backend, "SECRET")?;
    let discovery = match backend {
        Backend::AzureTenant | Backend::Auth0 | Backend::Oidc => {
            Some(oauth.discover(&oidc_base(oauth, backend)?).await?)
        }
        _ => None,
    };
    let token_url = match backend {
        Backend::Github => GITHUB_TOKEN.to_owned(),
        Backend::Gitlab => format!("{}/oauth/token", gitlab_base(oauth)),
        Backend::Google => GOOGLE_TOKEN.to_owned(),
        Backend::MicrosoftGraph => format!("{MICROSOFT_LOGIN}/common/oauth2/v2.0/token"),
        _ => discovery.as_ref().map(|d| d.token_endpoint.clone()).unwrap_or_default(),
    };
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id.as_str()),
        ("client_secret", secret.as_str()),
    ];
    if let Some(v) = &pending.verifier {
        form.push(("code_verifier", v.as_str()));
    }
    let token = oauth.token(&token_url, &form).await?;
    let access = s(&token, "access_token");
    let mut extra = base_extra(&token);

    let id = match backend {
        Backend::Github => {
            let user = oauth.get(&format!("{GITHUB_API}/user"), Some(&access)).await?;
            // Read for the verified flag even when /user has a public email (B10)
            let emails = oauth.get(&format!("{GITHUB_API}/user/emails"), Some(&access)).await.unwrap_or(Value::Null);
            let emails = emails.as_array().cloned().unwrap_or_default();
            let primary = emails.iter().find(|e| e["primary"] == json!(true));
            let email = non_empty(s(&user, "email")).or_else(|| primary.map(|e| s(e, "email"))).unwrap_or_default();
            let verified = primary.filter(|e| e["verified"] == json!(true)).and_then(|e| non_empty(s(e, "email")));
            let (first, last) = names(&s(&user, "name"), "", "");
            extra.insert("id".into(), user.get("id").cloned().unwrap_or(Value::Null));
            extra.insert("expires".into(), Value::Null);
            extra.insert("login".into(), json!(s(&user, "login")));
            Identity {
                backend,
                uid: s(&user, "id"),
                legacy_uid: None,
                username: s(&user, "login"),
                email,
                verified_email: verified,
                first_name: first,
                last_name: last,
                extra_data: extra,
                claims: Map::new(),
            }
        }
        Backend::Gitlab => {
            let user = oauth.get(&format!("{}/api/v4/user", gitlab_base(oauth)), Some(&access)).await?;
            let email = s(&user, "email");
            let confirmed = user.get("confirmed_at").is_some_and(|v| !v.is_null());
            let (first, last) = names(&s(&user, "name"), "", "");
            extra.insert("id".into(), user.get("id").cloned().unwrap_or(Value::Null));
            copy(&mut extra, &token, &[("expires_in", "expires"), ("refresh_token", "refresh_token")], false);
            Identity {
                backend,
                uid: s(&user, "id"),
                legacy_uid: None,
                username: s(&user, "username"),
                verified_email: confirmed.then(|| email.clone()).and_then(non_empty),
                email,
                first_name: first,
                last_name: last,
                extra_data: extra,
                claims: Map::new(),
            }
        }
        Backend::Google => {
            let info = oauth.get(GOOGLE_USERINFO, Some(&access)).await?;
            let email = s(&info, "email");
            let (first, last) = names(&s(&info, "name"), &s(&info, "given_name"), &s(&info, "family_name"));
            extra.retain(|k, v| k != "token_type" || v.as_str().is_some_and(|t| !t.is_empty()));
            copy(&mut extra, &token, &[("refresh_token", "refresh_token")], true);
            copy(&mut extra, &token, &[("expires_in", "expires")], false);
            Identity {
                backend,
                uid: s(&info, "sub"),
                // USE_UNIQUE_USER_ID was never set, so rows hold the email
                legacy_uid: non_empty(email.clone()),
                username: local_part(&email),
                verified_email: truthy(&info, "email_verified").then(|| email.clone()).and_then(non_empty),
                email,
                first_name: first,
                last_name: last,
                extra_data: extra,
                claims: Map::new(),
            }
        }
        Backend::MicrosoftGraph => {
            let me = oauth.get(GRAPH_ME, Some(&access)).await?;
            let upn = s(&me, "userPrincipalName");
            let (first, last) = names(&s(&me, "displayName"), &s(&me, "givenName"), &s(&me, "surname"));
            Identity {
                backend,
                uid: s(&me, "id"),
                legacy_uid: None,
                username: local_part(&upn),
                // `mail` is set by whoever runs the tenant: never trusted for association (B10)
                email: non_empty(s(&me, "mail")).unwrap_or(upn),
                verified_email: None,
                first_name: first,
                last_name: last,
                extra_data: extra,
                claims: Map::new(),
            }
        }
        Backend::AzureTenant | Backend::Auth0 | Backend::Oidc => {
            let discovery = discovery.expect("discovered above");
            let id_token = s(&token, "id_token");
            if id_token.is_empty() {
                return Err(LoginError::IdToken("the token response has no id_token".into()));
            }
            let mut claims = oauth.verify_id_token(&id_token, &discovery, &client_id, pending.nonce.as_deref()).await?;
            let sub = s(&Value::Object(claims.clone()), "sub");
            if backend == Backend::Oidc
                && let Some(url) = &discovery.userinfo_endpoint
            {
                // social_core took uid and details from userinfo; its sub must be the token's (OIDC Core 5.3.2)
                let info = oauth.get(url, Some(&access)).await?;
                if s(&info, "sub") != sub {
                    return Err(LoginError::IdToken("userinfo sub differs from the ID token".into()));
                }
                if let Value::Object(info) = info {
                    claims.extend(info);
                }
            }
            let c = Value::Object(claims.clone());
            let email = non_empty(s(&c, "email")).unwrap_or_else(|| s(&c, "upn"));
            let (first, last) = names(&s(&c, "name"), &s(&c, "given_name"), &s(&c, "family_name"));
            let username = match backend {
                // social_core's quirk: the full name, cleaned into a username later
                Backend::AzureTenant => s(&c, "name"),
                Backend::Auth0 => s(&c, "nickname"),
                _ => s(&c, "preferred_username"),
            };
            extra.insert("id_token".into(), json!(id_token));
            // Refreshed at every login for the roles' oidc_group rules (plan §3.9); Auth0 needs a namespaced claim
            let groups_claim = match backend {
                Backend::Auth0 => oauth.settings.social("AUTH0_GROUPS_CLAIM"),
                Backend::Oidc => Some(oauth.settings.social("OIDC_GROUPS_CLAIM").unwrap_or("groups")),
                _ => Some("groups"),
            };
            if let Some(claim) = groups_claim {
                extra.insert("groups".into(), json!(groups(c.get(claim))));
            }
            match backend {
                Backend::AzureTenant => {
                    copy(
                        &mut extra,
                        &token,
                        &[
                            ("refresh_token", "refresh_token"),
                            ("expires_in", "expires"),
                            ("expires_on", "expires_on"),
                            ("not_before", "not_before"),
                        ],
                        false,
                    );
                    extra.insert("first_name".into(), json!(first));
                    extra.insert("last_name".into(), json!(last));
                }
                Backend::Auth0 => {
                    extra.insert("picture".into(), c.get("picture").cloned().unwrap_or(Value::Null));
                }
                _ => {
                    copy(&mut extra, &token, &[("refresh_token", "refresh_token")], false);
                    extra.insert("id".into(), json!(sub));
                }
            }
            Identity {
                backend,
                uid: sub,
                legacy_uid: None,
                username,
                verified_email: truthy(&c, "email_verified").then(|| s(&c, "email")).and_then(non_empty),
                email,
                first_name: first,
                last_name: last,
                extra_data: extra,
                claims,
            }
        }
    };
    if id.uid.is_empty() {
        return Err(LoginError::Provider(format!("{} returned no account id", backend.name())));
    }
    Ok(without_unused_tokens(id))
}

/// Provider credentials nothing reads after login.
pub const UNUSED_TOKENS: &[&str] = &["access_token", "refresh_token", "id_token"];

/// Drops what [`UNUSED_TOKENS`] names, except GitHub's access token, which the sponsor check uses (`sponsors`).
fn without_unused_tokens(mut id: Identity) -> Identity {
    for key in UNUSED_TOKENS {
        if !(id.backend == Backend::Github && *key == "access_token") {
            id.extra_data.remove(*key);
        }
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_names() {
        assert_eq!(names("Alice Example", "", ""), ("Alice".into(), "Example".into()));
        assert_eq!(names("Cher", "", ""), ("Cher".into(), String::new()));
        assert_eq!(names("A B C", "", ""), ("A".into(), "B C".into()));
        assert_eq!(names("Full Name", "Given", ""), ("Given".into(), String::new()));
        assert_eq!(names("", "", ""), (String::new(), String::new()));
    }

    #[test]
    fn pkce() {
        // RFC 7636 appendix B
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
}
