//! Settings from the environment: the same variables `settings.py` reads, with the fixes from plan §3.2.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use url::Url;

const INSECURE_DEFAULT_KEY: &str = "django-insecure";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0} is required")]
    Missing(&'static str),
    #[error("{name} is invalid: {reason}")]
    Invalid { name: &'static str, reason: String },
}

#[derive(Clone, Debug, Default)]
pub struct GatewayTls {
    pub ca: Option<PathBuf>,
    pub certificate: Option<PathBuf>,
    pub key: Option<PathBuf>,
    /// Skip certificate and hostname checks, as Django did (B4). Warned about at startup.
    pub insecure: bool,
}

#[derive(Clone, Debug)]
pub struct Settings {
    /// Already translated from the `dj_database_url` forms to SeaORM's.
    pub database_url: String,
    pub port: u16,
    pub debug: bool,
    pub secret_key: String,
    pub frontend_url: Option<Url>,
    pub backend_url: Option<Url>,
    pub cors_extra_url: Option<Url>,
    pub session_cookie_domain: Option<String>,
    /// Every `SOCIAL_AUTH_*` variable, keyed without the prefix (`GITHUB_KEY`, `OIDC_OIDC_ENDPOINT`, ...).
    pub social: BTreeMap<String, String>,
    pub gateway_tls: GatewayTls,
    /// `CONNECTION_GATEWAY_REQUIRE_LOGIN`, on unless set to a false value: only signed-in users get gateway tokens.
    pub gateway_require_login: bool,
    pub github_eligible_sponsorships: Vec<String>,
    pub github_sponsors_min_payment: Option<u32>,
    pub http: HttpTimeouts,
    /// `Strict-Transport-Security` for requests that came over HTTPS; `None` sends none.
    pub hsts: Option<Hsts>,
    /// Sources the main page may open WebSockets to besides its own origin: the gateways, which users can pick.
    pub csp_gateway_sources: String,
    /// Serve the Tabby app from its own origin (`APP_ORIGIN`, `SITE_ORIGIN`).
    pub app_origin: Option<AppOrigin>,
    /// Set variables that no longer do anything, for one startup warning each.
    pub ignored: Vec<&'static str>,
}

/// Slowloris protection for the HTTP server; `None` turns a timeout off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpTimeouts {
    /// For a request's head; hyper starts it while it waits for the next request, so it also closes idle
    /// keep-alive connections.
    pub header: Option<Duration>,
    /// Longest pause between two chunks of a request body.
    pub body: Option<Duration>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hsts {
    pub max_age: u64,
    pub include_subdomains: bool,
}

impl Hsts {
    pub fn header(&self) -> String {
        let sub = if self.include_subdomains { "; includeSubDomains" } else { "" };
        format!("max-age={}{sub}", self.max_age)
    }
}

/// The Tabby app on an origin of its own, so script running in it can't use the main site's session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppOrigin {
    /// Where `/terminal` and `/tabby-app/` are served, e.g. `https://terminal.example.com`.
    pub app: String,
    /// The main site, the only origin allowed to frame the app.
    pub site: String,
}

impl AppOrigin {
    /// `host[:port]` as browsers send it in `Host` for the app origin.
    pub fn app_host(&self) -> &str {
        self.app.split_once("://").map_or(&self.app, |(_, h)| h)
    }
}

/// How cookies are scoped, derived from `FRONTEND_URL` the way `settings.py` does it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookiePolicy {
    pub domain: Option<String>,
    pub secure: bool,
    /// `None` leaves the attribute out, as Django did for a split deployment's session cookie.
    pub same_site: Option<&'static str>,
}

pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

fn get(env: Env, key: &str) -> Option<String> {
    env(key).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// `1/true/yes/on`, case-insensitive. Django's `bool(os.getenv(...))` made `DEBUG=False` true (B2).
pub fn parse_bool(value: Option<&str>) -> bool {
    matches!(value.map(str::to_ascii_lowercase).as_deref(), Some("1" | "true" | "yes" | "on"))
}

/// Whole seconds; 0 means off.
fn parse_secs(env: Env, name: &'static str, default: u64) -> Result<Option<Duration>, ConfigError> {
    let secs = match get(env, name) {
        Some(v) => v.parse::<u64>().map_err(|_| ConfigError::Invalid { name, reason: v })?,
        None => default,
    };
    Ok((secs > 0).then(|| Duration::from_secs(secs)))
}

/// A bare `scheme://host[:port]` origin, serialized as browsers send it in `Origin`.
fn parse_origin(env: Env, name: &'static str) -> Result<Option<String>, ConfigError> {
    let Some(url) = parse_url(env, name)? else { return Ok(None) };
    let invalid = |reason: &str| ConfigError::Invalid { name, reason: reason.to_owned() };
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(invalid("expected http(s)://host[:port]"));
    }
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() || !url.username().is_empty() {
        return Err(invalid("an origin has no path, query or credentials"));
    }
    Ok(Some(url.origin().ascii_serialization()))
}

/// Space-separated CSP sources, e.g. `wss://gw.example.com`; nothing that could end the directive.
fn parse_csp_sources(env: Env, name: &'static str, default: &str) -> Result<String, ConfigError> {
    let value = get(env, name).unwrap_or_else(|| default.to_owned());
    if value.chars().any(|c| matches!(c, ';' | ',' | '\'' | '"') || c.is_control()) {
        return Err(ConfigError::Invalid {
            name,
            reason: "expected space-separated sources such as wss://gw.example.com".into(),
        });
    }
    Ok(value.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn parse_app_origin(env: Env, cookie_domain: Option<&str>) -> Result<Option<AppOrigin>, ConfigError> {
    let (app, site) = (parse_origin(env, "APP_ORIGIN")?, parse_origin(env, "SITE_ORIGIN")?);
    let Some(app) = app else { return Ok(None) };
    let invalid = |name, reason: String| ConfigError::Invalid { name, reason };
    let site = site.ok_or_else(|| invalid("SITE_ORIGIN", "required when APP_ORIGIN is set".into()))?;
    let origin = AppOrigin { app, site };
    if origin.app == origin.site {
        return Err(invalid("APP_ORIGIN", "must differ from SITE_ORIGIN".into()));
    }
    // A Domain cookie that covers the app's host would hand it the session after all
    let app_host = Url::parse(&origin.app).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default();
    if let Some(domain) = cookie_domain {
        let domain = domain.trim_start_matches('.');
        if app_host == domain || app_host.ends_with(&format!(".{domain}")) {
            return Err(invalid(
                "APP_ORIGIN",
                format!("its host is inside the session cookie domain {domain}; use a host outside it"),
            ));
        }
    }
    Ok(Some(origin))
}

fn parse_url(env: Env, name: &'static str) -> Result<Option<Url>, ConfigError> {
    get(env, name).map(|v| Url::parse(&v).map_err(|e| ConfigError::Invalid { name, reason: e.to_string() })).transpose()
}

/// Accepts the `dj_database_url` forms Tabby's docs and compose files use and returns SeaORM's form.
pub fn translate_database_url(raw: &str) -> Result<String, ConfigError> {
    let invalid = |reason: &str| ConfigError::Invalid { name: "DATABASE_URL", reason: reason.to_owned() };
    let (scheme, rest) = raw.split_once("://").ok_or_else(|| invalid("expected <scheme>://..."))?;
    match scheme.to_ascii_lowercase().as_str() {
        "mysql" | "mariadb" | "mysql2" | "mysqlgis" => Ok(format!("mysql://{rest}")),
        "postgres" | "postgresql" | "pgsql" | "postgis" => Ok(format!("postgres://{rest}")),
        "sqlite" => {
            // dj_database_url: sqlite:///relative, sqlite:////absolute, sqlite:// or sqlite://:memory: in memory
            let path = rest.strip_prefix('/').unwrap_or(rest);
            if path.is_empty() || path == ":memory:" || rest == ":memory:" {
                Ok("sqlite::memory:".to_owned())
            } else if let Some(absolute) = path.strip_prefix('/') {
                Ok(format!("sqlite:///{absolute}?mode=rwc"))
            } else {
                Ok(format!("sqlite://{path}?mode=rwc"))
            }
        }
        other => Err(invalid(&format!("unsupported scheme {other:?}"))),
    }
}

impl Settings {
    pub fn from_process_env() -> Result<Self, ConfigError> {
        Self::from_env(&|key| std::env::var(key).ok())
    }

    pub fn from_env(env: Env) -> Result<Self, ConfigError> {
        let debug = parse_bool(get(env, "DEBUG").as_deref());
        let database_url =
            translate_database_url(&get(env, "DATABASE_URL").ok_or(ConfigError::Missing("DATABASE_URL"))?)?;
        let port = match get(env, "PORT") {
            Some(p) => p.parse().map_err(|_| ConfigError::Invalid { name: "PORT", reason: p })?,
            None => 80,
        };
        let secret_key = get(env, "SECRET_KEY")
            .or_else(|| get(env, "DJANGO_SECRET_KEY"))
            .unwrap_or_else(|| INSECURE_DEFAULT_KEY.to_owned());
        if secret_key == INSECURE_DEFAULT_KEY && !debug {
            return Err(ConfigError::Invalid {
                name: "SECRET_KEY",
                reason: "set SECRET_KEY (or DJANGO_SECRET_KEY); the insecure default is only allowed with DEBUG".into(),
            });
        }
        let gateway_tls = GatewayTls {
            ca: get(env, "CONNECTION_GATEWAY_AUTH_CA").map(PathBuf::from),
            certificate: get(env, "CONNECTION_GATEWAY_AUTH_CERTIFICATE").map(PathBuf::from),
            key: get(env, "CONNECTION_GATEWAY_AUTH_KEY").map(PathBuf::from),
            insecure: parse_bool(get(env, "CONNECTION_GATEWAY_TLS_INSECURE").as_deref()),
        };
        for (name, path) in [
            ("CONNECTION_GATEWAY_AUTH_CA", &gateway_tls.ca),
            ("CONNECTION_GATEWAY_AUTH_CERTIFICATE", &gateway_tls.certificate),
            ("CONNECTION_GATEWAY_AUTH_KEY", &gateway_tls.key),
        ] {
            if let Some(p) = path
                && !p.exists()
            {
                return Err(ConfigError::Invalid { name, reason: format!("{} does not exist", p.display()) });
            }
        }
        let min_payment = match get(env, "GITHUB_SPONSORS_MIN_PAYMENT") {
            Some(v) => {
                Some(v.parse().map_err(|_| ConfigError::Invalid { name: "GITHUB_SPONSORS_MIN_PAYMENT", reason: v })?)
            }
            None => None,
        };
        let social = SOCIAL_KEYS
            .iter()
            .filter_map(|k| get(env, &format!("SOCIAL_AUTH_{k}")).map(|v| ((*k).to_owned(), v)))
            .collect();
        // ALLOW_TABBY_SH_EMBED: this fork is a separate app, so tabby.sh is never trusted.
        // APP_DIST_STORAGE, NPM_REGISTRY: the server serves the Tabby app it was built with (`webapp/`).
        // FRONTEND_BUILD_DIR: the site comes from `LEPTOS_SITE_ROOT`.
        let ignored = [
            "GA_ID",
            "GA_DOMAIN",
            "DOCKERIZE_ARGS",
            "ALLOW_TABBY_SH_EMBED",
            "APP_DIST_STORAGE",
            "NPM_REGISTRY",
            "FRONTEND_BUILD_DIR",
        ]
        .into_iter()
        .filter(|k| get(env, k).is_some())
        .collect();
        let hsts = parse_secs(env, "HSTS_MAX_AGE", 31_536_000)?.map(|age| Hsts {
            max_age: age.as_secs(),
            include_subdomains: parse_bool(get(env, "HSTS_INCLUDE_SUBDOMAINS").as_deref()),
        });
        let frontend_url = parse_url(env, "FRONTEND_URL")?;
        let cors_extra_url = parse_url(env, "CORS_EXTRA_URL")?;
        let session_cookie_domain = get(env, "SESSION_COOKIE_DOMAIN");
        let cookie_domain = session_cookie_domain.clone().or_else(|| {
            cors_extra_url.as_ref().or(frontend_url.as_ref()).and_then(|u| u.host_str().map(str::to_owned))
        });
        Ok(Settings {
            database_url,
            port,
            debug,
            secret_key,
            frontend_url,
            backend_url: parse_url(env, "BACKEND_URL")?,
            cors_extra_url,
            session_cookie_domain,
            social,
            gateway_tls,
            gateway_require_login: get(env, "CONNECTION_GATEWAY_REQUIRE_LOGIN").is_none_or(|v| parse_bool(Some(&v))),
            github_eligible_sponsorships: get(env, "GITHUB_ELIGIBLE_SPONSORSHIPS")
                .map(|v| v.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect())
                .unwrap_or_default(),
            github_sponsors_min_payment: min_payment,
            http: HttpTimeouts {
                header: parse_secs(env, "HTTP_HEADER_TIMEOUT", 30)?,
                body: parse_secs(env, "HTTP_BODY_TIMEOUT", 30)?,
            },
            hsts,
            csp_gateway_sources: parse_csp_sources(env, "CSP_GATEWAY_SOURCES", "ws: wss:")?,
            app_origin: parse_app_origin(env, cookie_domain.as_deref())?,
            ignored,
        })
    }

    /// `SOCIAL_AUTH_<key>`, e.g. `social("GITHUB_KEY")`.
    pub fn social(&self, key: &str) -> Option<&str> {
        self.social.get(key).map(String::as_str)
    }

    /// The URL CORS and the cookie domain follow: `CORS_EXTRA_URL`, else `FRONTEND_URL`.
    pub fn cors_url(&self) -> Option<&Url> {
        self.cors_extra_url.as_ref().or(self.frontend_url.as_ref())
    }

    /// Origins allowed to call the API with credentials. Empty means CORS is off.
    pub fn cors_origins(&self) -> Vec<String> {
        let Some(url) = self.cors_url() else { return vec![] };
        vec![url.origin().ascii_serialization()]
    }

    /// Where a login lands when `next` is absent or refused.
    pub fn login_redirect_url(&self) -> String {
        match &self.frontend_url {
            // Url adds a "/" path to a bare origin; Django redirected to the value as written
            Some(u) if u.path() == "/" && u.query().is_none() => u.as_str().trim_end_matches('/').to_owned(),
            Some(u) => u.as_str().to_owned(),
            None => "/".to_owned(),
        }
    }

    /// Hosts an absolute `next` may point at, besides the request's own host (B3).
    pub fn redirect_hosts(&self) -> Vec<String> {
        [&self.frontend_url, &self.backend_url]
            .into_iter()
            .flatten()
            .filter_map(|u| {
                u.host_str().map(|h| match u.port() {
                    Some(p) => format!("{h}:{p}"),
                    None => h.to_owned(),
                })
            })
            .collect()
    }

    /// Hosts whose `Origin` passes the CSRF check on unsafe requests, besides the request's own.
    pub fn csrf_trusted_origins(&self) -> Vec<String> {
        let mut origins = self.cors_origins();
        if let Some(b) = &self.backend_url {
            origins.push(b.origin().ascii_serialization());
        }
        origins
    }

    pub fn session_cookie(&self) -> CookiePolicy {
        match self.cors_url() {
            None => CookiePolicy { domain: None, secure: false, same_site: Some("Lax") },
            Some(url) => CookiePolicy {
                domain: self.session_cookie_domain.clone().or_else(|| url.host_str().map(str::to_owned)),
                secure: url.scheme() == "https",
                same_site: None,
            },
        }
    }

    pub fn csrf_cookie(&self) -> CookiePolicy {
        match self.cors_url() {
            None => CookiePolicy { domain: None, secure: false, same_site: Some("Lax") },
            Some(url) => CookiePolicy {
                domain: url.host_str().map(str::to_owned),
                secure: url.scheme() == "https",
                same_site: Some("Lax"),
            },
        }
    }
}

/// The `SOCIAL_AUTH_*` variables the providers read, without the prefix.
pub const SOCIAL_KEYS: &[&str] = &[
    "GITHUB_KEY",
    "GITHUB_SECRET",
    "GITLAB_KEY",
    "GITLAB_SECRET",
    "GITLAB_API_URL",
    "GOOGLE_OAUTH2_KEY",
    "GOOGLE_OAUTH2_SECRET",
    "MICROSOFT_GRAPH_KEY",
    "MICROSOFT_GRAPH_SECRET",
    "AUTH0_DOMAIN",
    "AUTH0_KEY",
    "AUTH0_SECRET",
    "AUTH0_GROUPS_CLAIM",
    "OIDC_OIDC_ENDPOINT",
    "OIDC_KEY",
    "OIDC_SECRET",
    "OIDC_NAME",
    "OIDC_GROUPS_CLAIM",
    "AZUREAD_TENANT_OAUTH2_KEY",
    "AZUREAD_TENANT_OAUTH2_SECRET",
    "AZUREAD_TENANT_OAUTH2_TENANT_ID",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(pairs: &[(&str, &str)]) -> Result<Settings, ConfigError> {
        let map: BTreeMap<String, String> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        Settings::from_env(&move |k| map.get(k).cloned())
    }

    #[test]
    fn database_urls() {
        let cases = [
            ("mysql://root:123@db/tabby", "mysql://root:123@db/tabby"),
            ("mariadb://u:p@db:3306/tabby", "mysql://u:p@db:3306/tabby"),
            ("mysql2://u:p@db/tabby", "mysql://u:p@db/tabby"),
            ("postgres://u:p@pg/tabby", "postgres://u:p@pg/tabby"),
            ("postgresql://u:p@pg/tabby", "postgres://u:p@pg/tabby"),
            ("pgsql://u:p@pg/tabby", "postgres://u:p@pg/tabby"),
            ("sqlite:///db.sqlite3", "sqlite://db.sqlite3?mode=rwc"),
            ("sqlite:///data/db.sqlite3", "sqlite://data/db.sqlite3?mode=rwc"),
            ("sqlite:////data/db.sqlite3", "sqlite:///data/db.sqlite3?mode=rwc"),
            ("sqlite://", "sqlite::memory:"),
            ("sqlite://:memory:", "sqlite::memory:"),
        ];
        for (input, want) in cases {
            assert_eq!(translate_database_url(input).unwrap(), want, "{input}");
        }
        assert!(translate_database_url("oracle://x").is_err());
        assert!(translate_database_url("not a url").is_err());
    }

    #[test]
    fn debug_parsing() {
        for v in ["1", "true", "TRUE", "yes", "on"] {
            assert!(parse_bool(Some(v)), "{v}");
        }
        for v in ["0", "false", "False", "no", "off", ""] {
            assert!(!parse_bool(Some(v)), "{v}");
        }
        assert!(!parse_bool(None));
    }

    #[test]
    fn insecure_key_needs_debug() {
        assert!(settings(&[("DATABASE_URL", "sqlite://")]).is_err());
        assert!(settings(&[("DATABASE_URL", "sqlite://"), ("DEBUG", "1")]).is_ok());
        assert!(settings(&[("DATABASE_URL", "sqlite://"), ("DEBUG", "False")]).is_err());
        assert!(settings(&[("DATABASE_URL", "sqlite://"), ("DJANGO_SECRET_KEY", "k")]).is_ok());
    }

    #[test]
    fn split_deployment() {
        let s = settings(&[
            ("DATABASE_URL", "sqlite://"),
            ("SECRET_KEY", "k"),
            ("FRONTEND_URL", "https://frontend.test"),
            ("BACKEND_URL", "https://api.test:8443"),
        ])
        .unwrap();
        assert_eq!(s.cors_origins(), vec!["https://frontend.test"]);
        assert_eq!(
            s.session_cookie(),
            CookiePolicy { domain: Some("frontend.test".into()), secure: true, same_site: None }
        );
        assert_eq!(s.redirect_hosts(), vec!["frontend.test", "api.test:8443"]);
        assert_eq!(s.login_redirect_url(), "https://frontend.test");
        let s = settings(&[
            ("DATABASE_URL", "sqlite://"),
            ("SECRET_KEY", "k"),
            ("ALLOW_TABBY_SH_EMBED", "1"),
            ("FRONTEND_URL", "http://f.test"),
        ])
        .unwrap();
        assert_eq!(s.cors_origins(), vec!["http://f.test"]);
        assert_eq!(s.ignored, vec!["ALLOW_TABBY_SH_EMBED"]);
        assert!(!s.session_cookie().secure);
    }

    #[test]
    fn same_origin() {
        let s = settings(&[("DATABASE_URL", "sqlite://"), ("SECRET_KEY", "k"), ("GA_ID", "UA-1")]).unwrap();
        assert!(s.cors_origins().is_empty());
        assert_eq!(s.login_redirect_url(), "/");
        assert_eq!(s.session_cookie(), CookiePolicy { domain: None, secure: false, same_site: Some("Lax") });
        assert_eq!(s.ignored, vec!["GA_ID"]);
        assert!(s.gateway_require_login, "on by default");
    }

    #[test]
    fn gateway_login_can_be_turned_off() {
        for (v, want) in [("0", false), ("off", false), ("false", false), ("1", true), ("yes", true), ("", true)] {
            let s = settings(&[
                ("DATABASE_URL", "sqlite://"),
                ("SECRET_KEY", "k"),
                ("CONNECTION_GATEWAY_REQUIRE_LOGIN", v),
            ])
            .unwrap();
            assert_eq!(s.gateway_require_login, want, "{v:?}");
        }
    }

    #[test]
    fn sponsors() {
        let s = settings(&[
            ("DATABASE_URL", "sqlite://"),
            ("SECRET_KEY", "k"),
            ("GITHUB_ELIGIBLE_SPONSORSHIPS", "Eugeny, other"),
        ])
        .unwrap();
        assert_eq!(s.github_eligible_sponsorships, vec!["eugeny", "other"]);
        assert_eq!(s.github_sponsors_min_payment, None);
    }

    #[test]
    fn http_timeouts() {
        let s = settings(&[("DATABASE_URL", "sqlite://"), ("SECRET_KEY", "k")]).unwrap();
        assert_eq!(s.http.header, Some(Duration::from_secs(30)));
        assert_eq!(s.http.body, Some(Duration::from_secs(30)));
        let s = settings(&[
            ("DATABASE_URL", "sqlite://"),
            ("SECRET_KEY", "k"),
            ("HTTP_HEADER_TIMEOUT", "5"),
            ("HTTP_BODY_TIMEOUT", "0"),
        ])
        .unwrap();
        assert_eq!(s.http, HttpTimeouts { header: Some(Duration::from_secs(5)), body: None });
        assert!(
            settings(&[("DATABASE_URL", "sqlite://"), ("SECRET_KEY", "k"), ("HTTP_HEADER_TIMEOUT", "5s")]).is_err()
        );
    }

    #[test]
    fn hsts_and_csp() {
        let s = settings(&[("DATABASE_URL", "sqlite://"), ("SECRET_KEY", "k")]).unwrap();
        assert_eq!(s.hsts.unwrap().header(), "max-age=31536000");
        assert_eq!(s.csp_gateway_sources, "ws: wss:");
        let s = settings(&[
            ("DATABASE_URL", "sqlite://"),
            ("SECRET_KEY", "k"),
            ("HSTS_MAX_AGE", "600"),
            ("HSTS_INCLUDE_SUBDOMAINS", "1"),
            ("CSP_GATEWAY_SOURCES", " wss://gw.example.com   wss://gw2.example.com "),
        ])
        .unwrap();
        assert_eq!(s.hsts.unwrap().header(), "max-age=600; includeSubDomains");
        assert_eq!(s.csp_gateway_sources, "wss://gw.example.com wss://gw2.example.com");
        let s = settings(&[("DATABASE_URL", "sqlite://"), ("SECRET_KEY", "k"), ("HSTS_MAX_AGE", "0")]).unwrap();
        assert_eq!(s.hsts, None);
        for bad in ["wss:; script-src *", "'unsafe-inline'", "a,b", "a\nb"] {
            let r = settings(&[("DATABASE_URL", "sqlite://"), ("SECRET_KEY", "k"), ("CSP_GATEWAY_SOURCES", bad)]);
            assert!(r.is_err(), "{bad}");
        }
    }

    #[test]
    fn app_origin() {
        let base = [("DATABASE_URL", "sqlite://"), ("SECRET_KEY", "k")];
        let with = |extra: &[(&str, &str)]| settings(&[&base[..], extra].concat());
        assert_eq!(with(&[]).unwrap().app_origin, None);
        let s = with(&[("APP_ORIGIN", "https://term.example.net/"), ("SITE_ORIGIN", "https://tabby.example.com")]);
        let o = s.unwrap().app_origin.unwrap();
        assert_eq!(o, AppOrigin { app: "https://term.example.net".into(), site: "https://tabby.example.com".into() });
        assert_eq!(o.app_host(), "term.example.net");
        let o = with(&[("APP_ORIGIN", "http://localhost:9090"), ("SITE_ORIGIN", "http://127.0.0.1:9090")]);
        assert_eq!(o.unwrap().app_origin.unwrap().app_host(), "localhost:9090");
        // SITE_ORIGIN is required, paths aren't origins, the two must differ
        assert!(with(&[("APP_ORIGIN", "https://term.example.net")]).is_err());
        assert!(with(&[("APP_ORIGIN", "https://term.example.net/app"), ("SITE_ORIGIN", "https://a.test")]).is_err());
        assert!(with(&[("APP_ORIGIN", "ftp://term.example.net"), ("SITE_ORIGIN", "https://a.test")]).is_err());
        assert!(with(&[("APP_ORIGIN", "https://a.test"), ("SITE_ORIGIN", "https://a.test/")]).is_err());
        // A session cookie domain covering the app host would send it the session
        let covered = with(&[
            ("APP_ORIGIN", "https://term.example.com"),
            ("SITE_ORIGIN", "https://tabby.example.com"),
            ("SESSION_COOKIE_DOMAIN", ".example.com"),
        ]);
        assert!(covered.is_err());
        let apart = with(&[
            ("APP_ORIGIN", "https://term.example.net"),
            ("SITE_ORIGIN", "https://tabby.example.com"),
            ("SESSION_COOKIE_DOMAIN", ".example.com"),
        ]);
        assert!(apart.is_ok());
    }
}
