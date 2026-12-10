//! The Leptos UI as the server mounts it: SSR status and headers (in place of the Angular `index-*` replay
//! cases), session-only access, the `/_sf/` origin guard, B15 and an audited admin toggle.
mod common;

use axum::Router;
use axum::body::Body;
use bytes::Bytes;
use common::*;
use http::{HeaderMap, Request, StatusCode, header};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, DatabaseConnection, EntityTrait, IntoActiveModel};
use serde_json::{Map, Value, json};
use tabby_core::entities::{social_auth, user};
use tabby_core::util;
use tower::ServiceExt;

async fn session_for(db: &DatabaseConnection, user_id: i64) -> String {
    let data: Map<String, Value> = [("_auth_user_id".to_owned(), json!(user_id.to_string()))].into_iter().collect();
    tabby_server::session::store_new(db, &data).await.unwrap()
}

async fn make_staff(db: &DatabaseConnection, name: &str, superuser: bool) -> user::Model {
    let u = user::Entity::find().all(db).await.unwrap().into_iter().find(|u| u.username == name).unwrap();
    let mut am = u.into_active_model();
    am.is_staff = Set(true);
    am.is_superuser = Set(superuser);
    am.update(db).await.unwrap()
}

async fn link(db: &DatabaseConnection, user_id: i64, provider: &str, uid: &str) -> i32 {
    let now = util::now();
    social_auth::ActiveModel {
        provider: Set(provider.into()),
        uid: Set(uid.into()),
        extra_data: Set(json!({"login": uid, "access_token": "gho_secret"}).to_string()),
        user_id: Set(user_id),
        created: Set(now),
        modified: Set(now),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap()
    .id
}

enum Who<'a> {
    Anonymous,
    Session(&'a str),
    Token(&'a str),
}

async fn send(app: &Router, req: http::request::Builder, who: &Who<'_>, body: Body) -> (StatusCode, HeaderMap, Bytes) {
    let req = match who {
        Who::Anonymous => req,
        Who::Session(key) => req.header(header::COOKIE, format!("sessionid={key}")),
        Who::Token(t) => req.header(header::AUTHORIZATION, format!("Bearer {t}")),
    };
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    (status, headers, axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap())
}

async fn page(app: &Router, path: &str, who: &Who<'_>) -> (StatusCode, HeaderMap, String) {
    // leptos_axum only turns a redirect into a 302 for requests that accept HTML, as browsers' do
    let req = Request::builder().uri(path).header(header::HOST, "tabby").header(header::ACCEPT, "text/html");
    let (s, h, b) = send(app, req, who, Body::empty()).await;
    (s, h, String::from_utf8_lossy(&b).into_owned())
}

/// A server function call as the hydrated page makes it (form-encoded POST from our own origin).
async fn server_fn(app: &Router, path: &str, form: &str, who: &Who<'_>, site: &str) -> (StatusCode, String) {
    let req = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::HOST, "tabby")
        .header("sec-fetch-site", site)
        // The functions taking JSON (`input = Json`) get it; the rest are URL-encoded
        .header(
            header::CONTENT_TYPE,
            if form.starts_with('{') { "application/json" } else { "application/x-www-form-urlencoded" },
        );
    let (s, _, b) = send(app, req, who, Body::from(form.to_owned())).await;
    (s, String::from_utf8_lossy(&b).into_owned())
}

#[tokio::test]
async fn pages_render_with_django_headers() {
    let _pages = common::rendering_pages().await;
    let e = env().await;
    for path in ["/", "/login"] {
        let (status, h, body) = page(&e.app, path, &Who::Anonymous).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert!(h[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"), "{path}");
        assert_eq!(h[header::X_FRAME_OPTIONS], "DENY", "{path}");
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{path}");
        assert!(body.contains("/pkg/tabby-web"), "{path}: hydration scripts");
        assert!(!h.contains_key(header::SET_COOKIE), "{path}: anonymous pages set no cookie");
    }
    let (status, h, _) = page(&e.app, "/app", &Who::Anonymous).await;
    assert_eq!((status, h.get(header::LOCATION).map(|v| v.to_str().unwrap())), (StatusCode::FOUND, Some("/")));
    // Angular-only pages are gone; unknown paths keep Django's 404 page
    for path in ["/about", "/about/features", "/static/main.js", "/nope"] {
        let (status, _, body) = page(&e.app, path, &Who::Anonymous).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert!(body.contains("<h1>Not Found</h1>"), "{path}");
    }
    // The API still wins over the UI's fallback
    let (status, _, _) = page(&e.app, "/api/1/versions", &Who::Anonymous).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn logged_in_page_leaves_the_xsrf_cookie_for_logout() {
    let _pages = common::rendering_pages().await;
    let e = env().await;
    let alice = user::Entity::find().all(&e.db).await.unwrap().into_iter().find(|u| u.username == "alice").unwrap();
    let key = session_for(&e.db, alice.id).await;
    let (status, h, body) = page(&e.app, "/", &Who::Session(&key)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Alice main"), "SSR lists the viewer's configs");
    assert!(!body.contains("Bob main"));
    let cookies: Vec<_> = h.get_all(header::SET_COOKIE).iter().map(|v| v.to_str().unwrap().to_owned()).collect();
    assert!(cookies.iter().any(|c| c.starts_with("XSRF-TOKEN=")), "{cookies:?}");
}

#[tokio::test]
async fn admin_zone_is_session_and_staff_only() {
    let _pages = common::rendering_pages().await;
    let e = env().await;
    let alice = make_staff(&e.db, "alice", false).await;
    let bob = user::Entity::find().all(&e.db).await.unwrap().into_iter().find(|u| u.username == "bob").unwrap();
    let staff = session_for(&e.db, alice.id).await;
    let plain = session_for(&e.db, bob.id).await;

    let (status, _, _) = page(&e.app, "/admin", &Who::Session(&staff)).await;
    assert_eq!(status, StatusCode::OK);
    for who in [Who::Anonymous, Who::Session(&plain), Who::Token(ALICE)] {
        let (status, _, body) = page(&e.app, "/admin/users", &who).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(!body.contains("bob@example.test"));
    }

    let (status, body) = server_fn(&e.app, "/_sf/admin/me", "", &Who::Session(&staff), "same-origin").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // A valid sync token is not a session, even for a staff member
    let (status, _) = server_fn(&e.app, "/_sf/admin/me", "", &Who::Token(ALICE), "same-origin").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = server_fn(&e.app, "/_sf/admin/me", "", &Who::Session(&plain), "same-origin").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = server_fn(&e.app, "/_sf/admin/me", "", &Who::Session(&staff), "cross-site").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn admin_toggle_writes_an_audit_row() {
    let _pages = common::rendering_pages().await;
    let e = env().await;
    let alice = make_staff(&e.db, "alice", true).await;
    let bob = user::Entity::find().all(&e.db).await.unwrap().into_iter().find(|u| u.username == "bob").unwrap();
    let key = session_for(&e.db, alice.id).await;
    let mut with_gateway: user::ActiveModel = bob.clone().into();
    with_gateway.custom_connection_gateway = Set(Some("wss://gw.example.test".into()));
    with_gateway.custom_connection_gateway_token = Set(Some("gw-token".into()));
    with_gateway.update(&e.db).await.unwrap();
    let form = json!({ "id": bob.id, "patch": { "is_active": false } }).to_string();
    let (status, body) = server_fn(&e.app, "/_sf/admin/update_user", &form, &Who::Session(&key), "same-origin").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let bob = user::Entity::find_by_id(bob.id).one(&e.db).await.unwrap().unwrap();
    assert!(!bob.is_active);
    assert!(bob.custom_connection_gateway.is_some(), "a field the patch leaves out is kept");
    // `null` clears, which URL encoding couldn't say
    let form = json!({ "id": bob.id, "patch": { "custom_connection_gateway": null, "custom_connection_gateway_token": null } });
    let (status, body) =
        server_fn(&e.app, "/_sf/admin/update_user", &form.to_string(), &Who::Session(&key), "same-origin").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let bob = user::Entity::find_by_id(bob.id).one(&e.db).await.unwrap().unwrap();
    assert_eq!(
        (bob.custom_connection_gateway, bob.custom_connection_gateway_token, bob.is_active),
        (None, None, false)
    );

    let (status, body) =
        server_fn(&e.app, "/_sf/admin/audit", "actor=alice&action=user.&page=1", &Who::Session(&key), "same-origin")
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let page: Value = serde_json::from_str(&body).unwrap();
    // Newest first: the gateway clearing, then the toggle
    let row = &page["items"][1];
    assert_eq!(
        (row["action"].as_str(), row["target_id"].as_str()),
        (Some("user.update"), Some(bob.id.to_string().as_str()))
    );
    assert_eq!(row["detail"]["is_active"], json!({"old": true, "new": false}));
}

#[tokio::test]
async fn b15_settings_disconnects_any_login_but_the_last() {
    let _pages = common::rendering_pages().await;
    let e = env().await;
    let alice = user::Entity::find().all(&e.db).await.unwrap().into_iter().find(|u| u.username == "alice").unwrap();
    let bob = user::Entity::find().all(&e.db).await.unwrap().into_iter().find(|u| u.username == "bob").unwrap();
    let gh = link(&e.db, alice.id, "github", "alice-gh").await;
    let google = link(&e.db, alice.id, "google-oauth2", "alice@gmail").await;
    let bobs = link(&e.db, bob.id, "github", "bob-gh").await;
    let key = session_for(&e.db, alice.id).await;

    let (_, _, html) = page(&e.app, "/", &Who::Session(&key)).await;
    assert!(html.contains("alice-gh") && html.contains("alice@gmail"));
    assert!(!html.contains("gho_secret"), "extra_data never reaches the page");

    // Someone else's link is reported like a missing one
    let (status, _) =
        server_fn(&e.app, "/_sf/disconnect_social", &format!("id={bobs}"), &Who::Session(&key), "same-origin").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) =
        server_fn(&e.app, "/_sf/disconnect_social", &format!("id={gh}"), &Who::Session(&key), "same-origin").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let left: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(left, json!([{"id": google, "provider": "google-oauth2", "label": "alice@gmail"}]));
    let (status, body) =
        server_fn(&e.app, "/_sf/disconnect_social", &format!("id={google}"), &Who::Session(&key), "same-origin").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("last way to log in"), "{body}");
    // The sync token alone can't do it either
    let (status, _) =
        server_fn(&e.app, "/_sf/disconnect_social", &format!("id={google}"), &Who::Token(ALICE), "same-origin").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn pages_render_in_the_negotiated_locale() {
    let _pages = common::rendering_pages().await;
    let e = env().await;
    let alice = make_staff(&e.db, "alice", true).await;
    let key = session_for(&e.db, alice.id).await;
    let get = |path: &'static str, lang: Option<&'static str>, cookie: Option<&'static str>| {
        let mut req = Request::builder().uri(path).header(header::HOST, "tabby").header(header::ACCEPT, "text/html");
        if let Some(l) = lang {
            req = req.header(header::ACCEPT_LANGUAGE, l);
        }
        let cookies = [Some(format!("sessionid={key}")), cookie.map(str::to_owned)];
        req.header(header::COOKIE, cookies.into_iter().flatten().collect::<Vec<_>>().join("; "))
    };
    let app = &e.app;
    let html = move |req| async move { send(app, req, &Who::Anonymous, Body::empty()).await };

    let (status, h, body) = html(get("/", None, None)).await;
    let body = String::from_utf8_lossy(&body);
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains(r#"<html lang="en-US""#), "default locale");
    assert!(body.contains(r#"title="Settings""#));
    assert!(h.get_all(header::VARY).iter().any(|v| v.to_str().unwrap().contains("Accept-Language")));

    // The main view renders inside Suspense: the locale must reach it there too
    let (_, _, body) = html(get("/", Some("de-AT,de;q=0.9,en;q=0.5"), None)).await;
    let body = String::from_utf8_lossy(&body);
    assert!(body.contains(r#"<html lang="de-DE""#));
    assert!(body.contains(r#"title="Einstellungen""#), "seeded German");
    assert!(body.contains(r#"title="Manage configs""#), "untranslated keys fall back to English");

    // The picker's cookie wins over the browser's languages
    let (_, _, body) = html(get("/", Some("de"), Some("tabby-lang=fr-FR"))).await;
    assert!(String::from_utf8_lossy(&body).contains(r#"<html lang="fr-FR""#));

    // Lazy admin routes as well
    let (status, _, body) = html(get("/admin/roles", Some("de"), None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body).contains("Speichern"));
}

#[tokio::test]
async fn server_fn_bodies_are_capped() {
    let _pages = common::rendering_pages().await;
    let e = env().await;
    let alice = user::Entity::find().all(&e.db).await.unwrap().into_iter().find(|u| u.username == "alice").unwrap();
    let key = session_for(&e.db, alice.id).await;
    // A valid call but for its size: unknown fields are ignored
    let big = format!("version=1.0&pad={}", "a".repeat(tabby_app::server::BODY_LIMIT));
    let req = |len: bool| {
        let req = Request::builder()
            .method("POST")
            .uri("/_sf/create_config")
            .header(header::HOST, "tabby")
            .header("sec-fetch-site", "same-origin")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        if len { req.header(header::CONTENT_LENGTH, big.len()) } else { req }
    };
    let (status, _, _) = send(&e.app, req(true), &Who::Session(&key), Body::from(big.clone())).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    // Without a length the body is cut off while it streams in
    let chunks =
        big.as_bytes().chunks(4096).map(|c| Ok::<_, std::io::Error>(Bytes::copy_from_slice(c))).collect::<Vec<_>>();
    let (status, _, _) =
        send(&e.app, req(false), &Who::Session(&key), Body::from_stream(futures::stream::iter(chunks))).await;
    assert!(!status.is_success(), "{status}");
    assert!(tabby_core::configs::list(&e.db, alice.id).await.unwrap().len() == 2, "no config was created");

    let (status, body) =
        server_fn(&e.app, "/_sf/create_config", "version=1.0", &Who::Session(&key), "same-origin").await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
