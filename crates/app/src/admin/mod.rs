//! `/admin/*`: the web admin zone (plan §3.7). Every call is refused server-side for non-staff; the layout
//! only decides what to show.
pub mod audit;
pub mod duplicates;
pub mod gateways;
pub mod roles;
pub mod users;
pub mod versions;

use leptos::prelude::*;
use leptos_router::components::{A, Outlet};
use leptos_router::{LazyRoute, lazy_route};

use crate::api::{self, types::AdminUser};
use crate::ui::{Fa, Icon};

/// A page as its own WASM chunk under `cargo leptos --split`: visitors who never open the admin zone never
/// download it. Pages fetch their own data, so `data()` has nothing to start.
macro_rules! lazy_page {
    ($route:ident, $page:path) => {
        #[derive(Debug)]
        pub struct $route;

        #[lazy_route]
        impl LazyRoute for $route {
            fn data() -> Self {
                $route
            }

            fn view(_this: Self) -> AnyView {
                $page().into_any()
            }
        }
    };
}

lazy_page!(LayoutPage, AdminLayout);
lazy_page!(UsersPage, users::Users);
lazy_page!(UserPage, users::UserDetail);
lazy_page!(RolesPage, roles::Roles);
lazy_page!(DuplicatesPage, duplicates::Duplicates);
lazy_page!(GatewaysPage, gateways::Gateways);
lazy_page!(VersionsPage, versions::Versions);
lazy_page!(AuditPage, audit::Audit);

/// The signed-in staff member, for views that differ for superusers.
#[derive(Clone)]
pub struct AdminMe(pub AdminUser);

#[component]
pub fn AdminLayout() -> impl IntoView {
    let me = Resource::new_blocking(|| (), |_| api::admin::me());
    view! {
        <Suspense>
            {move || Suspend::new(async move {
                match me.await {
                    Ok(me) => {
                        let name = me.username.clone();
                        provide_context(AdminMe(me));
                        view! {
                            <div class="adm">
                                <nav class="adm-rail">
                                    <a class="adm-back" href="/" rel="external" title="Back to the terminal">
                                        <img class="main-logo" src="/logo.svg" alt="Tabby" />
                                    </a>
                                    <div class="adm-rail-title">"Admin"</div>
                                    <Section href="/admin/users" icon=Icon::Users label="Users" />
                                    <Section href="/admin/roles" icon=Icon::Key label="Roles" />
                                    <Section href="/admin/duplicates" icon=Icon::Merge label="Duplicates" />
                                    <Section href="/admin/gateways" icon=Icon::Server label="Gateways" />
                                    <Section href="/admin/versions" icon=Icon::Box label="Versions" />
                                    <Section href="/admin/audit" icon=Icon::History label="Audit" />
                                    <div class="grow"></div>
                                    <div class="adm-rail-me mono">{name}</div>
                                </nav>
                                <main class="adm-main">
                                    <Outlet />
                                </main>
                            </div>
                        }
                        .into_any()
                    }
                    Err(e) => view! { <Refused message=api::error_text(&e) /> }.into_any(),
                }
            })}
        </Suspense>
    }
}

#[component]
fn Section(href: &'static str, icon: Icon, label: &'static str) -> impl IntoView {
    view! {
        <A href=href attr:class="adm-rail-item">
            <Fa i=icon />
            <span>{label}</span>
        </A>
    }
}

#[component]
fn Refused(message: String) -> impl IntoView {
    view! {
        <div class="center-page">
            <div class="center-box">
                <h3>"Admin"</h3>
                <p>{message}</p>
                <p class="text-muted">"The admin zone needs a staff account, signed in through the browser."</p>
                <a class="btn btn-secondary" href="/" rel="external">
                    <Fa i=Icon::Back />
                    <span>"Back to Tabby"</span>
                </a>
            </div>
        </div>
    }
}

/// `2026-11-02T09:14:00.000000Z` → `2026-11-02 09:14`.
pub fn short_time(t: &str) -> String {
    t.get(..16)
        .map(|s| s.replace('T', " "))
        .unwrap_or_else(|| t.to_owned())
}

pub fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "–" }
}

/// Previous / next for paginated lists.
#[component]
pub fn Pager(
    page: RwSignal<u32>,
    #[prop(into)] pages: Signal<u32>,
    #[prop(into)] total: Signal<u64>,
) -> impl IntoView {
    view! {
        <div class="adm-pager">
            <span class="text-muted">{move || format!("{} total · page {} of {}", total.get(), page.get(), pages.get())}</span>
            <button class="btn btn-semi btn-sm" disabled=move || { page.get() <= 1 } on:click=move |_| page.update(|p| *p -= 1)>
                "Previous"
            </button>
            <button class="btn btn-semi btn-sm" disabled=move || { page.get() >= pages.get() } on:click=move |_| page.update(|p| *p += 1)>
                "Next"
            </button>
        </div>
    }
}

/// A confirm dialog that wants the given word typed before the action runs (§3.7).
#[component]
pub fn TypedConfirm(
    open: RwSignal<bool>,
    #[prop(into)] word: Signal<String>,
    #[prop(into)] message: Signal<String>,
    #[prop(into)] action: String,
    on_confirm: impl Fn() + Send + Sync + Clone + 'static,
) -> impl IntoView {
    use crate::ui::{Dialog, DialogHeader};
    view! {
        <Dialog open class="dlg-confirm-typed">
            {
                let typed = RwSignal::new(String::new());
                let on_confirm = on_confirm.clone();
                let action = action.clone();
                let title = action.clone();
                view! {
                    <DialogHeader>
                        <h5>{title}</h5>
                    </DialogHeader>
                    <div class="dlg-body">
                        <p>{move || message.get()}</p>
                        <div class="field">
                            <input class="input mono" id="adm-confirm" type="text" autocomplete="off" bind:value=typed />
                            <label for="adm-confirm">{move || format!("Type {} to confirm", word.get())}</label>
                        </div>
                    </div>
                    <footer class="dlg-footer">
                        <div class="grow"></div>
                        <button
                            class="btn btn-danger"
                            disabled=move || typed.get() != word.get()
                            on:click=move |_| {
                                on_confirm();
                                open.set(false);
                            }
                        >
                            {action}
                        </button>
                        <button class="btn btn-secondary" on:click=move |_| open.set(false)>"Cancel"</button>
                    </footer>
                }
            }
        </Dialog>
    }
}
