//! `/`: the rail, the warnings and the terminal iframe (Angular's `MainComponent`).
use leptos::prelude::*;

use crate::api::{self, types::SessionState};
use crate::browser;
use crate::dialogs::{config::ConfigDialog, settings::SettingsDialog, upgrade::UpgradeDialog};
use crate::state::AppCtx;
use crate::ui::{ErrorLine, Fa, Icon};

const VERSIONS_HELP: &str = "https://github.com/Eugeny/tabby-web#adding-tabby-app-versions";

#[component]
pub fn MainView() -> impl IntoView {
    let state = Resource::new_blocking(|| (), |_| api::get_session_state());
    view! {
        <Suspense>
            {move || Suspend::new(async move {
                match state.await {
                    Ok(s) => view! { <Main state=s /> }.into_any(),
                    Err(e) => view! { <LoadError message=api::error_text(&e) /> }.into_any(),
                }
            })}
        </Suspense>
    }
}

#[component]
fn LoadError(message: String) -> impl IntoView {
    view! {
        <div class="center-page">
            <div class="center-box">
                <h3>"Tabby Web couldn't load"</h3>
                <p class="text-muted">{message}</p>
                <a class="btn btn-secondary" href="/" rel="external">"Try again"</a>
            </div>
        </div>
    }
}

#[component]
fn Main(state: SessionState) -> impl IntoView {
    let ctx = AppCtx::new(state);
    provide_context(ctx);
    let config_open = RwSignal::new(false);
    let settings_open = RwSignal::new(false);
    let upgrade_open = RwSignal::new(false);
    let iframe = NodeRef::<leptos::html::Iframe>::new();

    terminal_effect(ctx, iframe);
    #[cfg(feature = "hydrate")]
    register_bridge(ctx, upgrade_open);

    let logged_in = move || ctx.logged_in();
    let is_staff = move || ctx.user.with(|u| u.as_ref().is_some_and(|u| u.is_staff));
    let no_versions = move || ctx.versions.with(Vec::is_empty);

    view! {
        <div class="main">
            <nav class="main-rail">
                <img class="main-logo" src="/logo.svg" alt="Tabby" />
                <div class="main-rail-spacer"></div>
                <Show when=is_staff>
                    <a class="main-rail-btn" href="/admin" rel="external" title="Admin">
                        <Fa i=Icon::Shield class="fa-lg" />
                    </a>
                </Show>
                <button class="main-rail-btn" title="Manage configs" on:click=move |_| config_open.set(true)>
                    <Fa i=Icon::File class="fa-lg" />
                </button>
                <Show
                    when=logged_in
                    fallback=|| {
                        view! {
                            <a class="main-rail-btn main-rail-gap" href="/login" rel="external" title="Log in">
                                <Fa i=Icon::SignIn class="fa-lg" />
                            </a>
                        }
                    }
                >
                    <button class="main-rail-btn" title="Settings" on:click=move |_| settings_open.set(true)>
                        <Fa i=Icon::Gear class="fa-lg" />
                    </button>
                    <button class="main-rail-btn main-rail-gap" title="Log out" on:click=|_| browser::logout()>
                        <Fa i=Icon::SignOut class="fa-lg" />
                    </button>
                </Show>
            </nav>
            <div class="main-terminal">
                <iframe node_ref=iframe class="main-frame" title="Tabby" hidden=move || !ctx.show_app.get()></iframe>
                <ErrorLine message=ctx.error />
                // F2: versions, not configs
                <Show when=no_versions>
                    <div class="alert alert-warning">
                        <Fa i=Icon::Warning />
                        <div>
                            "You haven't added any Tabby versions, see here "
                            <a href=VERSIONS_HELP target="_blank" rel="noopener">"for instructions"</a>
                            "."
                        </div>
                    </div>
                </Show>
                <Show when=move || ctx.missing.with(Option::is_some)>
                    <div class="alert alert-warning">
                        <Fa i=Icon::Warning />
                        <div>
                            "You've last used this config with Tabby v" {move || ctx.missing.get().unwrap_or_default()}
                            ", which is no longer available on this server."
                        </div>
                    </div>
                </Show>
                <Show when=move || ctx.show_app.get() && !logged_in()>
                    <div class="alert alert-warning">
                        <Fa i=Icon::Save />
                        <div>"To save profiles and settings, " <a href="/login" rel="external">"log in"</a> "."</div>
                    </div>
                </Show>
            </div>
            <ConfigDialog open=config_open />
            <SettingsDialog open=settings_open />
            <UpgradeDialog open=upgrade_open />
        </div>
    }
}

/// Points the iframe at the active config and version whenever either changes. Browser only.
fn terminal_effect(ctx: AppCtx, iframe: NodeRef<leptos::html::Iframe>) {
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        use crate::bridge;
        ctx.reload.track();
        let (Some(el), Some(config), Some(version)) =
            (iframe.get(), ctx.active_config(), ctx.version.get())
        else {
            if iframe.get().is_some() {
                ctx.show_app.set(false);
                bridge::unload();
            }
            return;
        };
        let user = ctx.user.get_untracked();
        let gateway = user.as_ref().and_then(|u| {
            u.custom_connection_gateway
                .clone()
                .filter(|g| !g.is_empty())
                .map(|g| {
                    (
                        g,
                        u.custom_connection_gateway_token
                            .clone()
                            .unwrap_or_default(),
                    )
                })
        });
        bridge::load(
            el,
            bridge::Load {
                config_id: config.id,
                temporary: config.is_temporary(),
                version: version.version.clone(),
                plugins: version.plugins.clone(),
                gateway,
                connection_limit: ctx.limit.get_untracked(),
            },
        );
        ctx.show_app.set(true);
        ctx.record_selection(config.id, version.version);
    });
    #[cfg(not(feature = "hydrate"))]
    let _ = (ctx, iframe);
}

/// The bridge's callbacks: socket list, connection limit, failed saves.
#[cfg(feature = "hydrate")]
fn register_bridge(ctx: AppCtx, upgrade_open: RwSignal<bool>) {
    use crate::bridge;
    use crate::dialogs::upgrade::{SKIP_ACTIVE, UpgradeAnswer};

    let answer = UpgradeAnswer::provide();
    bridge::register(
        move |list| ctx.sockets.set(list),
        move || {
            let (promise, resolve) = bridge::deferred();
            if browser::flag(true, SKIP_ACTIVE) {
                let _ = resolve.call1(&wasm_bindgen::JsValue::NULL, &wasm_bindgen::JsValue::TRUE);
            } else {
                answer.set(resolve);
                upgrade_open.set(true);
            }
            promise
        },
        move |message| {
            ctx.error
                .set(Some(format!("Couldn't save the config: {message}")))
        },
    );
}
