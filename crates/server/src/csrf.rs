//! Double-submit CSRF: cookie `XSRF-TOKEN`, header `X-XSRF-TOKEN` (Angular's names), plus an `Origin` check.
use axum::response::Response;
use http::request::Parts;
use http::{HeaderValue, header};
use tabby_core::config::Settings;
use tabby_core::util;

use crate::cookies;
use crate::error::ApiError;

pub const COOKIE: &str = "XSRF-TOKEN";
pub const HEADER: &str = "X-XSRF-TOKEN";
/// A year, Django's `CSRF_COOKIE_AGE`.
pub const AGE: i64 = 31_449_600;

pub fn new_cookie(settings: &Settings, headers: &http::HeaderMap) -> HeaderValue {
    let policy = cookies::for_request(settings.csrf_cookie(), headers);
    cookies::set(COOKIE, &util::random_string(64), AGE, false, &policy)
}

/// Issues a fresh token; logins call this, as Django's `rotate_token` did.
pub fn rotate(settings: &Settings, headers: &http::HeaderMap, res: &mut Response) {
    res.headers_mut().append(header::SET_COOKIE, new_cookie(settings, headers));
}

/// Sets the cookie unless the request already carries one.
pub fn ensure(settings: &Settings, parts_headers: &http::HeaderMap, res: &mut Response) {
    if cookies::get(parts_headers, COOKIE).is_none_or(|v| v.is_empty()) {
        rotate(settings, parts_headers, res);
    }
}

/// Enforced for session-authenticated unsafe requests only, as DRF's `SessionAuthentication` did.
pub fn check(parts: &Parts, settings: &Settings) -> Result<(), ApiError> {
    if let Some(origin) = parts.headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && !same_origin(origin, parts)
        && !settings.csrf_trusted_origins().iter().any(|o| o == origin)
    {
        return Err(ApiError::forbidden(format!(
            "CSRF Failed: Origin checking failed - {origin} does not match any trusted origins."
        )));
    }
    let cookie = cookies::get(&parts.headers, COOKIE).unwrap_or_default();
    let sent = parts.headers.get(HEADER).and_then(|v| v.to_str().ok()).unwrap_or_default();
    if cookie.is_empty() || !util::secure_eq(&cookie, sent) {
        return Err(ApiError::forbidden("CSRF Failed: CSRF token missing or incorrect."));
    }
    Ok(())
}

fn same_origin(origin: &str, parts: &Parts) -> bool {
    let Some(host) = parts.headers.get(header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    let Ok(url) = url::Url::parse(origin) else { return false };
    let origin_host = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_owned(),
    };
    origin_host.eq_ignore_ascii_case(host)
}
