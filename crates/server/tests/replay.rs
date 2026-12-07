//! Replays the Phase 0 contract fixtures against the Rust router. See `tests/replay/README.md`.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use http::{HeaderMap, Request, Response, header};
use regex::Regex;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, DatabaseConnection};
use serde_json::{Map, Value, json};
use tabby_core::config::Settings;
use tabby_core::entities::{config, user};
use tabby_core::{db, util};
use tabby_server::{AppState, build_router, csrf};
use tower::ServiceExt;

mod mock_github;

const ALICE_TOKEN: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const BOB_TOKEN: &str = "b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0";
const COMPARED: &[&str] = &[
    "content-type",
    "location",
    "content-security-policy",
    "x-frame-options",
    "x-content-type-options",
    "referrer-policy",
    "cache-control",
    "access-control-allow-origin",
    "access-control-allow-credentials",
    "access-control-allow-methods",
    "access-control-allow-headers",
    "access-control-max-age",
];
const MUST_BE_ABSENT: &[&str] = &[
    "location",
    "content-security-policy",
    "access-control-allow-origin",
    "access-control-allow-credentials",
    "access-control-allow-methods",
];

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/contract")
}

fn enabled() -> BTreeSet<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/replay/enabled");
    let mut out = BTreeSet::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        out.extend(text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_owned));
    }
    out
}

/// The files the Django container served, as far as the fixtures need them.
struct Sandbox {
    _dir: tempfile::TempDir,
    frontend: PathBuf,
    storage: PathBuf,
    cert: PathBuf,
}

fn sandbox() -> Sandbox {
    let dir = tempfile::tempdir().unwrap();
    let frontend = dir.path().join("frontend");
    std::fs::create_dir_all(&frontend).unwrap();
    for page in ["index.html", "terminal.html", "demo.html"] {
        std::fs::write(
            frontend.join(page),
            "<html><head><meta content=\"{{backendURL}}\"><title>Tabby</title></head></html>",
        )
        .unwrap();
    }
    std::fs::write(frontend.join("index.js"), "/* index */").unwrap();
    let storage = dir.path().join("app-dist");
    let pkg = storage.join("1.0.187-nightly.1/tabby-web-container");
    std::fs::create_dir_all(&pkg).unwrap();
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(fixtures().join("same-origin/app-dist-file.json")).unwrap())
            .unwrap();
    std::fs::write(pkg.join("package.json"), serde_json::to_string_pretty(&file["response"]["body"]).unwrap()).unwrap();
    let cert = dir.path().join("client.pem");
    std::fs::write(&cert, "not a real certificate").unwrap();
    Sandbox { frontend, storage, cert, _dir: dir }
}

fn settings(variant: &str, sb: &Sandbox) -> Settings {
    let mut env: HashMap<&str, String> = [
        ("DATABASE_URL", "sqlite://:memory:".to_owned()),
        ("SECRET_KEY", "contract-not-secret".to_owned()),
        ("SOCIAL_AUTH_OIDC_OIDC_ENDPOINT", "http://oidc.invalid".to_owned()),
        ("SOCIAL_AUTH_OIDC_KEY", "tabby-web".to_owned()),
        ("SOCIAL_AUTH_OIDC_SECRET", "contract-secret".to_owned()),
        ("SOCIAL_AUTH_GITHUB_KEY", "gh-client".to_owned()),
        ("SOCIAL_AUTH_GITHUB_SECRET", "gh-secret".to_owned()),
        ("CONNECTION_GATEWAY_AUTH_CERTIFICATE", sb.cert.display().to_string()),
        ("CONNECTION_GATEWAY_AUTH_KEY", sb.cert.display().to_string()),
        ("FRONTEND_BUILD_DIR", sb.frontend.display().to_string()),
        ("APP_DIST_STORAGE", format!("file://{}", sb.storage.display().to_string().replace('\\', "/"))),
    ]
    .into_iter()
    .collect();
    match variant {
        "split-https" => {
            env.insert("FRONTEND_URL", "https://frontend.test".into());
            env.insert("BACKEND_URL", "https://tabby-split".into());
        }
        "split-http" => {
            env.insert("FRONTEND_URL", "http://frontend.test".into());
            env.insert("BACKEND_URL", "http://tabby-split-http".into());
        }
        _ => {}
    }
    Settings::from_env(&|k| env.get(k).cloned()).unwrap()
}

fn host(variant: &str) -> &'static str {
    match variant {
        "split-https" => "tabby-split",
        "split-http" => "tabby-split-http",
        _ => "tabby",
    }
}

async fn add_user(db: &DatabaseConnection, username: &str, email: &str, token: &str) -> user::Model {
    let now = util::now();
    user::ActiveModel {
        password: Set(util::unusable_password()),
        last_login: Set(None),
        is_superuser: Set(false),
        username: Set(username.into()),
        first_name: Set(String::new()),
        last_name: Set(String::new()),
        email: Set(email.into()),
        is_staff: Set(false),
        is_active: Set(true),
        date_joined: Set(now),
        active_version: Set(None),
        custom_connection_gateway: Set(None),
        custom_connection_gateway_token: Set(None),
        created_at: Set(now),
        modified_at: Set(now),
        active_config_id: Set(None),
        config_sync_token: Set(token.into()),
        force_pro: Set(false),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
}

async fn add_config(db: &DatabaseConnection, user_id: i64, name: &str, content: &str, version: Option<&str>) -> i64 {
    let now = util::now();
    config::ActiveModel {
        content: Set(content.into()),
        last_used_with_version: Set(version.map(str::to_owned)),
        created_at: Set(now),
        modified_at: Set(now),
        user_id: Set(user_id),
        name: Set(name.into()),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
    .id
}

/// `contract/seed.py`.
async fn seed(db: &DatabaseConnection) {
    let alice = add_user(db, "alice", "alice@example.test", ALICE_TOKEN).await;
    let bob = add_user(db, "bob", "bob@example.test", BOB_TOKEN).await;
    let main = add_config(db, alice.id, "Alice main", r#"{"theme": "dark"}"#, Some("1.0.187-nightly.1")).await;
    add_config(db, alice.id, "Alice spare", "{}", None).await;
    add_config(db, bob.id, "Bob main", r#"{"secret": "bob"}"#, None).await;
    let mut alice: user::ActiveModel = alice.into();
    alice.active_config_id = Set(Some(main));
    alice.update(db).await.unwrap();
}

/// Signs a client in through the real flow: the login redirect, then the callback with the persona's code
/// against the mock GitHub. Returns the callback's response for the step's `case`.
async fn login(app: &Router, variant: &str, jar: &mut BTreeMap<String, String>, step: &Value) -> Response<Body> {
    let provider = step["provider"].as_str().unwrap();
    let mut path = format!("/api/1/auth/social/login/{provider}/");
    if let Some(next) = step["next"].as_str() {
        path.push_str(&format!("?next={}", urlencoding_component(next)));
    }
    let res = app.clone().oneshot(request(variant, &browser(&path, jar), jar)).await.unwrap();
    assert_eq!(res.status(), 302, "login redirect for {step}");
    update_jar(jar, &parse_cookies(res.headers()));
    let location = url::Url::parse(res.headers()[header::LOCATION].to_str().unwrap()).unwrap();
    let query: HashMap<String, String> = location.query_pairs().into_owned().collect();
    let callback = url::Url::parse(&query["redirect_uri"]).unwrap();
    let persona = step["persona"].as_str().unwrap();
    let path = format!("{}?code={persona}&state={}", callback.path(), query["state"]);
    app.clone().oneshot(request(variant, &browser(&path, jar), jar)).await.unwrap()
}

/// A GET that sends every cookie in the jar, as a browser following redirects would.
fn browser(path: &str, jar: &BTreeMap<String, String>) -> Value {
    json!({"method": "GET", "path": path, "cookies": jar.keys().collect::<Vec<_>>()})
}

fn urlencoding_component(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn substitute(s: &str) -> String {
    s.replace("<alice-token>", ALICE_TOKEN).replace("<bob-token>", BOB_TOKEN).replace("<sync-token>", &"f".repeat(128))
}

fn request(variant: &str, req: &Value, jar: &BTreeMap<String, String>) -> Request<Body> {
    // The test client sends what a browser would: characters a URI can't hold, percent-encoded
    let path: String = substitute(req["path"].as_str().unwrap())
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && !"\\\"<>{}|^`".contains(c) {
                c.to_string()
            } else {
                format!("%{:02X}", c as u32)
            }
        })
        .collect();
    let mut builder =
        Request::builder().method(req["method"].as_str().unwrap()).uri(&path).header(header::HOST, host(variant));
    let mut has_type = false;
    for (name, value) in req["headers"].as_object().into_iter().flatten() {
        let value = value.as_str().unwrap();
        let value = if value == "<csrf-token>" {
            jar.get(csrf::COOKIE).cloned().unwrap_or_default()
        } else {
            substitute(value)
        };
        has_type |= name.eq_ignore_ascii_case("content-type");
        builder = builder.header(name.as_str(), value);
    }
    let cookies: Vec<String> = req["cookies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n.as_str())
        .filter_map(|n| jar.get(n).map(|v| format!("{n}={v}")))
        .collect();
    if !cookies.is_empty() {
        builder = builder.header(header::COOKIE, cookies.join("; "));
    }
    let body = match &req["body"] {
        Value::Null => Body::empty(),
        Value::String(s) => Body::from(s.clone()),
        v => {
            if !has_type {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
            }
            Body::from(v.to_string())
        }
    };
    builder.body(body).unwrap()
}

#[derive(Debug, PartialEq)]
struct Cookie {
    name: String,
    value: String,
    attributes: BTreeMap<String, Value>,
}

fn parse_cookies(headers: &HeaderMap) -> Vec<Cookie> {
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| {
            let mut parts = v.to_str().unwrap().split(';').map(str::trim);
            let (name, value) = parts.next().unwrap().split_once('=').unwrap();
            let attributes = parts
                .map(|p| match p.split_once('=') {
                    Some((k, v)) => (k.to_ascii_lowercase(), Value::String(v.to_owned())),
                    None => (p.to_ascii_lowercase(), Value::Bool(true)),
                })
                .collect();
            Cookie { name: name.into(), value: value.trim_matches('"').into(), attributes }
        })
        .collect()
}

fn update_jar(jar: &mut BTreeMap<String, String>, cookies: &[Cookie]) {
    for c in cookies {
        if c.attributes.get("max-age") == Some(&json!("0")) {
            jar.remove(&c.name);
        } else {
            jar.insert(c.name.clone(), c.value.clone());
        }
    }
}

fn placeholder_regex(expected: &str) -> Regex {
    let mut pattern = regex::escape(expected);
    for (placeholder, re) in [
        ("<datetime>", r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z"),
        ("<date>", r"\d{4}-\d\d-\d\d"),
        ("<sync-token>", "[0-9a-f]{128}"),
        ("<hex64>", "[0-9a-f]{64}"),
        ("<alice-token>", ALICE_TOKEN),
        ("<bob-token>", BOB_TOKEN),
        ("<value>", ".+"),
    ] {
        // escape() turns `-` into `\-`, so match the placeholders as escaped
        pattern = pattern.replace(&regex::escape(placeholder), re);
    }
    let generic = Regex::new(r"<[a-z0-9\\\-]+>").unwrap();
    Regex::new(&format!("^{}$", generic.replace_all(&pattern, "[^&]+"))).unwrap()
}

fn match_json(expected: &Value, actual: &Value, at: &str, errors: &mut Vec<String>) {
    match (expected, actual) {
        (Value::String(e), Value::String(a)) if e.contains('<') => {
            if !placeholder_regex(e).is_match(a) {
                errors.push(format!("{at}: expected {e:?}, got {a:?}"));
            }
        }
        (Value::Object(e), Value::Object(a)) => {
            let keys: BTreeSet<_> = e.keys().chain(a.keys()).collect();
            for k in keys {
                match (e.get(k), a.get(k)) {
                    (Some(ev), Some(av)) => match_json(ev, av, &format!("{at}.{k}"), errors),
                    (Some(_), None) => errors.push(format!("{at}.{k}: missing")),
                    // Fields the plan adds to the user API on purpose
                    (None, Some(_)) if ["is_staff", "roles", "connection_limit"].contains(&k.as_str()) => {}
                    (None, Some(av)) => errors.push(format!("{at}.{k}: unexpected {av}")),
                    (None, None) => {}
                }
            }
        }
        (Value::Array(e), Value::Array(a)) if e.len() == a.len() => {
            for (i, (ev, av)) in e.iter().zip(a).enumerate() {
                match_json(ev, av, &format!("{at}[{i}]"), errors);
            }
        }
        (e, a) if e == a => {}
        (e, a) => errors.push(format!("{at}: expected {e}, got {a}")),
    }
}

fn compare(fixture: &Value, status: u16, headers: &HeaderMap, cookies: &[Cookie], body: &[u8]) -> Vec<String> {
    let expected = &fixture["response"];
    let mut errors = vec![];
    if expected["status"] != json!(status) {
        errors.push(format!("status: expected {}, got {status}", expected["status"]));
    }
    for name in COMPARED {
        let actual = headers.get(*name).map(|v| v.to_str().unwrap().to_owned());
        match (expected["headers"].get(*name).and_then(Value::as_str), actual) {
            (Some(e), Some(a)) if placeholder_regex(e).is_match(&a) => {}
            (Some(e), a) => errors.push(format!("header {name}: expected {e:?}, got {a:?}")),
            (None, Some(a)) if MUST_BE_ABSENT.contains(name) => errors.push(format!("header {name}: unexpected {a:?}")),
            (None, _) => {}
        }
    }
    let empty = vec![];
    let expected_cookies = expected["set_cookie"].as_array().unwrap_or(&empty);
    let want: BTreeSet<&str> = expected_cookies.iter().map(|c| c["name"].as_str().unwrap()).collect();
    let got: BTreeSet<&str> = cookies.iter().map(|c| c.name.as_str()).collect();
    if want != got {
        errors.push(format!("set-cookie: expected {expected_cookies:?}, got {cookies:?}"));
    }
    for e in expected_cookies {
        let Some(a) = cookies.iter().find(|c| c.name == e["name"].as_str().unwrap()) else { continue };
        let mut sub = vec![];
        match_json(&e["value"], &json!(a.value), &format!("cookie {}", a.name), &mut sub);
        let mut attrs: Map<String, Value> = a.attributes.clone().into_iter().collect();
        if attrs.contains_key("expires") {
            attrs.insert("expires".into(), json!("<date>"));
        }
        let mut want = e["attributes"].as_object().cloned().unwrap_or_default();
        want.insert("expires".into(), json!("<date>"));
        if Value::Object(want.clone()) != Value::Object(attrs.clone()) {
            sub.push(format!("cookie {}: attributes expected {want:?}, got {attrs:?}", a.name));
        }
        errors.extend(sub);
    }
    if let Some(e) = expected.get("body") {
        match serde_json::from_slice::<Value>(body) {
            Ok(a) => match_json(e, &a, "body", &mut errors),
            Err(_) => errors.push(format!("body: expected JSON {e}, got {:?}", String::from_utf8_lossy(body))),
        }
    }
    errors
}

fn read_fixture(dir: &Path, case: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{case}.json"))).unwrap()).unwrap()
}

async fn replay(variant: &str, enabled: &BTreeSet<String>) -> (usize, Vec<String>) {
    let sb = sandbox();
    let settings = settings(variant, &sb);
    let conn = db::connect(&settings.database_url).await.unwrap();
    db::migrate(&conn).await.unwrap();
    seed(&conn).await;
    let github = mock_github::start().await;
    let mut state = AppState::new(settings, conn.clone());
    state.oauth = Arc::new(mock_github::client(state.settings.clone(), &github));
    let app: Router = build_router(state);

    let dir = fixtures().join(variant);
    let sequence: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("_sequence.json")).unwrap()).unwrap();
    let mut jars: HashMap<String, BTreeMap<String, String>> = HashMap::new();
    let mut checked = 0;
    let mut failures = vec![];
    for step in sequence["steps"].as_array().unwrap() {
        let (case, res, jar) = if let Some(l) = step.get("login") {
            let jar = jars.entry(l["client"].as_str().unwrap().into()).or_default();
            let res = login(&app, variant, jar, l).await;
            match l["case"].as_str() {
                Some(case) => (case, res, jar),
                None => {
                    update_jar(jar, &parse_cookies(res.headers()));
                    continue;
                }
            }
        } else {
            let case = step["case"].as_str().unwrap();
            let fixture = read_fixture(&dir, case);
            let jar = jars.entry(step["client"].as_str().unwrap().into()).or_default();
            let res = app.clone().oneshot(request(variant, &fixture["request"], jar)).await.unwrap();
            (case, res, jar)
        };
        let fixture = read_fixture(&dir, case);
        let status = res.status().as_u16();
        let headers = res.headers().clone();
        let body = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let cookies = parse_cookies(&headers);
        update_jar(jar, &cookies);
        if enabled.contains(case) || enabled.contains(&format!("{variant}/{case}")) {
            checked += 1;
            for e in compare(&fixture, status, &headers, &cookies, &body) {
                failures.push(format!("{variant}/{case}: {e}"));
            }
        }
    }
    (checked, failures)
}

#[tokio::test]
async fn contract() {
    let enabled = enabled();
    let mut checked = 0;
    let mut failures = vec![];
    for variant in ["same-origin", "split-https", "split-http"] {
        let (n, f) = replay(variant, &enabled).await;
        checked += n;
        failures.extend(f);
    }
    assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.join("\n"));
    assert!(checked > 0, "no enabled cases ran");
    eprintln!("{checked} fixture cases matched");
}
