use chrono::{DateTime, Utc};
use sea_orm::entity::prelude::*;

/// `extra_data` is text on SQLite and longtext on MariaDB (social-auth-app-django 4.0), so it's kept as a
/// string and parsed with [`Model::extra`].
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "social_auth_usersocialauth")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    pub provider: String,
    pub uid: String,
    #[sea_orm(column_type = "Text")]
    pub extra_data: String,
    pub user_id: i64,
    pub created: DateTime<Utc>,
    pub modified: DateTime<Utc>,
}

impl Model {
    pub fn extra(&self) -> serde_json::Map<String, serde_json::Value> {
        serde_json::from_str(&self.extra_data).unwrap_or_default()
    }
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(belongs_to = "super::user::Entity", from = "Column::UserId", to = "super::user::Column::Id")]
    User,
}

impl Related<super::user::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::User.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
