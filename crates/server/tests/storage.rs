//! Bugs fixed in the storage area (plan §3.6), each checked against `fixtures/bugs/<id>.json`, plus the
//! versions list the replay can't compare. B11 is in `redaction.rs`.
mod common;

use common::*;
use http::header;
use serde_json::Value;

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
