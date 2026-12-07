//! `contract/mocks/github.py` on wiremock: the OAuth code exchange and the REST user data. The code is the
//! persona name and the token is `gho_<persona>`.
#![allow(dead_code)]

use std::sync::Arc;

use serde_json::{Value, json};
use tabby_core::config::Settings;
use tabby_core::oauth::OAuth;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

pub fn persona(name: &str) -> Option<(Value, Value)> {
    let (user, emails) = match name {
        "dave" => (
            json!({"login": "dave", "id": 1001, "name": "Dave Example", "email": "dave@example.test"}),
            json!([{"email": "dave@example.test", "primary": true, "verified": true}]),
        ),
        "erin" => (
            json!({"login": "erin", "id": 1002, "name": "Erin Example", "email": "erin@example.test"}),
            json!([{"email": "erin@example.test", "primary": true, "verified": true}]),
        ),
        // Claims alice's address without verifying it (B10)
        "mallory" => (
            json!({"login": "mallory", "id": 1003, "name": "Mallory", "email": "alice@example.test"}),
            json!([{"email": "alice@example.test", "primary": true, "verified": false}]),
        ),
        "frank" => (
            json!({"login": "frank", "id": 1005, "name": "Frank Example", "email": "frank@example.test"}),
            json!([{"email": "frank@example.test", "primary": true, "verified": true}]),
        ),
        "alice-gh" => (
            json!({"login": "alice-gh", "id": 1006, "name": "Alice Example", "email": "alice@example.test"}),
            json!([{"email": "alice@example.test", "primary": true, "verified": true}]),
        ),
        "carol-gh" => (
            json!({"login": "carol-gh", "id": 1004, "name": "Carol Example", "email": null}),
            json!([
                {"email": "carol-old@example.test", "primary": false, "verified": true},
                {"email": "carol@example.test", "primary": true, "verified": true}
            ]),
        ),
        _ => return None,
    };
    Some((user, emails))
}

fn persona_from_auth(req: &Request) -> Option<(Value, Value)> {
    let header = req.headers.get("authorization")?.to_str().ok()?;
    persona(header.split_whitespace().last()?.strip_prefix("gho_")?)
}

pub async fn start() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(|req: &Request| {
            let code = url::form_urlencoded::parse(&req.body).find(|(k, _)| k == "code").map(|(_, v)| v.into_owned());
            match code.filter(|c| persona(c).is_some()) {
                Some(c) => ResponseTemplate::new(200).set_body_json(
                    json!({"access_token": format!("gho_{c}"), "token_type": "bearer", "scope": "read:user,user:email"}),
                ),
                None => ResponseTemplate::new(200).set_body_json(json!({"error": "bad_verification_code"})),
            }
        })
        .mount(&server)
        .await;
    for (route, pick) in [("/user", 0), ("/user/emails", 1)] {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(move |req: &Request| match persona_from_auth(req) {
                Some(p) => ResponseTemplate::new(200).set_body_json(if pick == 0 { p.0 } else { p.1 }),
                None => ResponseTemplate::new(401).set_body_json(json!({"message": "Bad credentials"})),
            })
            .mount(&server)
            .await;
    }
    server
}

/// The OAuth client with github.com and api.github.com pointed at `server`.
pub fn client(settings: Arc<Settings>, server: &MockServer) -> OAuth {
    OAuth::new(settings)
        .with_rewrite("https://github.com/", format!("{}/", server.uri()))
        .with_rewrite("https://api.github.com/", format!("{}/", server.uri()))
}
