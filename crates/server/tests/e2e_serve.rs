//! The real server for `bridge/e2e`: settings from the environment as `tabby serve` reads them, a SQLite file,
//! seeded staff, and GitHub replaced by `mock_github`. Only the Playwright run starts it:
//! `cargo test -p tabby-server --test e2e_serve -- --ignored`.
mod mock_github;

use std::sync::Arc;

use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait, PaginatorTrait};
use serde_json::json;
use tabby_core::config::Settings;
use tabby_core::entities::{gateway, social_auth, user};
use tabby_core::{db, util};
use tabby_server::{AppState, build_router};

/// alice's sync token, so the run can show that a valid token still can't open the admin zone.
pub const ALICE_TOKEN: &str = "e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0";

#[tokio::test]
#[ignore = "started by bridge/e2e for Playwright"]
async fn serve_for_playwright() {
    let settings = Settings::from_process_env().expect("E2E settings");
    let conn = db::connect(&settings.database_url).await.unwrap();
    db::migrate(&conn).await.unwrap();
    if user::Entity::find().count(&conn).await.unwrap() == 0 {
        seed(&conn).await;
    }
    // A shared gateway: `E2E_GATEWAY=<host>:<port>:<admin port>`, its public port without TLS
    if let Ok(spec) = std::env::var("E2E_GATEWAY")
        && gateway::Entity::find().count(&conn).await.unwrap() == 0
    {
        let [host, port, admin_port] = spec.split(':').collect::<Vec<_>>()[..] else { panic!("E2E_GATEWAY: {spec}") };
        gateway::ActiveModel {
            host: Set(host.to_owned()),
            port: Set(port.parse().unwrap()),
            admin_port: Set(admin_port.parse().unwrap()),
            enabled: Set(true),
            secure: Set(false),
            ..Default::default()
        }
        .insert(&conn)
        .await
        .unwrap();
    }
    let github = mock_github::start().await;
    let port = settings.port;
    let mut state = AppState::new(settings, conn);
    state.oauth = Arc::new(mock_github::client(state.settings.clone(), &github));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    println!("e2e server listening on http://127.0.0.1:{port}");
    axum::serve(listener, build_router(state)).await.unwrap();
}

/// alice: superuser, logs in as the `alice-gh` persona (GitHub id 1006). Everyone else signs up through GitHub.
async fn seed(db: &sea_orm::DatabaseConnection) {
    let now = util::now();
    let alice = user::ActiveModel {
        password: Set(util::unusable_password()),
        is_superuser: Set(true),
        username: Set("alice".into()),
        first_name: Set("Alice".into()),
        last_name: Set("Example".into()),
        email: Set("alice@example.test".into()),
        is_staff: Set(true),
        is_active: Set(true),
        date_joined: Set(now),
        created_at: Set(now),
        modified_at: Set(now),
        config_sync_token: Set(util::hash_sync_token(ALICE_TOKEN)),
        force_pro: Set(false),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    social_auth::ActiveModel {
        provider: Set("github".into()),
        uid: Set("1006".into()),
        extra_data: Set(json!({"login": "alice-gh"}).to_string()),
        user_id: Set(alice.id),
        created: Set(now),
        modified: Set(now),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
}
