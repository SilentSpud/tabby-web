//! Calls to the providers. Errors carry the URL path and status only: bodies may echo codes or tokens.
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;

use super::{LoginError, OAuth};

/// Leaves `:` and `/` alone so the GitHub URL stays byte-identical to the one social_core built.
const QUERY: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~').remove(b':').remove(b'/');

pub fn with_query(base: &str, params: &[(&str, &str)]) -> String {
    let query: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{}={}", utf8_percent_encode(k, QUERY), utf8_percent_encode(v, QUERY)))
        .collect();
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}{}", query.join("&"))
}

fn describe(url: &str) -> String {
    url::Url::parse(url).map(|u| format!("{}{}", u.host_str().unwrap_or_default(), u.path())).unwrap_or_default()
}

impl OAuth {
    pub(super) fn rewrite(&self, url: &str) -> String {
        for (from, to) in &self.rewrites {
            if let Some(rest) = url.strip_prefix(from.as_str()) {
                return format!("{to}{rest}");
            }
        }
        url.to_owned()
    }

    async fn json(&self, req: reqwest::RequestBuilder, url: &str) -> Result<Value, LoginError> {
        let res = req
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| LoginError::Provider(format!("{}: {}", describe(url), e.without_url())))?;
        let status = res.status();
        let body: Value = res
            .json()
            .await
            .map_err(|_| LoginError::Provider(format!("{}: {status}, not JSON", describe(url))))?;
        if !status.is_success() {
            let code = body.get("error").and_then(Value::as_str).unwrap_or_default();
            return Err(LoginError::Provider(format!("{}: {status} {code}", describe(url))));
        }
        Ok(body)
    }

    pub(super) async fn get(&self, url: &str, bearer: Option<&str>) -> Result<Value, LoginError> {
        let mut req = self.http.get(self.rewrite(url));
        if let Some(token) = bearer {
            req = req.bearer_auth(token);
        }
        self.json(req, url).await
    }

    /// The code exchange. A 200 carrying `error` (GitHub's habit) is a failure too.
    pub(super) async fn token(&self, url: &str, form: &[(&str, &str)]) -> Result<Value, LoginError> {
        let body = self.json(self.http.post(self.rewrite(url)).form(form), url).await?;
        if let Some(code) = body.get("error").and_then(Value::as_str) {
            return Err(LoginError::Provider(format!("{}: {code}", describe(url))));
        }
        if body.get("access_token").and_then(Value::as_str).is_none_or(str::is_empty) {
            return Err(LoginError::Provider(format!("{}: no access_token", describe(url))));
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query() {
        assert_eq!(
            with_query(
                "https://github.com/login/oauth/authorize",
                &[("redirect_uri", "http://tabby/cb/"), ("scope", "read:user,user:email"), ("s", "a b&c")]
            ),
            "https://github.com/login/oauth/authorize?redirect_uri=http://tabby/cb/&scope=read:user%2Cuser:email&s=a%20b%26c"
        );
        assert_eq!(with_query("https://x.test/a?b=1", &[("c", "2")]), "https://x.test/a?b=1&c=2");
    }
}
