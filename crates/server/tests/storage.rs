//! Bugs fixed in the storage area (plan §3.6), each checked against `fixtures/bugs/<id>.json`, plus the
//! versions list the replay can't compare. B11 is in `redaction.rs`.
mod common;

use common::*;
use http::header;
use serde_json::Value;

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
