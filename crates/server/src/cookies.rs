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
    fn format() {
        let p = CookiePolicy { domain: Some("f.test".into()), secure: true, same_site: None };
        let v = set("sessionid", "", 0, true, &p);
        assert_eq!(
            v.to_str().unwrap(),
            "sessionid=\"\"; Domain=f.test; expires=Thu, 01 Jan 1970 00:00:00 GMT; HttpOnly; Max-Age=0; Path=/; Secure"
        );
    }
}
