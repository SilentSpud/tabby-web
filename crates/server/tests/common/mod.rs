//! Shared by the storage-area tests: `contract/seed.py`'s users and configs and a request helper.
#![allow(dead_code)]
use std::collections::HashMap;
use std::path::Path;

use axum::Router;
use axum::body::Body;
use bytes::Bytes;
use http::{HeaderMap, Request, StatusCode, header};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, DatabaseConnection};
use serde_json::Value;
use tabby_core::config::Settings;
use tabby_core::entities::{config, user};
use tabby_core::{db, util};
use tabby_server::{AppState, build_router};
use tower::ServiceExt;

pub const ALICE: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
pub const BOB: &str = "b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0";

pub fn fixture(path: &str) -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(path);
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

pub struct Env {
    pub app: Router,
    pub db: DatabaseConnection,
}

pub async fn add_user(db: &DatabaseConnection, name: &str, token: &str) -> user::Model {
    let now = util::now();
    user::ActiveModel {
        password: Set(util::unusable_password()),
        last_login: Set(None),
        is_superuser: Set(false),
        username: Set(name.into()),
        first_name: Set(String::new()),
        last_name: Set(String::new()),
        email: Set(format!("{name}@example.test")),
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

pub async fn add_config(db: &DatabaseConnection, user_id: i64, name: &str) -> i64 {
    let now = util::now();
    config::ActiveModel {
        content: Set("{}".into()),
        last_used_with_version: Set(None),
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

/// `contract/seed.py`'s users and configs.
pub async fn env() -> Env {
    env_with(&[]).await
}

/// [`env`] with more settings.
pub async fn env_with(extra: &[(&str, &str)]) -> Env {
    let state = seeded(extra).await;
    Env { db: state.db.clone(), app: build_router(state) }
}

/// The state [`env_with`] builds its router from, to change before building.
pub async fn seeded(extra: &[(&str, &str)]) -> AppState {
    let mut env: HashMap<&str, String> =
        [("DATABASE_URL", "sqlite://:memory:".to_owned()), ("SECRET_KEY", "test".to_owned())].into_iter().collect();
    env.extend(extra.iter().map(|(k, v)| (*k, (*v).to_owned())));
    let settings = Settings::from_env(&|k| env.get(k).cloned()).unwrap();
    let conn = db::connect(&settings.database_url).await.unwrap();
    db::migrate(&conn).await.unwrap();
    let alice = add_user(&conn, "alice", ALICE).await;
    let bob = add_user(&conn, "bob", BOB).await;
    add_config(&conn, alice.id, "Alice main").await;
    add_config(&conn, alice.id, "Alice spare").await;
    add_config(&conn, bob.id, "Bob main").await;
    AppState::new(settings, conn)
}

pub async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Bytes) {
    let mut req = Request::builder().method(method).uri(uri).header(header::HOST, "tabby");
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let body = match body {
        Some(v) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    (status, headers, axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap())
}

pub fn json(body: &Bytes) -> Value {
    serde_json::from_slice(body).unwrap()
}

/// Page renders in two tests' runtimes at once occasionally never finish (about 1 run in 20), so tests that render
/// pages take turns. The server itself renders concurrently without trouble; this needs several runtimes in one
/// process.
static PAGES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Held for the whole test by every test that renders a page.
#[allow(dead_code)]
pub async fn rendering_pages() -> tokio::sync::MutexGuard<'static, ()> {
    PAGES.lock().await
}
