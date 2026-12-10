//! Settings: logins (B15), sync token, custom gateway, connections, about (Angular's `SettingsModalComponent`).
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::connections::ConnectionList;
use crate::api;
use crate::browser;
use crate::logic;
use crate::state::AppCtx;
use crate::ui::{Dialog, DialogHeader, ErrorLine, Fa, Icon};

#[component]
pub fn SettingsDialog(open: RwSignal<bool>) -> impl IntoView {
    view! {
        <Dialog open class="dlg-settings">
            <SettingsBody open />
        </Dialog>
    }
}

/// Built on each opening, so the fields start from the saved user and Cancel just drops them.
#[component]
fn SettingsBody(open: RwSignal<bool>) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let user = ctx.user.get_untracked().unwrap_or_default();
    let gateway_on = RwSignal::new(user.custom_connection_gateway.as_deref().is_some_and(|g| !g.is_empty()));
    let address = RwSignal::new(user.custom_connection_gateway.clone().unwrap_or_default());
    let token = RwSignal::new(user.custom_connection_gateway_token.clone().unwrap_or_default());
    // Only the hash is stored, so a token is shown just once, right after it's generated
    let sync_token = RwSignal::new(None::<String>);
    let has_github = move || ctx.links.with(|l| l.iter().any(|l| l.provider == "github"));
    let error = RwSignal::new(None::<String>);
    let confirm_regen = RwSignal::new(false);
    let confirm_logout = RwSignal::new(false);

    let regenerate = move |_| {
        spawn_local(async move {
            match api::regenerate_token().await {
                Ok(t) => {
                    sync_token.set(Some(t));
                    confirm_regen.set(false);
                }
                Err(e) => error.set(Some(api::error_text(&e))),
            }
        });
    };
    let apply = move |_| {
        let update =
            logic::gateway_update(gateway_on.get_untracked(), &address.get_untracked(), &token.get_untracked());
        spawn_local(async move {
            match api::update_user(update).await {
                Ok(saved) => {
                    let gateway_changed = ctx.user.with_untracked(|u| {
                        u.as_ref().is_none_or(|u| {
                            (&u.custom_connection_gateway, &u.custom_connection_gateway_token)
                                != (&saved.custom_connection_gateway, &saved.custom_connection_gateway_token)
                        })
                    });
                    ctx.user.set(Some(saved));
                    if gateway_changed {
                        ctx.reload.update(|n| *n += 1);
                    }
                    open.set(false);
                }
                Err(e) => error.set(Some(api::error_text(&e))),
            }
        });
    };

    view! {
        <DialogHeader>
            <h3>{tr!("settings.title")}</h3>
        </DialogHeader>
        <div class="dlg-body">
            <ErrorLine message=error />
            <section class="mb-3">
                <h5>{tr!("settings.logins")}</h5>
                <LoginList error />
                {user.is_sponsor.then(|| view! {
                    <div class="alert alert-success"><Fa i=Icon::Check /><div>{tr!("settings.sponsor_thanks")}</div></div>
                })}
                <Show when=move || ctx.github_login && !has_github()>
                    <a class="btn btn-info" href="/api/1/auth/social/login/github" rel="external">
                        <Fa i=Icon::Github />
                        <span>{tr!("settings.connect_github")}</span>
                    </a>
                </Show>
            </section>
            <section class="mb-3 mt-4">
                <h5>{tr!("settings.sync")}</h5>
                <Show
                    when=move || sync_token.with(Option::is_some)
                    fallback=move || view! {
                        <div class="row">
                            <small class="text-muted grow">{tr!("settings.sync_hidden")}</small>
                            <button class="btn btn-dark" title=tr!("settings.regenerate") on:click=move |_| confirm_regen.set(true)>
                                <Fa i=Icon::Rotate />
                                <span>{tr!("settings.regenerate")}</span>
                            </button>
                        </div>
                    }
                >
                    <div class="row">
                        <div class="field grow">
                            <input class="input mono" id="dlg-sync-token" type="text" readonly prop:value=move || sync_token.get().unwrap_or_default() />
                            <label for="dlg-sync-token">{tr!("settings.sync_token")}</label>
                        </div>
                        <button class="btn btn-dark" title=tr!("settings.copy") on:click=move |_| browser::copy_to_clipboard(sync_token.get_untracked().unwrap_or_default())>
                            <Fa i=Icon::Copy />
                        </button>
                    </div>
                    <div class="alert alert-warning dlg-confirm">
                        <Fa i=Icon::Warning />
                        <div class="grow">{tr!("settings.sync_once")}</div>
                    </div>
                </Show>
                <Show when=move || confirm_regen.get()>
                    <div class="alert alert-warning dlg-confirm">
                        <div class="grow">{tr!("settings.regenerate_warning")}</div>
                        <button class="btn btn-warning btn-sm" on:click=regenerate>{tr!("settings.regenerate")}</button>
                        <button class="btn btn-secondary btn-sm" on:click=move |_| confirm_regen.set(false)>{tr!("common.cancel")}</button>
                    </div>
                </Show>
            </section>
            <section class="mb-3 mt-4">
                <h5>{tr!("settings.sessions")}</h5>
                <small class="text-muted d-block mb-2">{tr!("settings.sessions_help")}</small>
                <button class="btn btn-secondary" on:click=move |_| confirm_logout.set(true)>
                    <Fa i=Icon::SignOut />
                    <span>{tr!("settings.log_out_everywhere")}</span>
                </button>
                <Show when=move || confirm_logout.get()>
                    <div class="alert alert-warning dlg-confirm">
                        <div class="grow">{tr!("settings.log_out_everywhere_warning")}</div>
                        <button class="btn btn-warning btn-sm" on:click=|_| browser::logout_everywhere()>{tr!("settings.log_out_everywhere")}</button>
                        <button class="btn btn-secondary btn-sm" on:click=move |_| confirm_logout.set(false)>{tr!("common.cancel")}</button>
                    </div>
                </Show>
            </section>
            <section class="mb-3 mt-4">
                <h5>{tr!("settings.gateway")}</h5>
                <label class="switch">
                    <input type="checkbox" bind:checked=gateway_on />
                    <span>{tr!("settings.use_gateway")}</span>
                </label>
                <small class="text-muted d-block">
                    {crate::i18n::before(&tr!("settings.gateway_help"), "link")}
                    <a href="https://github.com/Eugeny/tabby-connection-gateway#readme" target="_blank" rel="noopener">
                        "tabby-connection-gateway"
                    </a>
                    {crate::i18n::after(&tr!("settings.gateway_help"), "link")}
                </small>
            </section>
            // Hidden decoys so password managers don't fill the gateway token with a login
            <form autocomplete="off" on:submit=|ev| ev.prevent_default()>
                <input class="d-none" type="text" name="fakeusername" tabindex="-1" />
                <input class="d-none" type="password" name="fakepassword" tabindex="-1" />
                <Show when=move || gateway_on.get()>
                    <div class="field mb-3">
                        <input class="input" id="dlg-gw-addr" type="text" name="custom_connection_gateway" placeholder="wss://1.2.3.4" autocomplete="off" bind:value=address />
                        <label for="dlg-gw-addr">{tr!("settings.gateway_address")}</label>
                    </div>
                    <div class="field mb-3">
                        <input class="input" id="dlg-gw-token" type="password" name="custom_connection_gateway_token" placeholder="123" autocomplete="new-password" bind:value=token />
                        <label for="dlg-gw-token">{tr!("settings.gateway_token")}</label>
                    </div>
                </Show>
            </form>
            <Show when=move || ctx.sockets.with(|s| !s.is_empty())>
                <section class="mb-3 mt-4">
                    <h5>{tr!("settings.active_connections")}</h5>
                    <ConnectionList />
                </section>
            </Show>
            <section class="mb-3 mt-4">
                <h5>{tr!("settings.language")}</h5>
                <LanguagePicker />
            </section>
            <section class="mb-3 mt-4">
                <h5>{tr!("settings.about")}</h5>
                <div class="row-wrap">
                    <a class="btn btn-secondary" href="https://github.com/SilentSpud/tabby-web" target="_blank" rel="noopener">
                        <Fa i=Icon::Github />
                        <span>"SilentSpud/tabby-web"</span>
                    </a>
                    <a class="btn btn-secondary" href="https://github.com/SilentSpud/tabby" target="_blank" rel="noopener">
                        <Fa i=Icon::Github />
                        <span>"SilentSpud/tabby"</span>
                    </a>
                </div>
            </section>
        </div>
        <footer class="dlg-footer">
            <div class="text-muted">{tr!("settings.account_id", id = user.id)}</div>
            <div class="grow"></div>
            <button class="btn btn-primary" on:click=apply>{tr!("settings.apply")}</button>
            <button class="btn btn-secondary" on:click=move |_| open.set(false)>{tr!("common.cancel")}</button>
        </footer>
    }
}

/// Every login with a Disconnect button; the last one has none, since the server refuses it anyway.
#[component]
fn LoginList(error: RwSignal<Option<String>>) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let only_one = move || ctx.links.with(|l| l.len() <= 1);
    let disconnect = move |id: i64| {
        spawn_local(async move {
            match api::disconnect_social(id).await {
                Ok(links) => {
                    // `github_username` follows the oldest GitHub link, as the server picks it
                    let github = links.iter().find(|l| l.provider == "github").map(|l| l.label.clone());
                    ctx.user.update(|u| {
                        if let Some(u) = u {
                            u.github_username = github;
                        }
                    });
                    ctx.links.set(links);
                }
                Err(e) => error.set(Some(api::error_text(&e))),
            }
        });
    };
    view! {
        <ul class="login-list">
            <For each=move || ctx.links.get() key=|l| l.id let:link>
                <li>
                    <Fa i=Icon::for_provider(link.provider.split('-').next().unwrap_or_default()) />
                    <span class="grow">
                        <span class="text-muted">{link.provider.clone()} " "</span>
                        <strong>{link.label.clone()}</strong>
                    </span>
                    <Show when=move || !only_one()>
                        <button class="btn btn-secondary btn-sm" on:click=move |_| disconnect(link.id)>{tr!("common.disconnect")}</button>
                    </Show>
                </li>
            </For>
        </ul>
    }
}

/// Stored in a cookie the server reads, then the page reloads: SSR and hydration must agree on the locale.
#[component]
fn LanguagePicker() -> impl IntoView {
    let current = crate::i18n::current();
    view! {
        <select
            class="input"
            aria-label=tr!("settings.language")
            on:change:target=move |ev| browser::set_language(&ev.target().value())
        >
            {crate::i18n::LANGUAGES
                .iter()
                .map(|(code, name)| view! { <option value=*code selected=*code == current>{*name}</option> })
                .collect_view()}
        </select>
    }
}
