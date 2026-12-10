//! Content Security Policies, HSTS, and the Tabby app on its own origin (`APP_ORIGIN`).
mod common;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use common::*;
use http::{HeaderMap, Request, StatusCode, header};
use leptos::config::LeptosOptions;
use sea_orm::EntityTrait;
use serde_json::{Map, Value, json};
use tabby_core::entities::user;
use tabby_server::web::WebAssets;
use tabby_server::{AppState, build_router};
use tower::ServiceExt;

async fn get(app: &Router, host: &str, path: &str, extra: &[(&str, &str)]) -> (StatusCode, HeaderMap, String) {
    let mut req = Request::builder().uri(path).header(header::HOST, host).header(header::ACCEPT, "text/html");
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    let res = app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let body = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, headers, String::from_utf8_lossy(&body).into_owned())
}

fn csp(h: &HeaderMap) -> &str {
    h[header::CONTENT_SECURITY_POLICY].to_str().unwrap()
}

/// A built site with just the Tabby app's entry point in it.
fn with_site(mut state: AppState, site: &std::path::Path) -> Router {
    std::fs::create_dir_all(site.join("tabby-app/assets")).unwrap();
    std::fs::write(site.join("tabby-app/index.html"), "<html>tabby</html>").unwrap();
    std::fs::write(site.join("tabby-app/assets/index-abc.js"), "1").unwrap();
    state.leptos = LeptosOptions::builder().output_name("tabby-web").site_root(site.display().to_string()).build();
    state.web = Arc::new(WebAssets::load(site));
    build_router(state)
}

#[tokio::test]
async fn pages_carry_a_nonce_policy() {
    let _pages = common::rendering_pages().await;
    let e = env().await;
    let (status, h, body) = get(&e.app, "tabby", "/", &[]).await;
    assert_eq!(status, StatusCode::OK);
    let policy = csp(&h);
    let nonce = policy.split("'nonce-").nth(1).and_then(|r| r.split('\'').next()).expect(policy);
    assert!(nonce.len() >= 22, "{nonce}");
    assert!(policy.contains("frame-ancestors 'none'") && policy.contains("frame-src 'self'"), "{policy}");
    assert!(policy.contains("connect-src 'self' ws: wss:"), "{policy}");
    // Every inline script carries the nonce; scripts with a src are covered by 'self'
    let scripts: Vec<&str> = body.split("<script").skip(1).map(|s| &s[..s.find('>').unwrap()]).collect();
    assert!(!scripts.is_empty());
    for tag in scripts {
        assert!(tag.contains(" src=") || tag.contains(&format!("nonce=\"{nonce}\"")), "<script{tag}>");
    }
    let (_, h2, _) = get(&e.app, "tabby", "/", &[]).await;
    assert_ne!(csp(&h2), policy, "a fresh nonce per response");
    assert_eq!(h[header::X_FRAME_OPTIONS], "DENY");
}

#[tokio::test]
async fn other_responses_get_the_fallback_policy() {
    let _pages = common::rendering_pages().await;
    let e = env().await;
    let (_, h, _) = get(&e.app, "tabby", "/api/1/versions", &[]).await;
    assert_eq!(csp(&h), "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'");
}

#[tokio::test]
async fn gateway_sources_are_configurable() {
    let _pages = common::rendering_pages().await;
    let e = env_with(&[("CSP_GATEWAY_SOURCES", "wss://gw.example.com")]).await;
    let (_, h, _) = get(&e.app, "tabby", "/login", &[]).await;
    assert!(csp(&h).contains("connect-src 'self' wss://gw.example.com;"), "{}", csp(&h));
}

#[tokio::test]
async fn hsts_only_over_https() {
    let _pages = common::rendering_pages().await;
    let e = env().await;
    let (_, h, _) = get(&e.app, "tabby", "/api/1/versions", &[]).await;
    assert!(!h.contains_key(header::STRICT_TRANSPORT_SECURITY));
    let (_, h, _) = get(&e.app, "tabby", "/api/1/versions", &[("x-forwarded-proto", "https")]).await;
    assert_eq!(h[header::STRICT_TRANSPORT_SECURITY], "max-age=31536000");
    let e = env_with(&[("HSTS_MAX_AGE", "0")]).await;
    let (_, h, _) = get(&e.app, "tabby", "/", &[("x-forwarded-proto", "https")]).await;
    assert!(!h.contains_key(header::STRICT_TRANSPORT_SECURITY));
}

#[tokio::test]
async fn same_origin_terminal() {
    let _pages = common::rendering_pages().await;
    let site = tempfile::tempdir().unwrap();
    let app = with_site(seeded(&[]).await, site.path());
    for path in ["/terminal", "/tabby-app/index.html", "/tabby-app/assets/index-abc.js"] {
        let (status, h, _) = get(&app, "tabby", path, &[]).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(h[header::X_FRAME_OPTIONS], "SAMEORIGIN", "{path}");
        let policy = csp(&h);
        assert!(policy.starts_with("default-src 'self'; script-src 'self' 'wasm-unsafe-eval';"), "{path}: {policy}");
        assert!(policy.ends_with("frame-ancestors 'self'"), "{path}: {policy}");
    }
}

async fn alice_session(state: &AppState) -> String {
    let alice = user::Entity::find().all(&state.db).await.unwrap().into_iter().find(|u| u.username == "alice");
    let data: Map<String, Value> =
        [("_auth_user_id".to_owned(), json!(alice.unwrap().id.to_string()))].into_iter().collect();
    tabby_server::session::store_new(&state.db, &data).await.unwrap()
}

#[tokio::test]
async fn separate_app_origin() {
    let _pages = common::rendering_pages().await;
    let site = tempfile::tempdir().unwrap();
    let state = seeded(&[("APP_ORIGIN", "http://term.test:8080"), ("SITE_ORIGIN", "http://tabby.test:8080")]).await;
    let session = format!("sessionid={}", alice_session(&state).await);
    let app = with_site(state, site.path());
    let (main, term) = ("tabby.test:8080", "term.test:8080");

    // The app origin: the app, framed by the site only, and nothing else
    for path in ["/terminal", "/tabby-app/index.html", "/tabby-app/assets/index-abc.js"] {
        let (status, h, _) = get(&app, term, path, &[]).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert!(!h.contains_key(header::X_FRAME_OPTIONS), "{path}");
        assert!(csp(&h).ends_with("frame-ancestors http://tabby.test:8080"), "{path}: {}", csp(&h));
    }
    let (status, h, _) = get(&app, term, "/", &[]).await;
    assert_eq!((status, h[header::LOCATION].to_str().unwrap()), (StatusCode::FOUND, "http://tabby.test:8080"));
    for path in ["/api/1/user", "/api/1/configs", "/login", "/admin", "/pkg/tabby-web.js", "/bridge/bridge.js"] {
        let (status, h, _) = get(&app, term, path, &[("cookie", &session)]).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert!(!h.contains_key(header::SET_COOKIE), "{path}");
    }
    let req = Request::post("/_sf/admin/me")
        .header(header::HOST, term)
        .header(header::COOKIE, &session)
        .header("sec-fetch-site", "same-origin")
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.clone().oneshot(req).await.unwrap().status(), StatusCode::NOT_FOUND);
    // Naming the app origin in either host header is enough to land there
    let (status, _, _) = get(&app, main, "/api/1/user", &[("cookie", &session), ("x-forwarded-host", term)]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The site: no app of its own any more, and its pages may frame only the app origin
    for path in ["/terminal", "/tabby-app/index.html"] {
        let (status, _, _) = get(&app, main, path, &[]).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    let (status, h, body) = get(&app, main, "/", &[("cookie", &session)]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(csp(&h).contains("frame-src http://term.test:8080;"), "{}", csp(&h));
    assert!(body.contains(r#"<meta name="tabby-app-origin" content="http://term.test:8080""#), "{body}");
    let (status, _, _) = get(&app, main, "/api/1/user", &[("cookie", &session)]).await;
    assert_eq!(status, StatusCode::OK);
}
