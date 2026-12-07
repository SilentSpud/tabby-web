use std::sync::Arc;

use sea_orm::DatabaseConnection;
use tabby_core::config::Settings;

use crate::web::WebAssets;

/// Shared by every handler. Area work adds its own fields (caches, clients) here.
#[derive(Clone)]
pub struct AppState {
    pub settings: Arc<Settings>,
    pub db: DatabaseConnection,
    pub web: Arc<WebAssets>,
}

impl AppState {
    pub fn new(settings: Settings, db: DatabaseConnection) -> Self {
        let web = Arc::new(WebAssets::load(&settings));
        AppState { settings: Arc::new(settings), db, web }
    }
}
