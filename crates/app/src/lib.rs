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
use leptos_router::{Lazy, SsrMode, path};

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
                <ParentRoute path=path!("/admin") view={Lazy::<admin::LayoutPage>::new()} ssr=SsrMode::Async>
                    <Route path=path!("") view={Lazy::<admin::UsersPage>::new()} />
                    <Route path=path!("users") view={Lazy::<admin::UsersPage>::new()} />
                    <Route path=path!("users/:id") view={Lazy::<admin::UserPage>::new()} />
                    <Route path=path!("roles") view={Lazy::<admin::RolesPage>::new()} />
                    <Route path=path!("duplicates") view={Lazy::<admin::DuplicatesPage>::new()} />
                    <Route path=path!("gateways") view={Lazy::<admin::GatewaysPage>::new()} />
                    <Route path=path!("versions") view={Lazy::<admin::VersionsPage>::new()} />
                    <Route path=path!("audit") view={Lazy::<admin::AuditPage>::new()} />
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
    // Lazy admin routes can only hydrate asynchronously
    leptos::mount::hydrate_lazy(App);
}
