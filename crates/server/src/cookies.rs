//! Cookie parsing and `Set-Cookie` values in the form Django wrote them.
use chrono::{Duration, Utc};
use http::{HeaderMap, HeaderValue, header};
use tabby_core::config::CookiePolicy;

pub fn get(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim_matches('"').to_owned())
}

/// Whether the proxy says the browser came over HTTPS (`X-Forwarded-Proto`, first value).
pub fn forwarded_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("https"))
}

/// `policy` plus `Secure` for an HTTPS request: a single-host deployment has no `FRONTEND_URL` to take it from.
pub fn for_request(mut policy: CookiePolicy, headers: &HeaderMap) -> CookiePolicy {
    policy.secure |= forwarded_https(headers);
    policy
}

pub fn set(name: &str, value: &str, max_age: i64, http_only: bool, policy: &CookiePolicy) -> HeaderValue {
    let expires = if max_age > 0 {
        (Utc::now() + Duration::seconds(max_age)).format("%a, %d %b %Y %H:%M:%S GMT").to_string()
    } else {
        "Thu, 01 Jan 1970 00:00:00 GMT".to_owned()
    };
    let value = if value.is_empty() { "\"\"" } else { value };
    let mut out = format!("{name}={value}");
    if let Some(domain) = &policy.domain {
        out.push_str(&format!("; Domain={domain}"));
    }
    out.push_str(&format!("; expires={expires}"));
    if http_only {
        out.push_str("; HttpOnly");
    }
    out.push_str(&format!("; Max-Age={max_age}; Path=/"));
    if let Some(same_site) = policy.same_site {
        out.push_str(&format!("; SameSite={same_site}"));
    }
    if policy.secure {
        out.push_str("; Secure");
    }
    HeaderValue::from_str(&out).expect("cookie values are ASCII")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("a=1; sessionid=abc; XSRF-TOKEN=\"x\""));
        assert_eq!(get(&h, "sessionid").as_deref(), Some("abc"));
        assert_eq!(get(&h, "XSRF-TOKEN").as_deref(), Some("x"));
        assert_eq!(get(&h, "b"), None);
    }

    #[test]
    fn secure_behind_https_proxy() {
        let p = CookiePolicy { domain: None, secure: false, same_site: Some("Lax") };
        let mut h = HeaderMap::new();
        assert!(!for_request(p.clone(), &h).secure);
        h.insert("x-forwarded-proto", HeaderValue::from_static("http"));
        assert!(!for_request(p.clone(), &h).secure);
        h.insert("x-forwarded-proto", HeaderValue::from_static("HTTPS, http"));
        assert!(for_request(p.clone(), &h).secure);
        // A split deployment's https FRONTEND_URL keeps it whatever the request says
        let p = CookiePolicy { secure: true, ..p };
        assert!(for_request(p, &HeaderMap::new()).secure);
    }

    #[test]
    fn format() {
        let p = CookiePolicy { domain: Some("f.test".into()), secure: true, same_site: None };
        let v = set("sessionid", "", 0, true, &p);
        assert_eq!(
            v.to_str().unwrap(),
            "sessionid=\"\"; Domain=f.test; expires=Thu, 01 Jan 1970 00:00:00 GMT; HttpOnly; Max-Age=0; Path=/; Secure"
        );
    }
}
