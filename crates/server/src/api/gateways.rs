//! `POST /api/1/gateways/choose`. Needs a signed-in caller unless `CONNECTION_GATEWAY_REQUIRE_LOGIN` is off, and
//! is limited per caller (`tabby_core::gateways::limits`, which says what the gateway protocol can't enforce).
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::time::Instant;

use axum::extract::{ConnectInfo, State};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Extension, Json, Router};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde_json::json;
use tabby_core::gateways::limits::{Caller, Refusal};
use tabby_core::{gateways, roles};

use crate::AppState;
use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};

pub const LOGIN_REQUIRED: &str = "Log in to connect through a connection gateway.";

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/1/gateways/choose", post(choose))
}

/// A proxy's own address is no use as a key, so behind one (a loopback or private peer) the last
/// `X-Forwarded-For` hop counts: the address that proxy saw. A direct client can't spoof it that way.
fn client_ip(headers: &HeaderMap, peer: Option<SocketAddr>) -> IpAddr {
    let peer = peer.map(|p| p.ip().to_canonical());
    let behind_proxy = peer.is_none_or(|ip| match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
    });
    let forwarded = || {
        let value = headers.get_all("x-forwarded-for").iter().next_back()?.to_str().ok()?;
        value.rsplit(',').next()?.trim().parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
    };
    behind_proxy.then(forwarded).flatten().or(peer).unwrap_or(IpAddr::V6(Ipv6Addr::UNSPECIFIED))
}

fn too_many(refusal: Refusal) -> Response {
    let secs = refusal.retry_after().as_secs().max(1);
    let mut res = (StatusCode::TOO_MANY_REQUESTS, Json(json!({ "detail": refusal.message() }))).into_response();
    res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(secs));
    res
}

async fn choose(
    State(state): State<AppState>,
    auth: Auth,
    headers: HeaderMap,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> ApiResult<Response> {
    let user = auth.user().cloned();
    let caller = match &user {
        Some(u) => Caller::User(u.id),
        None if state.settings.gateway_require_login => return Err(ApiError::forbidden(LOGIN_REQUIRED)),
        None => Caller::Anonymous(client_ip(&headers, peer.map(|Extension(ConnectInfo(p))| p))),
    };
    let limit = roles::resolve(&state.db, user.as_ref()).await?.connection_limit;
    let lease = match state.gateway_limits.admit(caller, limit, Instant::now()) {
        Ok(lease) => lease,
        Err(refusal) => return Ok(too_many(refusal)),
    };
    let chosen = match gateways::choose(&state.db, &state.settings.gateway_tls).await {
        Ok(c) => c,
        Err(e) => {
            state.gateway_limits.release(caller, lease);
            return Err(e.into());
        }
    };
    let g = &chosen.gateway;
    Ok(Json(json!({
        "id": g.id,
        "url": chosen.url(),
        "auth_token": chosen.auth_token,
        "host": g.host,
        "port": g.port,
        "admin_port": g.admin_port,
        "enabled": g.enabled,
        "secure": g.secure,
    }))
    .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_ip_trusts_forwarded_only_from_a_proxy() {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "198.51.100.7, 203.0.113.9".parse().unwrap());
        let proxy: SocketAddr = "10.0.0.2:5000".parse().unwrap();
        let direct: SocketAddr = "192.0.2.1:5000".parse().unwrap();
        assert_eq!(client_ip(&h, Some(proxy)), "203.0.113.9".parse::<IpAddr>().unwrap());
        assert_eq!(client_ip(&h, Some(direct)), "192.0.2.1".parse::<IpAddr>().unwrap());
        assert_eq!(client_ip(&HeaderMap::new(), Some(proxy)), "10.0.0.2".parse::<IpAddr>().unwrap());
        assert_eq!(client_ip(&h, None), "203.0.113.9".parse::<IpAddr>().unwrap());
    }
}
