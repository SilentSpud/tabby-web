//! The Leptos UI (plan §4): server-rendered by the `ssr` build, hydrated by the `hydrate` (WASM) build.
#![recursion_limit = "256"]

pub mod admin;
pub mod api;
pub mod bridge;
pub mod browser;
pub mod dialogs;
pub mod logic;
pub mod login;
pub mod main_view;
#[cfg(feature = "ssr")]
pub mod server;
pub mod shell;
pub mod state;
pub mod ui;

use leptos::prelude::*;
use leptos_meta::{Title, provide_meta_context};
use leptos_router::components::{ParentRoute, Redirect, Route, Router, Routes};
use leptos_router::{SsrMode, path};

pub use shell::shell;

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();
    view! {
        <Title text="Tabby" />
        <Router>
            <Routes fallback=|| view! { <NotFound /> }>
                <Route path=path!("/") view=main_view::MainView ssr=SsrMode::Async />
                <Route path=path!("/app") view=|| view! { <Redirect path="/" /> } ssr=SsrMode::Async />
                <Route path=path!("/login") view=login::Login ssr=SsrMode::Async />
                <ParentRoute path=path!("/admin") view=admin::AdminLayout ssr=SsrMode::Async>
                    <Route path=path!("") view=admin::users::Users />
                    <Route path=path!("users") view=admin::users::Users />
                    <Route path=path!("users/:id") view=admin::users::UserDetail />
                    <Route path=path!("roles") view=admin::roles::Roles />
                    <Route path=path!("duplicates") view=admin::duplicates::Duplicates />
                    <Route path=path!("gateways") view=admin::gateways::Gateways />
                    <Route path=path!("versions") view=admin::versions::Versions />
                    <Route path=path!("audit") view=admin::audit::Audit />
                </ParentRoute>
            </Routes>
        </Router>
    }
}

#[component]
fn NotFound() -> impl IntoView {
    #[cfg(feature = "ssr")]
    if let Some(res) = use_context::<leptos_axum::ResponseOptions>() {
        res.set_status(http::StatusCode::NOT_FOUND);
    }
    view! {
        <div class="center-page">
            <div class="center-box">
                <h3>"Not found"</h3>
                <p class="text-muted">"The requested page was not found on this server."</p>
                <a class="btn btn-secondary" href="/" rel="external">"Back to Tabby"</a>
            </div>
        </div>
    }
}

#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    console_error_panic_hook::set_once();
    leptos::mount::hydrate_body(App);
}
