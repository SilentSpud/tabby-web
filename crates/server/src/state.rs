use std::sync::Arc;

use sea_orm::DatabaseConnection;
use tabby_core::config::Settings;
use tabby_core::storage::Storage;
use tabby_core::versions::Catalog;

use crate::web::WebAssets;

/// Shared by every handler. Area work adds its own fields (caches, clients) here.
#[derive(Clone)]
pub struct AppState {
    pub settings: Arc<Settings>,
    pub db: DatabaseConnection,
    pub web: Arc<WebAssets>,
    pub storage: Arc<Storage>,
    pub versions: Arc<Catalog>,
}

impl AppState {
    pub fn new(settings: Settings, db: DatabaseConnection) -> Self {
        let web = Arc::new(WebAssets::load(&settings));
        // `serve` checks APP_DIST_STORAGE first, so this only fails in tests with a bad setting
        let storage = Arc::new(Storage::from_url(&settings.app_dist_storage).expect("APP_DIST_STORAGE"));
        let versions = Arc::new(Catalog::new(storage.clone()));
        AppState { settings: Arc::new(settings), db, web, storage, versions }
    }
}
