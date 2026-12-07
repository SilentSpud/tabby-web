//! OpenID Connect discovery and ID-token checks, for generic OIDC (B14), Auth0 and Azure AD tenant.
use std::sync::Arc;
use std::time::{Duration, Instant};

use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{Cached, LoginError, OAuth};

const CACHE_FOR: Duration = Duration::from_secs(3600);
/// social_core's `ID_TOKEN_MAX_AGE`.
const MAX_AGE: i64 = 600;
const LEEWAY: u64 = 60;

#[derive(Debug, Deserialize)]
pub struct Discovery {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    #[serde(default)]
    pub userinfo_endpoint: Option<String>,
    pub jwks_uri: String,
}

fn cached<T>(cache: &Cached<T>, key: &str, max_age: Duration) -> Option<Arc<T>> {
    let map = cache.lock().unwrap_or_else(|e| e.into_inner());
    map.get(key).filter(|(at, _)| at.elapsed() < max_age).map(|(_, v)| v.clone())
}

fn store<T>(cache: &Cached<T>, key: &str, value: T) -> Arc<T> {
    let value = Arc::new(value);
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(key.to_owned(), (Instant::now(), value.clone()));
    value
}

impl OAuth {
    /// `<base>/.well-known/openid-configuration`, cached for an hour.
    pub(super) async fn discover(&self, base: &str) -> Result<Arc<Discovery>, LoginError> {
        let url = format!("{}/.well-known/openid-configuration", base.trim_end_matches('/'));
        if let Some(d) = cached(&self.discovery, &url, CACHE_FOR) {
            return Ok(d);
        }
        let doc: Discovery = serde_json::from_value(self.get(&url, None).await?)
            .map_err(|e| LoginError::Provider(format!("discovery document: {e}")))?;
        Ok(store(&self.discovery, &url, doc))
    }

    async fn key_for(&self, jwks_uri: &str, kid: Option<&str>) -> Result<DecodingKey, LoginError> {
        let find = |set: &JwkSet| match kid {
            Some(kid) => set.find(kid).cloned(),
            None if set.keys.len() == 1 => set.keys.first().cloned(),
            None => None,
        };
        if let Some(set) = cached(&self.jwks, jwks_uri, CACHE_FOR)
            && let Some(jwk) = find(&set)
        {
            return DecodingKey::from_jwk(&jwk).map_err(|e| LoginError::IdToken(e.to_string()));
        }
        // An unknown kid means the provider rotated its keys: refetch, at most once a minute
        let set = match cached(&self.jwks, jwks_uri, Duration::from_secs(60)) {
            Some(set) => set,
            None => {
                let set: JwkSet = serde_json::from_value(self.get(jwks_uri, None).await?)
                    .map_err(|e| LoginError::Provider(format!("JWKS: {e}")))?;
                store(&self.jwks, jwks_uri, set)
            }
        };
        let jwk = find(&set).ok_or_else(|| LoginError::IdToken("signed with an unknown key".into()))?;
        DecodingKey::from_jwk(&jwk).map_err(|e| LoginError::IdToken(e.to_string()))
    }

    /// Signature against the JWKS, `iss`, `aud`, `exp`, `nbf`, `iat` no older than 600 s and the nonce.
    pub(super) async fn verify_id_token(
        &self,
        token: &str,
        discovery: &Discovery,
        client_id: &str,
        nonce: Option<&str>,
    ) -> Result<Map<String, Value>, LoginError> {
        let bad = |m: &str| LoginError::IdToken(m.to_owned());
        let header = jsonwebtoken::decode_header(token).map_err(|e| LoginError::IdToken(e.to_string()))?;
        // Asymmetric only: an HS256 token "signed" with a public key must not pass
        if !matches!(
            header.alg,
            Algorithm::RS256
                | Algorithm::RS384
                | Algorithm::RS512
                | Algorithm::PS256
                | Algorithm::PS384
                | Algorithm::PS512
                | Algorithm::ES256
                | Algorithm::ES384
        ) {
            return Err(bad("unsupported algorithm"));
        }
        let key = self.key_for(&discovery.jwks_uri, header.kid.as_deref()).await?;
        let mut validation = Validation::new(header.alg);
        validation.set_audience(&[client_id]);
        validation.set_issuer(&[&discovery.issuer]);
        validation.set_required_spec_claims(&["exp", "iat", "iss", "aud", "sub"]);
        validation.validate_nbf = true;
        validation.leeway = LEEWAY;
        let claims = jsonwebtoken::decode::<Map<String, Value>>(token, &key, &validation)
            .map_err(|e| LoginError::IdToken(e.to_string()))?
            .claims;
        let iat = claims.get("iat").and_then(Value::as_i64).ok_or_else(|| bad("no iat"))?;
        if chrono::Utc::now().timestamp() - iat > MAX_AGE + LEEWAY as i64 {
            return Err(bad("issued too long ago"));
        }
        if let Some(Value::Array(aud)) = claims.get("aud")
            && aud.len() > 1
            && claims.get("azp").and_then(Value::as_str) != Some(client_id)
        {
            return Err(bad("azp is not this client"));
        }
        if let Some(expected) = nonce
            && !claims.get("nonce").and_then(Value::as_str).is_some_and(|n| crate::util::secure_eq(n, expected))
        {
            return Err(bad("nonce mismatch"));
        }
        if claims.get("sub").and_then(Value::as_str).is_none_or(str::is_empty) {
            return Err(bad("no sub"));
        }
        Ok(claims)
    }
}
