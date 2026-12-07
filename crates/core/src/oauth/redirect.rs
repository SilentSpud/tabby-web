//! Where a login may send the browser afterwards (B3).

/// `next` if it's a local path or an http(s) URL on one of `hosts` (`host` or `host:port`), else `None`.
///
/// Stricter than social_core, whose host check let `/\evil`, `\evil` and `https:evil` through: browsers read a
/// backslash as a slash, and only Django's redirect encoding kept those on the site.
pub fn safe_next(next: &str, hosts: &[String]) -> Option<String> {
    if next.is_empty() || next.contains('\\') || next.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    if next.starts_with('/') {
        return (!next.starts_with("//")).then(|| next.to_owned());
    }
    let url = url::Url::parse(next).ok()?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    // Url::parse accepts `https:evil.test`; require the authority to be written out
    if !next[url.scheme().len()..].starts_with("://") {
        return None;
    }
    let host = url.host_str()?;
    let with_port = match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_owned(),
    };
    hosts.iter().any(|h| h.eq_ignore_ascii_case(&with_port)).then(|| next.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules() {
        let hosts = vec!["tabby".to_owned(), "frontend.test".to_owned(), "api.test:8443".to_owned()];
        for ok in ["/app", "/", "/app?x=1#y", "https://frontend.test/app", "http://tabby/x", "https://api.test:8443/"] {
            assert_eq!(safe_next(ok, &hosts).as_deref(), Some(ok), "{ok}");
        }
        for bad in [
            "",
            "//evil.test/x",
            "///evil.test/x",
            "/\\evil.test/x",
            "\\evil.test/x",
            "https:evil.test/x",
            "https:/frontend.test/x",
            "https://evil.test/x",
            "http://tabby@evil.test/x",
            "http://frontend.test@evil.test/x",
            "https://user@frontend.test/x",
            "https://api.test/x",
            "javascript:alert(1)",
            "app",
            "/a\tb",
            " /app",
        ] {
            assert_eq!(safe_next(bad, &hosts), None, "{bad}");
        }
    }
}
