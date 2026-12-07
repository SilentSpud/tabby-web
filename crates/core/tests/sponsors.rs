//! The sponsor check against a mocked GitHub GraphQL endpoint, one test per bug fixture (B7, B8, B15).
use std::path::Path;

use sea_orm::ActiveValue::Set;
use sea_orm::{ActiveModelTrait, DatabaseConnection};
use serde_json::{Value, json};
use tabby_core::config::Settings;
use tabby_core::entities::{social_auth, user};
use tabby_core::sponsors::{Sponsors, check_with};
use tabby_core::{db, roles, util};
use wiremock::matchers::{body_partial_json, header, method};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn fixture(id: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../server/tests/fixtures/bugs/{id}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

async fn setup(env: &[(&str, &str)]) -> DatabaseConnection {
    let mut vars = vec![("DATABASE_URL", "sqlite://"), ("SECRET_KEY", "k")];
    vars.extend_from_slice(env);
    let settings = Settings::from_env(&|k| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_owned())).unwrap();
    let db = db::connect("sqlite::memory:").await.unwrap();
    db::migrate(&db).await.unwrap();
    roles::seed_from_settings(&db, &settings).await.unwrap();
    db
}

async fn user_with_github(db: &DatabaseConnection, name: &str, links: &[(&str, &str)]) -> user::Model {
    let now = util::now();
    let user = user::ActiveModel {
        password: Set(util::unusable_password()),
        is_superuser: Set(false),
        username: Set(name.into()),
        first_name: Set(String::new()),
        last_name: Set(String::new()),
        email: Set(String::new()),
        is_staff: Set(false),
        is_active: Set(true),
        date_joined: Set(now),
        created_at: Set(now),
        modified_at: Set(now),
        config_sync_token: Set(util::new_sync_token()),
        force_pro: Set(false),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    for (i, (login, token)) in links.iter().enumerate() {
        let at = now + chrono::Duration::seconds(i as i64);
        social_auth::ActiveModel {
            provider: Set("github".into()),
            uid: Set(format!("{name}-{i}")),
            extra_data: Set(json!({ "login": login, "access_token": token }).to_string()),
            user_id: Set(user.id),
            created: Set(at),
            modified: Set(at),
            ..Default::default()
        }
        .insert(db)
        .await
        .unwrap();
    }
    user
}

fn page(nodes: &[(&str, u64)], next: Option<&str>) -> ResponseTemplate {
    let nodes: Vec<Value> = nodes
        .iter()
        .map(|(login, usd)| json!({ "sponsorable": { "login": login }, "tier": { "monthlyPriceInDollars": usd, "isOneTimePayment": false } }))
        .collect();
    ResponseTemplate::new(200).set_body_json(json!({ "data": { "viewer": { "sponsorshipsAsSponsor": {
        "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
        "nodes": nodes,
    } } } }))
}

async fn github(token: &str, nodes: &[(&str, u64)], server: &MockServer) {
    Mock::given(method("POST"))
        .and(header("authorization", format!("Bearer {token}").as_str()))
        .respond_with(page(nodes, None))
        .mount(server)
        .await;
}

#[tokio::test]
async fn b7_each_sponsorship_counts_on_its_own() {
    let expected = &fixture("B7")["expected"];
    let server = MockServer::start().await;
    github("erin-token", &[("Eugeny", 1), ("someone-else", 10)], &server).await;
    let db = setup(&[("GITHUB_ELIGIBLE_SPONSORSHIPS", "eugeny"), ("GITHUB_SPONSORS_MIN_PAYMENT", "5")]).await;
    let erin = user_with_github(&db, "erin", &[("erin", "erin-token")]).await;
    let status = check_with(&db, &Sponsors::new(&server.uri()), &erin).await.unwrap();
    assert_eq!(json!(status.is_sponsor), expected["is_sponsor"]);
    assert_eq!(json!(status.is_pro), expected["is_pro"]);
    assert_eq!(status.connection_limit, Some(3));
}

#[tokio::test]
async fn b8_false_is_cached_too() {
    let expected = &fixture("B8")["expected"];
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(page(&[], None))
        .expect(expected["graphql_calls"].as_u64().unwrap())
        .mount(&server)
        .await;
    let db = setup(&[("GITHUB_ELIGIBLE_SPONSORSHIPS", "eugeny"), ("GITHUB_SPONSORS_MIN_PAYMENT", "5")]).await;
    let dave = user_with_github(&db, "dave", &[("dave", "dave-token")]).await;
    let sponsors = Sponsors::new(&server.uri());
    for _ in 0..3 {
        let status = check_with(&db, &sponsors, &dave).await.unwrap();
        assert!(!status.is_sponsor && !status.is_pro);
    }
    server.verify().await;
}

#[tokio::test]
async fn b8_minimum_defaults_to_zero() {
    let expected = &fixture("B8")["expected"];
    assert_eq!(expected["status"], 200);
    let server = MockServer::start().await;
    github("erin-token", &[("eugeny", 1)], &server).await;
    let db = setup(&[("GITHUB_ELIGIBLE_SPONSORSHIPS", "eugeny")]).await;
    let erin = user_with_github(&db, "erin", &[("erin", "erin-token")]).await;
    let status = check_with(&db, &Sponsors::new(&server.uri()), &erin).await.unwrap();
    assert!(status.is_sponsor && status.is_pro);
}

#[tokio::test]
async fn b15_every_github_link_is_checked() {
    let expected = &fixture("B15")["expected"];
    assert_eq!(expected["status"], 200);
    let server = MockServer::start().await;
    github("dave-token", &[], &server).await;
    github("carol-token", &[("eugeny", 5)], &server).await;
    let db = setup(&[("GITHUB_ELIGIBLE_SPONSORSHIPS", "eugeny"), ("GITHUB_SPONSORS_MIN_PAYMENT", "3")]).await;
    let dave = user_with_github(&db, "dave", &[("dave", "dave-token"), ("carol-gh", "carol-token")]).await;
    let status = check_with(&db, &Sponsors::new(&server.uri()), &dave).await.unwrap();
    assert!(status.is_sponsor && status.is_pro);
    assert_eq!(status.github_username.as_deref(), Some("dave"), "the oldest link names the user");
    assert_eq!(status.roles, ["Everyone", "Sponsor"]);
}

#[tokio::test]
async fn pages_of_100_and_failures() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({ "variables": { "first": 100, "after": "c1" } })))
        .respond_with(page(&[("eugeny", 3)], None))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(header("authorization", "Bearer paging"))
        .and(body_partial_json(json!({ "variables": { "first": 100, "after": null } })))
        .respond_with(page(&[("other", 50)], Some("c1")))
        .expect(1)
        .mount(&server)
        .await;
    // A revoked token is no sponsorship, not an error for /api/1/user
    Mock::given(method("POST"))
        .and(header("authorization", "Bearer revoked"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    let db = setup(&[("GITHUB_ELIGIBLE_SPONSORSHIPS", "eugeny"), ("GITHUB_SPONSORS_MIN_PAYMENT", "3")]).await;
    let sponsors = Sponsors::new(&server.uri());
    let paging = user_with_github(&db, "paging", &[("paging", "paging")]).await;
    assert!(check_with(&db, &sponsors, &paging).await.unwrap().is_sponsor);
    let revoked = user_with_github(&db, "revoked", &[("revoked", "revoked")]).await;
    let status = check_with(&db, &sponsors, &revoked).await.unwrap();
    assert!(!status.is_sponsor && !status.is_pro);
    server.verify().await;
}

#[tokio::test]
async fn no_sponsor_rule_never_calls_github() {
    let server = MockServer::start().await;
    Mock::given(method("POST")).respond_with(page(&[], None)).expect(0).mount(&server).await;
    let db = setup(&[]).await;
    let dave = user_with_github(&db, "dave", &[("dave", "dave-token")]).await;
    let status = check_with(&db, &Sponsors::new(&server.uri()), &dave).await.unwrap();
    assert!(status.is_pro && !status.is_sponsor);
    assert_eq!(status.github_username.as_deref(), Some("dave"));
    server.verify().await;
}
