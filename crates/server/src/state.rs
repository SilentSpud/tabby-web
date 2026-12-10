use std::sync::Arc;

use leptos::config::LeptosOptions;
use sea_orm::DatabaseConnection;
use tabby_core::config::Settings;
use tabby_core::gateways::limits::Limits;
use tabby_core::gateways::relay::Tickets;
use tabby_core::oauth::OAuth;

use crate::web::WebAssets;

/// Shared by every handler. Area work adds its own fields (caches, clients) here.
#[derive(Clone)]
pub struct AppState {
    pub settings: Arc<Settings>,
    pub db: DatabaseConnection,
    pub web: Arc<WebAssets>,
    /// Where the Leptos build lives and what it is called.
    pub leptos: LeptosOptions,
    /// Replaceable in tests to point the providers at a mock.
    pub oauth: Arc<OAuth>,
    /// Per-caller open connections and request rates for the gateway relay, for this process.
    pub gateway_limits: Arc<Limits>,
    /// Relay tickets `gateways/choose` handed out that no connection has used yet.
    pub gateway_tickets: Arc<Tickets>,
}

impl AppState {
    pub fn new(settings: Settings, db: DatabaseConnection) -> Self {
        let leptos = crate::ui::options();
        let web = Arc::new(WebAssets::load(&crate::ui::site_root(&leptos)));
        let settings = Arc::new(settings);
        let oauth = Arc::new(OAuth::new(settings.clone()));
        AppState { settings, db, web, leptos, oauth, gateway_limits: Arc::default(), gateway_tickets: Arc::default() }
    }
}
