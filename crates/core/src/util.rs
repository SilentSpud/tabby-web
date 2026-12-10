use chrono::{DateTime, SecondsFormat, Utc};
use rand::Rng;
use rand::distr::Alphanumeric;

/// 128 hex characters, as `secrets.token_hex(64)` made them.
pub fn new_sync_token() -> String {
    let bytes: [u8; 64] = rand::rng().random();
    hex::encode(bytes)
}

/// Marks a stored sync token as a hash. Anything else in the column is a plaintext token from before m0007.
pub const SYNC_TOKEN_HASH_PREFIX: &str = "sha256:";

/// What `app_user.config_sync_token` holds for `token`. Tokens are 512 random bits, so a fast hash is enough.
pub fn hash_sync_token(token: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{SYNC_TOKEN_HASH_PREFIX}{}", hex::encode(Sha256::digest(token.as_bytes())))
}

/// Django's unusable-password form: no password login exists.
pub fn unusable_password() -> String {
    format!("!{}", random_string(40))
}

pub fn random_string(len: usize) -> String {
    rand::rng().sample_iter(&Alphanumeric).take(len).map(char::from).collect()
}

/// DRF's `DateTimeField` output: ISO 8601, microseconds only when non-zero, `Z` for UTC.
pub fn drf_datetime(at: &DateTime<Utc>) -> String {
    if at.timestamp_subsec_micros() == 0 {
        at.to_rfc3339_opts(SecondsFormat::Secs, true)
    } else {
        at.to_rfc3339_opts(SecondsFormat::Micros, true)
    }
}

/// Now, truncated to the microseconds every database here can store.
pub fn now() -> DateTime<Utc> {
    let now = Utc::now();
    DateTime::from_timestamp_micros(now.timestamp_micros()).unwrap_or(now)
}

/// Constant-time equality for tokens.
pub fn secure_eq(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        let t = new_sync_token();
        assert_eq!(t.len(), 128);
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(unusable_password().starts_with('!'));
        assert_eq!(unusable_password().len(), 41);
    }

    #[test]
    fn token_hashes() {
        let h = hash_sync_token("abc");
        assert_eq!(h, "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_ne!(hash_sync_token(&new_sync_token()), hash_sync_token(&new_sync_token()));
    }

    #[test]
    fn datetimes() {
        let at = DateTime::parse_from_rfc3339("2026-12-07T10:11:12.123456Z").unwrap().with_timezone(&Utc);
        assert_eq!(drf_datetime(&at), "2026-12-07T10:11:12.123456Z");
        let at = DateTime::parse_from_rfc3339("2026-12-07T10:11:12Z").unwrap().with_timezone(&Utc);
        assert_eq!(drf_datetime(&at), "2026-12-07T10:11:12Z");
    }

    #[test]
    fn compare() {
        assert!(secure_eq("abc", "abc"));
        assert!(!secure_eq("abc", "abd"));
        assert!(!secure_eq("abc", "ab"));
    }
}
