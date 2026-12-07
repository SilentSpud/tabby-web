use std::sync::Arc;

use leptos::config::LeptosOptions;
use sea_orm::DatabaseConnection;
use tabby_core::config::Settings;
use tabby_core::oauth::OAuth;
use tabby_core::storage::Storage;
use tabby_core::versions::Catalog;

use crate::web::WebAssets;

/// Shared by every handler. Area work adds its own fields (caches, clients) here.
#[derive(Clone)]
pub struct AppState {
    pub settings: Arc<Settings>,
    pub db: DatabaseConnection,
    pub web: Arc<WebAssets>,
    /// Where the Leptos build lives and what it is called.
    pub leptos: LeptosOptions,
    pub storage: Arc<Storage>,
    pub versions: Arc<Catalog>,
    /// Replaceable in tests to point the providers at a mock.
    pub oauth: Arc<OAuth>,
}

impl AppState {
    pub fn new(settings: Settings, db: DatabaseConnection) -> Self {
        let leptos = crate::ui::options();
        let web = Arc::new(WebAssets::load(&settings, &crate::ui::site_root(&leptos)));
        let settings = Arc::new(settings);
        // `serve` checks APP_DIST_STORAGE first, so this only fails in tests with a bad setting
        let storage = Arc::new(Storage::from_url(&settings.app_dist_storage).expect("APP_DIST_STORAGE"));
        let versions = Arc::new(Catalog::new(storage.clone()));
        let oauth = Arc::new(OAuth::new(settings.clone()));
        AppState { settings, db, web, leptos, storage, versions, oauth }
    }
}
