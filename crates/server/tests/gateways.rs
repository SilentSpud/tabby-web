//! `POST /api/1/gateways/choose` against in-process mTLS gateways (B4, B13).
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
use tabby_core::entities::gateway;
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

async fn app(env: &Env, use_ca: bool, insecure: bool, gateways: &[(&str, u16)]) -> (axum::Router, DatabaseConnection) {
    let mut vars = vec![
        ("DATABASE_URL", "sqlite://".to_owned()),
        ("SECRET_KEY", "k".to_owned()),
        ("FRONTEND_BUILD_DIR", env._dir.path().display().to_string()),
        ("CONNECTION_GATEWAY_AUTH_CERTIFICATE", env.cert_file.display().to_string()),
        ("CONNECTION_GATEWAY_AUTH_KEY", env.key_file.display().to_string()),
    ];
    if use_ca {
        vars.push(("CONNECTION_GATEWAY_AUTH_CA", env.ca_file.display().to_string()));
    }
    if insecure {
        vars.push(("CONNECTION_GATEWAY_TLS_INSECURE", "1".to_owned()));
    }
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
    (build_router(AppState::new(settings, conn.clone())), conn)
}

async fn choose(router: &axum::Router) -> (StatusCode, Value) {
    let req = Request::post("/api/1/gateways/choose").header("host", "localhost").body(Body::empty()).unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn received(rx: &mut mpsc::UnboundedReceiver<String>) -> Option<Value> {
    tokio::time::timeout(Duration::from_millis(500), rx.recv())
        .await
        .ok()
        .flatten()
        .map(|m| serde_json::from_str(&m).unwrap())
}

#[tokio::test]
async fn hands_out_a_token_the_gateway_received() {
    let (pki, clients) = (ca("gateway CA"), ca("client CA"));
    let (port, mut rx) = gateway(&pki, &["localhost"], &clients, Behaviour::Answer).await;
    let env = files(&clients, &pki);
    let (router, _db) = app(&env, true, false, &[("localhost", port)]).await;
    let (status, body) = choose(&router).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let token = body["auth_token"].as_str().unwrap();
    assert_eq!(token.len(), 64);
    assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(body["url"], "wss://localhost:1234/");
    assert_eq!(
        (body["host"].clone(), body["port"].clone(), body["admin_port"].clone()),
        ("localhost".into(), 1234.into(), port.into())
    );
    assert_eq!((body["enabled"].clone(), body["secure"].clone()), (true.into(), true.into()));
    let msg = received(&mut rx).await.expect("gateway got nothing");
    assert_eq!(msg, serde_json::json!({ "_": "authorize-client", "token": token }));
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
    assert_eq!(received(&mut rx).await.unwrap()["token"], body["auth_token"]);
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
    assert_eq!(body["admin_port"], good);
    assert_eq!(received(&mut rx).await.unwrap()["token"], body["auth_token"]);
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
