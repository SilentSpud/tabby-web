//! `POST /api/1/gateways/choose` against in-process mTLS gateways (B4, B13), and the relay at
//! `/api/1/gateways/connect`.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use futures::StreamExt;
use http::{Request, StatusCode};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa, KeyPair};
use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::WebPkiClientVerifier;
use sea_orm::ActiveValue::Set;
use sea_orm::{ActiveModelTrait, DatabaseConnection};
use serde_json::Value;
use tabby_core::config::Settings;
use tabby_core::db;
use tabby_core::entities::{gateway, user};
use tabby_server::{AppState, build_router};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tower::ServiceExt;

fn fixture(id: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/bugs/{id}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

type Ca = CertifiedIssuer<'static, KeyPair>;

fn ca(name: &str) -> Ca {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.distinguished_name.push(rcgen::DnType::CommonName, name);
    CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap()
}

/// A leaf for `names`, as DER cert and PEM pair.
fn leaf(ca: &Ca, names: &[&str], client: bool) -> (CertificateDer<'static>, PrivateKeyDer<'static>, String, String) {
    let mut params = CertificateParams::new(names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>()).unwrap();
    params.extended_key_usages =
        vec![if client { ExtendedKeyUsagePurpose::ClientAuth } else { ExtendedKeyUsagePurpose::ServerAuth }];
    let key = KeyPair::generate().unwrap();
    let cert = params.signed_by(&key, ca).unwrap();
    let der_key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    (cert.der().clone(), der_key, cert.pem(), key.serialize_pem())
}

#[derive(Clone, Copy)]
enum Behaviour {
    Answer,
    /// Completes TLS, then never answers the websocket upgrade (B13).
    Hang,
}

/// A gateway admin port requiring a client certificate from `client_ca`; reports each message it receives.
async fn gateway(
    server_ca: &Ca,
    names: &[&str],
    client_ca: &Ca,
    behaviour: Behaviour,
) -> (u16, mpsc::UnboundedReceiver<String>) {
    let (cert, key, _, _) = leaf(server_ca, names, false);
    let mut roots = RootCertStore::empty();
    roots.add(client_ca.der().clone()).unwrap();
    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider()).build().unwrap();
    let config = rustls::ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![cert, server_ca.der().clone()], key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { return };
            let (acceptor, tx) = (acceptor.clone(), tx.clone());
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(tcp).await else { return };
                if let Behaviour::Hang = behaviour {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    drop(tls);
                    return;
                }
                let Ok(mut ws) = tokio_tungstenite::accept_async(tls).await else { return };
                while let Some(Ok(msg)) = ws.next().await {
                    // Close frames convert to empty text; only real messages count
                    if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
                        let _ = tx.send(text.to_string());
                    }
                }
            });
        }
    });
    (port, rx)
}

struct Env {
    _dir: tempfile::TempDir,
    ca_file: PathBuf,
    cert_file: PathBuf,
    key_file: PathBuf,
}

/// Writes the client certificate Tabby presents, signed by `client_ca`, and `trusted` as the CA file.
fn files(client_ca: &Ca, trusted: &Ca) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let (_, _, cert_pem, key_pem) = leaf(client_ca, &["tabby-web"], true);
    let (ca_file, cert_file, key_file) =
        (dir.path().join("ca.pem"), dir.path().join("cert.pem"), dir.path().join("key.pem"));
    std::fs::write(&ca_file, trusted.pem()).unwrap();
    std::fs::write(&cert_file, cert_pem).unwrap();
    std::fs::write(&key_file, key_pem).unwrap();
    Env { _dir: dir, ca_file, cert_file, key_file }
}

/// The sync token of the one user [`app`] creates, which [`choose`] signs in with.
const TOKEN: &str = "c0ffee";

async fn app(env: &Env, use_ca: bool, insecure: bool, gateways: &[(&str, u16)]) -> (axum::Router, DatabaseConnection) {
    app_with(env, use_ca, insecure, gateways, &[]).await
}

async fn app_with(
    env: &Env,
    use_ca: bool,
    insecure: bool,
    gateways: &[(&str, u16)],
    extra: &[(&'static str, &str)],
) -> (axum::Router, DatabaseConnection) {
    let mut vars = vec![
        ("DATABASE_URL", "sqlite://".to_owned()),
        ("SECRET_KEY", "k".to_owned()),
        ("CONNECTION_GATEWAY_AUTH_CERTIFICATE", env.cert_file.display().to_string()),
        ("CONNECTION_GATEWAY_AUTH_KEY", env.key_file.display().to_string()),
    ];
    if use_ca {
        vars.push(("CONNECTION_GATEWAY_AUTH_CA", env.ca_file.display().to_string()));
    }
    if insecure {
        vars.push(("CONNECTION_GATEWAY_TLS_INSECURE", "1".to_owned()));
    }
    vars.extend(extra.iter().map(|(k, v)| (*k, (*v).to_owned())));
    let settings = Settings::from_env(&|k| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone())).unwrap();
    let conn = db::connect("sqlite::memory:").await.unwrap();
    db::migrate(&conn).await.unwrap();
    for (host, admin_port) in gateways {
        gateway::ActiveModel {
            host: Set((*host).to_owned()),
            port: Set(1234),
            admin_port: Set(i32::from(*admin_port)),
            enabled: Set(true),
            secure: Set(true),
            ..Default::default()
        }
        .insert(&conn)
        .await
        .unwrap();
    }
    let now = tabby_core::util::now();
    user::ActiveModel {
        password: Set(tabby_core::util::unusable_password()),
        is_superuser: Set(false),
        username: Set("gw-user".into()),
        first_name: Set(String::new()),
        last_name: Set(String::new()),
        email: Set(String::new()),
        is_staff: Set(false),
        is_active: Set(true),
        date_joined: Set(now),
        created_at: Set(now),
        modified_at: Set(now),
        config_sync_token: Set(TOKEN.into()),
        force_pro: Set(false),
        ..Default::default()
    }
    .insert(&conn)
    .await
    .unwrap();
    (build_router(AppState::new(settings, conn.clone())), conn)
}

/// As the signed-in test user.
async fn choose(router: &axum::Router) -> (StatusCode, Value) {
    choose_as(router, Some(TOKEN), None).await.0
}

async fn choose_as(
    router: &axum::Router,
    token: Option<&str>,
    forwarded_for: Option<&str>,
) -> ((StatusCode, Value), http::HeaderMap) {
    let mut req = Request::post("/api/1/gateways/choose").header("host", "localhost");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    if let Some(ip) = forwarded_for {
        req = req.header("x-forwarded-for", ip);
    }
    let res = router.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
    ((status, serde_json::from_slice(&bytes).unwrap()), headers)
}

async fn received(rx: &mut mpsc::UnboundedReceiver<String>) -> Option<Value> {
    tokio::time::timeout(Duration::from_millis(500), rx.recv())
        .await
        .ok()
        .flatten()
        .map(|m| serde_json::from_str(&m).unwrap())
}

#[tokio::test]
async fn hands_out_a_relay_ticket_and_keeps_the_token() {
    let (pki, clients) = (ca("gateway CA"), ca("client CA"));
    let (port, mut rx) = gateway(&pki, &["localhost"], &clients, Behaviour::Answer).await;
    let env = files(&clients, &pki);
    let (router, _db) = app(&env, true, false, &[("localhost", port)]).await;
    let (status, body) = choose(&router).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ticket = body["auth_token"].as_str().unwrap();
    assert_eq!(ticket.len(), 64);
    assert!(ticket.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(body["url"], "/api/1/gateways/connect");
    assert_eq!(
        (body["host"].clone(), body["port"].clone(), body["secure"].clone()),
        ("localhost".into(), 1234.into(), true.into())
    );
    assert!(body.get("admin_port").is_none());
    let msg = received(&mut rx).await.expect("gateway got nothing");
    assert_eq!(msg["_"], "authorize-client");
    let token = msg["token"].as_str().unwrap();
    assert_eq!(token.len(), 64);
    assert_ne!(token, ticket, "the gateway token stays on the server");
}

#[tokio::test]
async fn b4_self_signed_gateway_without_ca_is_refused() {
    let expected = &fixture("B4")["expected"];
    let (rogue, clients) = (ca("rogue"), ca("client CA"));
    let (port, mut rx) = gateway(&rogue, &["localhost"], &clients, Behaviour::Answer).await;
    let env = files(&clients, &rogue);
    // No CONNECTION_GATEWAY_AUTH_CA: system roots, which don't know this certificate
    let (router, _db) = app(&env, false, false, &[("localhost", port)]).await;
    let (status, body) = choose(&router).await;
    assert_eq!(status.as_u16(), expected["status"]);
    assert_eq!(body, expected["body"]);
    assert!(received(&mut rx).await.is_none(), "the token reached an unverified gateway");
}

#[tokio::test]
async fn b4_wrong_hostname_is_refused() {
    let expected = &fixture("B4")["expected"];
    let (pki, clients) = (ca("gateway CA"), ca("client CA"));
    // Trusted CA, but the certificate names gateway-trusted and the gateway is reached as 127.0.0.1
    let (port, mut rx) = gateway(&pki, &["gateway-trusted"], &clients, Behaviour::Answer).await;
    let env = files(&clients, &pki);
    let (router, _db) = app(&env, true, false, &[("127.0.0.1", port)]).await;
    let (status, body) = choose(&router).await;
    assert_eq!(status.as_u16(), expected["status"]);
    assert_eq!(body, expected["body"]);
    assert!(received(&mut rx).await.is_none(), "the token reached a gateway with the wrong name");
}

#[tokio::test]
async fn b4_insecure_escape_hatch_keeps_old_setups_working() {
    let (rogue, clients) = (ca("self-signed"), ca("client CA"));
    let (port, mut rx) = gateway(&rogue, &["gateway-selfsigned"], &clients, Behaviour::Answer).await;
    let env = files(&clients, &rogue);
    let (router, _db) = app(&env, false, true, &[("127.0.0.1", port)]).await;
    let (status, body) = choose(&router).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(received(&mut rx).await.is_some());
}

#[tokio::test]
async fn b13_silent_gateway_times_out_with_503() {
    let expected = &fixture("B13")["expected"];
    let (pki, clients) = (ca("gateway CA"), ca("client CA"));
    let (port, _rx) = gateway(&pki, &["localhost"], &clients, Behaviour::Hang).await;
    let env = files(&clients, &pki);
    let (router, _db) = app(&env, true, false, &[("localhost", port)]).await;
    let started = Instant::now();
    let (status, body) = choose(&router).await;
    assert_eq!(status.as_u16(), expected["status"]);
    assert_eq!(body["detail"], "No connection gateways available.");
    assert!(started.elapsed().as_secs_f64() <= expected["max_seconds"].as_f64().unwrap(), "{:?}", started.elapsed());
}

#[tokio::test]
async fn b13_a_silent_gateway_moves_on_to_the_next() {
    let (pki, clients) = (ca("gateway CA"), ca("client CA"));
    let (hung, _rx1) = gateway(&pki, &["localhost"], &clients, Behaviour::Hang).await;
    let (good, mut rx) = gateway(&pki, &["localhost"], &clients, Behaviour::Answer).await;
    // A closed port fails fast, whatever the shuffle puts first
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let env = files(&clients, &pki);
    let (router, _db) =
        app(&env, true, false, &[("localhost", hung), ("localhost", closed), ("localhost", good)]).await;
    let (status, body) = choose(&router).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], 3, "the gateway that answered");
    assert!(received(&mut rx).await.is_some());
}

#[tokio::test]
async fn gateway_without_client_certificate_is_refused_by_the_gateway() {
    let (pki, clients, other) = (ca("gateway CA"), ca("client CA"), ca("another client CA"));
    let (port, mut rx) = gateway(&pki, &["localhost"], &clients, Behaviour::Answer).await;
    // Tabby's client certificate comes from a CA the gateway doesn't trust
    let env = files(&other, &pki);
    let (router, _db) = app(&env, true, false, &[("localhost", port)]).await;
    assert_eq!(choose(&router).await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert!(received(&mut rx).await.is_none());
}

#[tokio::test]
async fn admin_probe_handshakes_without_issuing_a_token() {
    use tabby_core::admin::probe_gateway;
    use tabby_core::audit::Actor;
    let (pki, clients) = (ca("gateway CA"), ca("client CA"));
    let (port, mut rx) = gateway(&pki, &["localhost"], &clients, Behaviour::Answer).await;
    let env = files(&clients, &pki);
    let (_router, db) = app(&env, true, false, &[("localhost", port)]).await;
    let tls = tabby_core::config::GatewayTls {
        ca: Some(env.ca_file.clone()),
        certificate: Some(env.cert_file.clone()),
        key: Some(env.key_file.clone()),
        insecure: false,
    };
    let p = probe_gateway(&db, &Actor::cli(), &tls, 1).await.unwrap();
    assert!(p.ok, "{:?}", p.error);
    assert!(received(&mut rx).await.is_none(), "a probe sends nothing");
    // The same check as choose: an untrusted certificate fails the probe
    let p = probe_gateway(&db, &Actor::cli(), &tabby_core::config::GatewayTls { ca: None, ..tls }, 1).await.unwrap();
    assert!(!p.ok);
}

#[tokio::test]
async fn anonymous_callers_need_a_login_unless_turned_off() {
    let (pki, clients) = (ca("gateway CA"), ca("client CA"));
    let (port, mut rx) = gateway(&pki, &["localhost"], &clients, Behaviour::Answer).await;
    let env = files(&clients, &pki);
    let (router, _db) = app(&env, true, false, &[("localhost", port)]).await;
    let ((status, body), _) = choose_as(&router, None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["detail"], "Log in to connect through a connection gateway.");
    assert!(received(&mut rx).await.is_none(), "no token was issued");
    // A wrong token is anonymous too
    assert_eq!(choose_as(&router, Some("nope"), None).await.0.0, StatusCode::FORBIDDEN);

    let off = [("CONNECTION_GATEWAY_REQUIRE_LOGIN", "0")];
    let (router, _db) = app_with(&env, true, false, &[("localhost", port)], &off).await;
    let ((status, body), _) = choose_as(&router, None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(received(&mut rx).await.is_some());
}

async fn limit_default_role(db: &DatabaseConnection, max: u32) {
    use tabby_core::roles::{self, RoleFields};
    let fields =
        RoleFields { name: "Everyone".into(), max_connections: Some(max), is_default: true, ..Default::default() };
    roles::create(db, fields).await.unwrap();
}

#[tokio::test]
async fn unused_tickets_hold_their_slots_and_failures_give_them_back() {
    let (pki, clients) = (ca("gateway CA"), ca("client CA"));
    let (port, mut rx) = gateway(&pki, &["localhost"], &clients, Behaviour::Answer).await;
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let env = files(&clients, &pki);
    let (router, db) = app(&env, true, false, &[("localhost", port)]).await;
    limit_default_role(&db, 2).await;
    for _ in 0..2 {
        assert_eq!(choose(&router).await.0, StatusCode::OK);
        assert!(received(&mut rx).await.is_some());
    }
    let ((status, body), headers) = choose_as(&router, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["detail"], "Connection limit reached: 2 connections are already open. Close one to open another.");
    assert!(headers.get("retry-after").is_none(), "only closing a connection helps");
    assert!(received(&mut rx).await.is_none(), "no token past the limit");

    // A failed choose gives its slot back
    let (router, db) = app(&env, true, false, &[("localhost", closed)]).await;
    limit_default_role(&db, 1).await;
    for _ in 0..3 {
        assert_eq!(choose(&router).await.0, StatusCode::SERVICE_UNAVAILABLE);
    }
}

/// A gateway's public port, without TLS: the handshake `hello` → `hello` + token → `ready` → `connect` →
/// `connected`, then echoes binary frames. Reports the token it was given and when a connection ends.
async fn public_gateway() -> (u16, mpsc::UnboundedReceiver<String>) {
    use futures::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { return };
            let tx = tx.clone();
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(tcp).await else { return };
                ws.send(Message::text(r#"{"_":"hello","version":1}"#)).await.unwrap();
                while let Some(Ok(msg)) = ws.next().await {
                    match msg {
                        Message::Text(text) => {
                            let v: Value = serde_json::from_str(&text).unwrap();
                            match v["_"].as_str().unwrap() {
                                "hello" => {
                                    let _ = tx.send(format!("token {}", v["auth_token"].as_str().unwrap()));
                                    ws.send(Message::text(r#"{"_":"ready"}"#)).await.unwrap();
                                }
                                "connect" => {
                                    let _ = tx.send(format!("connect {}:{}", v["host"].as_str().unwrap(), v["port"]));
                                    ws.send(Message::text(r#"{"_":"connected"}"#)).await.unwrap();
                                }
                                other => panic!("unexpected {other}"),
                            }
                        }
                        Message::Binary(data) => ws.send(Message::Binary(data)).await.unwrap(),
                        _ => {}
                    }
                }
                let _ = tx.send("closed".to_owned());
            });
        }
    });
    (port, rx)
}

type Client = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

async fn open_relay(addr: std::net::SocketAddr) -> Client {
    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let url = format!("ws://{addr}/api/1/gateways/connect");
    tokio_tungstenite::client_async(url, tcp).await.unwrap().0
}

async fn next_json(ws: &mut Client) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap();
        if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

async fn send_json(ws: &mut Client, v: Value) {
    use futures::SinkExt;
    ws.send(tokio_tungstenite::tungstenite::Message::text(v.to_string())).await.unwrap();
}

async fn next_line(rx: &mut mpsc::UnboundedReceiver<String>) -> String {
    tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap()
}

#[tokio::test]
async fn the_relay_counts_open_connections() {
    use futures::SinkExt;
    use sea_orm::EntityTrait;
    use tokio_tungstenite::tungstenite::Message;
    let (pki, clients) = (ca("gateway CA"), ca("client CA"));
    let (admin, mut issued) = gateway(&pki, &["localhost"], &clients, Behaviour::Answer).await;
    let (public, mut seen) = public_gateway().await;
    let env = files(&clients, &pki);
    let (router, db) = app(&env, true, false, &[("localhost", admin)]).await;
    let mut gw: gateway::ActiveModel = gateway::Entity::find_by_id(1).one(&db).await.unwrap().unwrap().into();
    gw.port = Set(i32::from(public));
    gw.secure = Set(false);
    gw.update(&db).await.unwrap();
    limit_default_role(&db, 1).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(axum::serve(listener, router.clone()).into_future());

    let (status, body) = choose(&router).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ticket = body["auth_token"].as_str().unwrap().to_owned();
    let token = received(&mut issued).await.unwrap()["token"].as_str().unwrap().to_owned();

    // The bridge's side of the handshake, unchanged: the relay plays the gateway's part up to `ready`
    let mut ws = open_relay(addr).await;
    assert_eq!(next_json(&mut ws).await["_"], "hello");
    send_json(&mut ws, serde_json::json!({ "_": "hello", "version": 1, "auth_token": ticket })).await;
    assert_eq!(next_json(&mut ws).await["_"], "ready");
    assert_eq!(next_line(&mut seen).await, format!("token {token}"), "the gateway got the real token");
    send_json(&mut ws, serde_json::json!({ "_": "connect", "host": "example.org", "port": 22 })).await;
    assert_eq!(next_json(&mut ws).await["_"], "connected");
    assert_eq!(next_line(&mut seen).await, "connect example.org:22");
    ws.send(Message::Binary(vec![1, 2, 3].into())).await.unwrap();
    let echoed = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap();
    assert_eq!(echoed, Message::Binary(vec![1, 2, 3].into()));

    // Open for as long as it likes, it holds the one slot
    tokio::time::sleep(Duration::from_millis(100)).await;
    let ((status, body), _) = choose_as(&router, Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(body["detail"].as_str().unwrap().starts_with("Connection limit reached: 1 connection is"), "{body}");

    // A ticket opens one connection
    let mut again = open_relay(addr).await;
    assert_eq!(next_json(&mut again).await["_"], "hello");
    send_json(&mut again, serde_json::json!({ "_": "hello", "version": 1, "auth_token": ticket })).await;
    let refused = next_json(&mut again).await;
    assert_eq!(
        refused,
        serde_json::json!({ "_": "error", "details": "This connection request expired. Try connecting again." })
    );

    // Closing it frees the slot
    ws.close(None).await.unwrap();
    assert_eq!(next_line(&mut seen).await, "closed");
    let mut freed = false;
    for _ in 0..50 {
        if choose(&router).await.0 == StatusCode::OK {
            freed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(freed, "the slot came back when the connection closed");
}

#[tokio::test]
async fn the_relay_reports_an_unreachable_gateway() {
    use sea_orm::EntityTrait;
    let (pki, clients) = (ca("gateway CA"), ca("client CA"));
    let (admin, _issued) = gateway(&pki, &["localhost"], &clients, Behaviour::Answer).await;
    // Nothing listens on the public port
    let public = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let env = files(&clients, &pki);
    let (router, db) = app(&env, true, false, &[("localhost", admin)]).await;
    let mut gw: gateway::ActiveModel = gateway::Entity::find_by_id(1).one(&db).await.unwrap().unwrap().into();
    gw.port = Set(i32::from(public));
    gw.secure = Set(false);
    gw.update(&db).await.unwrap();
    limit_default_role(&db, 1).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(axum::serve(listener, router.clone()).into_future());

    let ticket = choose(&router).await.1["auth_token"].as_str().unwrap().to_owned();
    let mut ws = open_relay(addr).await;
    assert_eq!(next_json(&mut ws).await["_"], "hello");
    send_json(&mut ws, serde_json::json!({ "_": "hello", "version": 1, "auth_token": ticket })).await;
    let refused = next_json(&mut ws).await;
    assert_eq!(
        refused,
        serde_json::json!({ "_": "error", "details": "The connection gateway is unavailable right now." })
    );
    // Its slot is free again
    let mut freed = false;
    for _ in 0..50 {
        if choose(&router).await.0 == StatusCode::OK {
            freed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(freed);
}

#[tokio::test]
async fn anonymous_limits_are_per_address() {
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let (pki, clients) = (ca("gateway CA"), ca("client CA"));
    let env = files(&clients, &pki);
    let off = [("CONNECTION_GATEWAY_REQUIRE_LOGIN", "0")];
    let (router, _db) = app_with(&env, true, false, &[("localhost", closed)], &off).await;
    // The rate counts every request, even ones no gateway answered
    for _ in 0..tabby_core::gateways::limits::RATE_MAX {
        assert_eq!(choose_as(&router, None, Some("198.51.100.1")).await.0.0, StatusCode::SERVICE_UNAVAILABLE);
    }
    let ((status, body), _) = choose_as(&router, None, Some("198.51.100.1")).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(body["detail"].as_str().unwrap().starts_with("Too many connection requests"), "{body}");
    assert_eq!(choose_as(&router, None, Some("198.51.100.2")).await.0.0, StatusCode::SERVICE_UNAVAILABLE);
    // Signed-in users are counted by account, not address
    assert_eq!(choose_as(&router, Some(TOKEN), Some("198.51.100.1")).await.0.0, StatusCode::SERVICE_UNAVAILABLE);
}
