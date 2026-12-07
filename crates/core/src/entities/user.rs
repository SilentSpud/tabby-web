use chrono::{DateTime, Utc};
use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "app_user")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub password: String,
    pub last_login: Option<DateTime<Utc>>,
    pub is_superuser: bool,
    #[sea_orm(unique)]
    pub username: String,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub is_staff: bool,
    pub is_active: bool,
    pub date_joined: DateTime<Utc>,
    pub active_version: Option<String>,
    pub custom_connection_gateway: Option<String>,
    pub custom_connection_gateway_token: Option<String>,
    pub created_at: DateTime<Utc>,
    pub modified_at: DateTime<Utc>,
    pub active_config_id: Option<i64>,
    pub config_sync_token: String,
    pub force_pro: bool,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_many = "super::config::Entity")]
    Config,
    #[sea_orm(has_many = "super::social_auth::Entity")]
    SocialAuth,
}

impl Related<super::config::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Config.def()
    }
}

impl Related<super::social_auth::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::SocialAuth.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
