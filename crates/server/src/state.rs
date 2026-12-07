use std::sync::Arc;

use sea_orm::DatabaseConnection;
use tabby_core::config::Settings;
use tabby_core::oauth::OAuth;

use crate::web::WebAssets;

/// Shared by every handler. Area work adds its own fields (caches, clients) here.
#[derive(Clone)]
pub struct AppState {
    pub settings: Arc<Settings>,
    pub db: DatabaseConnection,
    pub web: Arc<WebAssets>,
    /// Replaceable in tests to point the providers at a mock.
    pub oauth: Arc<OAuth>,
}

impl AppState {
    pub fn new(settings: Settings, db: DatabaseConnection) -> Self {
        let web = Arc::new(WebAssets::load(&settings));
        let settings = Arc::new(settings);
        let oauth = Arc::new(OAuth::new(settings.clone()));
        AppState { settings, db, web, oauth }
    }
}
