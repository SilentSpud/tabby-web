//! Bugs fixed in the storage area (plan §3.6), each checked against `fixtures/bugs/<id>.json`, plus the
//! versions list. B11 is in `redaction.rs`. B1 (app-dist traversal) went with app-dist itself.
mod common;

use common::*;
use http::{StatusCode, header};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
use serde_json::json;
use tabby_core::entities::user;
use tabby_core::util;

#[tokio::test]
async fn b5_sync_token_read_only_and_unique() {
    let env = env().await;
    let bug = fixture("bugs/B5.json");
    assert_eq!(bug["id"], "B5");
    let step = &bug["observed"]["steps"][0]["request"];
    assert_eq!((step["method"].as_str(), step["path"].as_str()), (Some("PUT"), Some("/api/1/user")));

    // Bob sends Alice's token as his own: accepted as a request, ignored as a value
    let (_, _, bob) = call(&env.app, "GET", "/api/1/user", Some(BOB), None).await;
    let mut body = json(&bob);
    body["config_sync_token"] = json!(ALICE);
    let (status, _, res) = call(&env.app, "PUT", "/api/1/user", Some(BOB), Some(body)).await;
    assert_eq!(status, 200);
    assert_eq!(json(&res)["config_sync_token"], "", "stored hashed, so never shown");

    let (status, _, res) = call(&env.app, "GET", "/api/1/user", Some(ALICE), None).await;
    assert_eq!((status, json(&res)["username"].clone()), (StatusCode::OK, json!("alice")));
    let (status, _, res) = call(&env.app, "GET", "/api/1/user", Some(BOB), None).await;
    assert_eq!((status, json(&res)["username"].clone()), (StatusCode::OK, json!("bob")), "Bob's token still works");

    // The database refuses a second user with the same token (m0003)
    let now = util::now();
    let dup = user::ActiveModel {
        password: Set(util::unusable_password()),
        is_superuser: Set(false),
        username: Set("carol".into()),
        first_name: Set(String::new()),
        last_name: Set(String::new()),
        email: Set(String::new()),
        is_staff: Set(false),
        is_active: Set(true),
        date_joined: Set(now),
        created_at: Set(now),
        modified_at: Set(now),
        // Alice's row was hashed at her first request above
        config_sync_token: Set(util::hash_sync_token(ALICE)),
        force_pro: Set(false),
        ..Default::default()
    };
    assert!(dup.insert(&env.db).await.is_err());

    // Regenerating replaces the token at once
    let alice = user::Entity::find_by_id(1).one(&env.db).await.unwrap().unwrap();
    let (alice, token) = tabby_core::users::regenerate_sync_token(&env.db, alice).await.unwrap();
    assert_ne!(token, ALICE);
    assert_eq!(alice.config_sync_token, util::hash_sync_token(&token));
    assert_eq!(call(&env.app, "GET", "/api/1/user", Some(ALICE), None).await.0, 403);
    assert_eq!(call(&env.app, "GET", "/api/1/user", Some(&token), None).await.0, 200);
    // The stored hash is no credential
    assert_eq!(call(&env.app, "GET", "/api/1/user", Some(&alice.config_sync_token), None).await.0, 403);
}

#[tokio::test]
async fn sync_tokens_are_hashed_at_rest() {
    let env = env().await;
    // Seeded as Django stored them: plaintext. The first use hashes the row and keeps working
    let bob = user::Entity::find_by_id(2).one(&env.db).await.unwrap().unwrap();
    assert_eq!(bob.config_sync_token, BOB);
    assert_eq!(call(&env.app, "GET", "/api/1/user", Some(BOB), None).await.0, 200);
    let bob = user::Entity::find_by_id(2).one(&env.db).await.unwrap().unwrap();
    assert_eq!(bob.config_sync_token, util::hash_sync_token(BOB));
    assert_eq!(call(&env.app, "GET", &format!("/api/1/configs?auth_token={BOB}"), None, None).await.0, 200);
    // Neither the hash nor its hex digest alone gets in
    let digest = bob.config_sync_token.trim_start_matches(util::SYNC_TOKEN_HASH_PREFIX).to_owned();
    for wrong in [bob.config_sync_token.as_str(), digest.as_str()] {
        assert_eq!(call(&env.app, "GET", "/api/1/user", Some(wrong), None).await.0, 403, "{wrong}");
    }
}

#[tokio::test]
async fn b6_active_config_must_be_owned() {
    let env = env().await;
    let bug = fixture("bugs/B6.json");
    let expected = bug["expected"]["status"].as_u64().unwrap();
    let mut body = bug["observed"]["body"].clone();
    body["active_config"] = bug["observed"]["request"]["body"]["active_config"].clone();
    body["config_sync_token"] = json!(BOB);

    let (status, _, res) = call(&env.app, "PUT", "/api/1/user", Some(BOB), Some(body.clone())).await;
    assert_eq!(u64::from(status.as_u16()), expected);
    assert_eq!(json(&res), json!({"active_config": ["Invalid pk \"1\" - object does not exist."]}));
    let bob = user::Entity::find_by_id(2).one(&env.db).await.unwrap().unwrap();
    assert_eq!(bob.active_config_id, None);

    // His own config (id 3) is fine
    body["active_config"] = json!(3);
    let (status, _, res) = call(&env.app, "PUT", "/api/1/user", Some(BOB), Some(body)).await;
    assert_eq!(status, 200);
    assert_eq!(json(&res)["active_config"], 3);
}

#[tokio::test]
async fn versions_list() {
    let env = env().await;
    let (status, headers, body) = call(&env.app, "GET", "/api/1/versions", None, None).await;
    assert_eq!(status, 200);
    assert_eq!(headers[header::CACHE_CONTROL], "max-age=60");
    // The bundled app (webapp/) when target/site/tabby-app was built, else nothing; never more than one
    let list = json(&body);
    let list = list.as_array().unwrap();
    assert!(list.len() <= 1, "{list:?}");
    for v in list {
        assert!(v["version"].is_string() && v["plugins"] == json!([]), "{v}");
    }
}
