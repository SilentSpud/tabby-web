use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ConnectionTrait, DatabaseConnection, EntityTrait, IntoActiveModel, QueryOrder,
    TransactionTrait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::audit::{self, Actor};
use crate::entities::gateway;
use crate::{CoreError, CoreResult};

#[derive(Clone, Debug, Serialize)]
pub struct GatewayInfo {
    pub id: i64,
    pub host: String,
    pub port: i32,
    pub admin_port: i32,
    pub enabled: bool,
    pub secure: bool,
}

impl From<gateway::Model> for GatewayInfo {
    fn from(g: gateway::Model) -> Self {
        GatewayInfo {
            id: g.id,
            host: g.host,
            port: g.port,
            admin_port: g.admin_port,
            enabled: g.enabled,
            secure: g.secure,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct NewGateway {
    pub host: String,
    pub port: i32,
    pub admin_port: i32,
    pub secure: bool,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct GatewayPatch {
    pub host: Option<String>,
    pub port: Option<i32>,
    pub admin_port: Option<i32>,
    pub secure: Option<bool>,
    pub enabled: Option<bool>,
}

fn check_host(host: &str) -> CoreResult<()> {
    if host.trim().is_empty() || host.chars().count() > 255 || host.chars().any(char::is_whitespace) {
        return Err(CoreError::field("host", "Enter a host name without spaces, at most 255 characters."));
    }
    Ok(())
}

fn check_port(field: &str, port: i32) -> CoreResult<()> {
    if !(1..=65535).contains(&port) {
        return Err(CoreError::field(field, "Enter a port between 1 and 65535."));
    }
    Ok(())
}

pub async fn list_gateways<C: ConnectionTrait>(db: &C) -> CoreResult<Vec<GatewayInfo>> {
    Ok(gateway::Entity::find().order_by_asc(gateway::Column::Id).all(db).await?.into_iter().map(Into::into).collect())
}

pub async fn get_gateway<C: ConnectionTrait>(db: &C, id: i64) -> CoreResult<GatewayInfo> {
    Ok(gateway::Entity::find_by_id(id).one(db).await?.ok_or(CoreError::NotFound)?.into())
}

// PROBE HOOK (gateways area): `POST gateways/<id>/probe` belongs beside these, built on `core::gateways`' mTLS client

pub async fn add_gateway(db: &DatabaseConnection, actor: &Actor, new: NewGateway) -> CoreResult<GatewayInfo> {
    check_host(&new.host)?;
    check_port("port", new.port)?;
    check_port("admin_port", new.admin_port)?;
    let txn = db.begin().await?;
    let g = gateway::ActiveModel {
        host: Set(new.host.trim().to_owned()),
        port: Set(new.port),
        admin_port: Set(new.admin_port),
        secure: Set(new.secure),
        enabled: Set(new.enabled),
        ..Default::default()
    }
    .insert(&txn)
    .await?;
    audit::record(
        &txn,
        actor,
        "gateway.add",
        "gateway",
        Some(g.id.to_string()),
        json!({"host": g.host, "port": g.port, "admin_port": g.admin_port, "secure": g.secure, "enabled": g.enabled}),
    )
    .await?;
    txn.commit().await?;
    Ok(g.into())
}

pub async fn edit_gateway(
    db: &DatabaseConnection,
    actor: &Actor,
    id: i64,
    patch: GatewayPatch,
) -> CoreResult<GatewayInfo> {
    if let Some(h) = &patch.host {
        check_host(h)?;
    }
    if let Some(p) = patch.port {
        check_port("port", p)?;
    }
    if let Some(p) = patch.admin_port {
        check_port("admin_port", p)?;
    }
    let txn = db.begin().await?;
    let g = gateway::Entity::find_by_id(id).one(&txn).await?.ok_or(CoreError::NotFound)?;
    let mut detail = Map::new();
    let mut am = g.clone().into_active_model();
    if let Some(h) = patch.host.map(|h| h.trim().to_owned()).filter(|h| *h != g.host) {
        detail.insert("host".into(), json!({"old": g.host, "new": h}));
        am.host = Set(h);
    }
    if let Some(p) = patch.port.filter(|p| *p != g.port) {
        detail.insert("port".into(), json!({"old": g.port, "new": p}));
        am.port = Set(p);
    }
    if let Some(p) = patch.admin_port.filter(|p| *p != g.admin_port) {
        detail.insert("admin_port".into(), json!({"old": g.admin_port, "new": p}));
        am.admin_port = Set(p);
    }
    if let Some(s) = patch.secure.filter(|s| *s != g.secure) {
        detail.insert("secure".into(), json!({"old": g.secure, "new": s}));
        am.secure = Set(s);
    }
    if let Some(e) = patch.enabled.filter(|e| *e != g.enabled) {
        detail.insert("enabled".into(), json!({"old": g.enabled, "new": e}));
        am.enabled = Set(e);
    }
    if detail.is_empty() {
        return Ok(g.into());
    }
    let g = am.update(&txn).await?;
    audit::record(&txn, actor, "gateway.edit", "gateway", Some(id.to_string()), Value::Object(detail)).await?;
    txn.commit().await?;
    Ok(g.into())
}

pub async fn remove_gateway(db: &DatabaseConnection, actor: &Actor, id: i64) -> CoreResult<()> {
    let txn = db.begin().await?;
    let g = gateway::Entity::find_by_id(id).one(&txn).await?.ok_or(CoreError::NotFound)?;
    gateway::Entity::delete_by_id(id).exec(&txn).await?;
    audit::record(
        &txn,
        actor,
        "gateway.remove",
        "gateway",
        Some(id.to_string()),
        json!({"host": g.host, "port": g.port}),
    )
    .await?;
    txn.commit().await?;
    Ok(())
}
