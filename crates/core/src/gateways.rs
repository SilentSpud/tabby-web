//! Connection gateways: choosing one and the mTLS admin connection (plan §3.5, B4, B13).
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use rand::Rng;
use rand::seq::SliceRandom;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::Message;

use crate::config::GatewayTls;
use crate::entities::gateway;
use crate::{CoreError, CoreResult};

pub mod limits;
pub mod relay;

pub const NO_GATEWAYS: &str = "No connection gateways available.";
/// Python had no timeout, so one silent gateway hung the request (B13).
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// A gateway that accepted a client token. The token stays on this server: the relay uses it.
#[derive(Clone)]
pub struct Chosen {
    pub gateway: gateway::Model,
    pub auth_token: String,
}

impl std::fmt::Debug for Chosen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chosen").field("gateway", &self.gateway).finish_non_exhaustive()
    }
}

/// What the relay's connection to a gateway runs over: TCP, or TLS for a `secure` one.
pub trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Io for T {}

pub type ClientStream = tokio_tungstenite::WebSocketStream<Box<dyn Io>>;
pub use tokio_tungstenite::tungstenite::Message as ClientMessage;

impl Chosen {
    /// The gateway's public URL, as Django's serializer built it.
    pub fn url(&self) -> String {
        Self::url_of(&self.gateway)
    }

    fn url_of(g: &gateway::Model) -> String {
        format!("{}://{}:{}/", if g.secure { "wss" } else { "ws" }, host_for_url(&g.host), g.port)
    }
}

fn host_for_url(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_owned() }
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

static NATIVE_ROOTS: LazyLock<Arc<RootCertStore>> = LazyLock::new(|| {
    let found = rustls_native_certs::load_native_certs();
    for e in &found.errors {
        tracing::warn!("loading system root certificates: {e}");
    }
    let mut roots = RootCertStore::empty();
    let (added, ignored) = roots.add_parsable_certificates(found.certs);
    tracing::debug!(added, ignored, "system root certificates");
    Arc::new(roots)
});

/// Lines to log at startup about the gateway TLS settings.
pub fn startup_warnings(tls: &GatewayTls) -> Vec<String> {
    let mut out = vec![];
    if tls.insecure {
        out.push(
            "CONNECTION_GATEWAY_TLS_INSECURE is set: gateway certificates and hostnames are not verified, so \
             anyone on the network path can pose as a gateway and collect client tokens"
                .to_owned(),
        );
    }
    if tls.certificate.is_some() != tls.key.is_some() {
        out.push("set both CONNECTION_GATEWAY_AUTH_CERTIFICATE and CONNECTION_GATEWAY_AUTH_KEY, or neither".to_owned());
    }
    out
}

/// Opens admin connections to gateways with the configured client certificate, and the relay's client
/// connections to their public ports.
#[derive(Clone)]
pub struct GatewayClient {
    tls: Arc<ClientConfig>,
    /// The public port is what browsers used to reach, so its certificate may come from a public CA even when
    /// the admin port's comes from `CONNECTION_GATEWAY_AUTH_CA`: both are trusted, and no client certificate.
    public_tls: Arc<ClientConfig>,
    timeout: Duration,
}

impl GatewayClient {
    /// Verifies against `CONNECTION_GATEWAY_AUTH_CA` if set, else the system roots, with hostname checks (B4).
    pub fn new(settings: &GatewayTls) -> anyhow::Result<Self> {
        let ca = match &settings.ca {
            Some(path) => {
                let mut certs = vec![];
                for cert in CertificateDer::pem_file_iter(path)? {
                    certs.push(cert?);
                }
                anyhow::ensure!(!certs.is_empty(), "{} holds no certificate", path.display());
                Some(certs)
            }
            None => None,
        };
        let builder = || -> anyhow::Result<_> {
            Ok(ClientConfig::builder_with_provider(provider()).with_safe_default_protocol_versions()?)
        };
        let any = || Arc::new(AcceptAny(provider().signature_verification_algorithms));
        let admin = if settings.insecure {
            builder()?.dangerous().with_custom_certificate_verifier(any())
        } else if let Some(ca) = &ca {
            let mut roots = RootCertStore::empty();
            for cert in ca {
                roots.add(cert.clone())?;
            }
            builder()?.with_root_certificates(roots)
        } else {
            builder()?.with_root_certificates(NATIVE_ROOTS.clone())
        };
        let config = match (&settings.certificate, &settings.key) {
            (Some(cert), Some(key)) => {
                let chain = CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?;
                admin.with_client_auth_cert(chain, PrivateKeyDer::from_pem_file(key)?)?
            }
            _ => admin.with_no_client_auth(),
        };
        let public = if settings.insecure {
            builder()?.dangerous().with_custom_certificate_verifier(any())
        } else {
            let mut roots = (*NATIVE_ROOTS.clone()).clone();
            for cert in ca.iter().flatten() {
                roots.add(cert.clone())?;
            }
            builder()?.with_root_certificates(roots)
        };
        Ok(GatewayClient {
            tls: Arc::new(config),
            public_tls: Arc::new(public.with_no_client_auth()),
            timeout: TIMEOUT,
        })
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Hands the gateway a new client token and returns it.
    pub async fn authorize_client(&self, gw: &gateway::Model) -> anyhow::Result<String> {
        let token = hex::encode(rand::rng().random::<[u8; 32]>());
        let message = serde_json::json!({ "_": "authorize-client", "token": token }).to_string();
        self.session(gw, Some(message)).await?;
        Ok(token)
    }

    /// Opens a client connection to the gateway's public port, as the browser used to, for the relay.
    pub async fn connect_client(&self, gw: &gateway::Model) -> anyhow::Result<ClientStream> {
        let port = u16::try_from(gw.port)?;
        let connect = async {
            let tcp = TcpStream::connect((gw.host.as_str(), port)).await?;
            let _ = tcp.set_nodelay(true);
            let io: Box<dyn Io> = if gw.secure {
                let name = ServerName::try_from(gw.host.trim_start_matches('[').trim_end_matches(']').to_owned())?;
                Box::new(TlsConnector::from(self.public_tls.clone()).connect(name, tcp).await?)
            } else {
                Box::new(tcp)
            };
            let (ws, _) = tokio_tungstenite::client_async(Chosen::url_of(gw), io).await?;
            anyhow::Ok(ws)
        };
        tokio::time::timeout(self.timeout, connect)
            .await
            .map_err(|_| anyhow::anyhow!("no answer within {:?}", self.timeout))?
    }

    /// TLS and websocket handshake only, no token issued: for the admin zone's probe.
    pub async fn probe(&self, gw: &gateway::Model) -> anyhow::Result<()> {
        self.session(gw, None).await
    }

    async fn session(&self, gw: &gateway::Model, message: Option<String>) -> anyhow::Result<()> {
        let port = u16::try_from(gw.admin_port)?;
        let connect = async {
            let tcp = TcpStream::connect((gw.host.as_str(), port)).await?;
            let name = ServerName::try_from(gw.host.trim_start_matches('[').trim_end_matches(']').to_owned())?;
            let tls = TlsConnector::from(self.tls.clone()).connect(name, tcp).await?;
            let url = format!("wss://{}:{port}/", host_for_url(&gw.host));
            let (mut ws, _) = tokio_tungstenite::client_async(url, tls).await?;
            if let Some(m) = message {
                ws.send(Message::text(m)).await?;
            }
            anyhow::Ok(ws)
        };
        let mut ws = tokio::time::timeout(self.timeout, connect)
            .await
            .map_err(|_| anyhow::anyhow!("no answer within {:?}", self.timeout))??;
        // The token is out once sent; a gateway slow to finish the close handshake doesn't undo that
        let _ = tokio::time::timeout(Duration::from_secs(1), async {
            ws.close(None).await.ok();
            while let Some(Ok(_)) = ws.next().await {}
        })
        .await;
        Ok(())
    }
}

/// Tries the enabled gateways in random order; any failure moves on to the next (B13).
pub async fn choose(db: &DatabaseConnection, tls: &GatewayTls) -> CoreResult<Chosen> {
    let mut gateways = gateway::Entity::find().filter(gateway::Column::Enabled.eq(true)).all(db).await?;
    if gateways.is_empty() {
        return Err(CoreError::Unavailable(NO_GATEWAYS.to_owned()));
    }
    gateways.shuffle(&mut rand::rng());
    let client = GatewayClient::new(tls).map_err(|e| {
        tracing::error!("gateway TLS configuration: {e:#}");
        CoreError::Unavailable(NO_GATEWAYS.to_owned())
    })?;
    choose_from(&client, gateways).await
}

pub async fn choose_from(client: &GatewayClient, gateways: Vec<gateway::Model>) -> CoreResult<Chosen> {
    for gw in gateways {
        match client.authorize_client(&gw).await {
            Ok(auth_token) => return Ok(Chosen { gateway: gw, auth_token }),
            Err(e) => {
                tracing::warn!(gateway = gw.id, host = %gw.host, port = gw.admin_port, "gateway unavailable: {e:#}")
            }
        }
    }
    Err(CoreError::Unavailable(NO_GATEWAYS.to_owned()))
}

/// `CONNECTION_GATEWAY_TLS_INSECURE`: any certificate, any name, as Django did. Handshake signatures still checked.
#[derive(Debug)]
struct AcceptAny(WebPkiSupportedAlgorithms);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}
