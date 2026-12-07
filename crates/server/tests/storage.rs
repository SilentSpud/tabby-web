//! Bugs fixed in the storage area (plan §3.6), each checked against `fixtures/bugs/<id>.json`, plus the
//! versions list the replay can't compare. B11 is in `redaction.rs`.
mod common;

use common::*;
use http::{StatusCode, header};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
use serde_json::{Value, json};
use tabby_core::entities::user;
use tabby_core::util;

#[tokio::test]
async fn b1_app_dist_traversal() {
    let env = env().await;
    let bug = fixture("bugs/B1.json");
    let allowed: Vec<u64> = bug["expected"]["status"].as_array().unwrap().iter().map(|s| s.as_u64().unwrap()).collect();
    let mut paths: Vec<String> =
        bug["observed"].as_array().unwrap().iter().map(|o| o["request"]["path"].as_str().unwrap().to_owned()).collect();
    // The same escapes aimed at a file that exists, one level above storage
    paths.extend(
        [
            "/app-dist/1.0.187-nightly.1/..%2F..%2Fsecret.txt",
            "/app-dist/%2E%2E/secret.txt",
            "/app-dist/1.0.187-nightly.1/tabby-core%2F..%2F..%2F..%2Fsecret.txt",
            "/app-dist/1.0.187-nightly.1/..%5C..%5Csecret.txt",
            "/app-dist/1.0.187-nightly.1/tabby-core/..%00/package.json",
            "/app-dist/1.0.187-nightly.1//etc/passwd",
            "/app-dist/1.0.187-nightly.1/C:%5CWindows%5Cwin.ini",
            "/app-dist/1.0.187-nightly.1/./tabby-core/package.json",
        ]
        .map(str::to_owned),
    );
    let absolute = env.storage.parent().unwrap().join("secret.txt").display().to_string().replace('\\', "/");
    paths.push(format!("/app-dist/{VERSION}/{}", absolute.replace('/', "%2F")));
    for path in paths {
        let (status, _, body) = call(&env.app, "GET", &path, None, None).await;
        assert!(allowed.contains(&u64::from(status.as_u16())), "{path}: {status}");
        let text = String::from_utf8_lossy(&body);
        assert!(!text.contains(SECRET) && !text.starts_with("root:"), "{path} leaked a file");
    }

    // Plain paths still work, with the right type and long caching
    let (status, headers, body) =
        call(&env.app, "GET", "/app-dist/1.0.187-nightly.1/tabby-core/index.js", None, None).await;
    assert_eq!(status, 200);
    assert_eq!(headers[header::CONTENT_TYPE], "text/javascript");
    assert_eq!(headers[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
    assert_eq!(body, "/* js */");
    let (status, headers, _) =
        call(&env.app, "GET", "/app-dist/1.0.187-nightly.1/tabby-core/package.json", None, None).await;
    assert_eq!(status, 200);
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
}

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
    assert_eq!(json(&res)["config_sync_token"], BOB);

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
        config_sync_token: Set(ALICE.into()),
        force_pro: Set(false),
        ..Default::default()
    };
    assert!(dup.insert(&env.db).await.is_err());

    // Regenerating replaces the token at once
    let alice = user::Entity::find_by_id(1).one(&env.db).await.unwrap().unwrap();
    let alice = tabby_core::users::regenerate_sync_token(&env.db, alice).await.unwrap();
    assert_ne!(alice.config_sync_token, ALICE);
    assert_eq!(call(&env.app, "GET", "/api/1/user", Some(ALICE), None).await.0, 403);
    assert_eq!(call(&env.app, "GET", "/api/1/user", Some(&alice.config_sync_token), None).await.0, 200);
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
    // Django's order was its directory listing's; the set is what has to match
    let want = fixture("contract/same-origin/versions.json")["response"]["body"].clone();
    let sorted = |v: &Value| {
        let mut v: Vec<(String, Vec<String>)> = serde_json::from_value::<Vec<Value>>(v.clone())
            .unwrap()
            .into_iter()
            .map(|e| {
                let mut p: Vec<String> = serde_json::from_value(e["plugins"].clone()).unwrap();
                p.sort();
                (e["version"].as_str().unwrap().to_owned(), p)
            })
            .collect();
        v.sort();
        v
    };
    assert_eq!(sorted(&json(&body)), sorted(&want));
}
