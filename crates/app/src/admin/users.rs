//! Users: search, list, and one user's detail with flags, links, configs, roles and token actions.
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;

use super::{AdminMe, Pager, TypedConfirm, short_time, yes_no};
use crate::api::{self, admin, types::*};
use crate::logic;
use crate::ui::{ErrorLine, Fa, Icon};

#[component]
pub fn Users() -> impl IntoView {
    let q = RwSignal::new(String::new());
    let page = RwSignal::new(1u32);
    let list = Resource::new(move || (q.get(), page.get()), |(q, p)| admin::users(q, p));
    view! {
        <header class="adm-header">
            <h3>{tr!("admin.nav.users")}</h3>
            <div class="field adm-search">
                <input class="input" id="adm-q" type="search" placeholder=" " bind:value=q on:input=move |_| page.set(1) />
                <label for="adm-q">{tr!("admin.users.search")}</label>
            </div>
        </header>
        <Transition>
            {move || Suspend::new(async move {
                match list.await {
                    Ok(p) => {
                        let (pages, total) = (p.pages, p.total);
                        view! {
                            <table class="adm-table">
                                <thead>
                                    <tr>
                                        <th>{tr!("admin.col.id")}</th><th>{tr!("admin.col.username")}</th><th>{tr!("admin.col.email")}</th>
                                        <th>{tr!("admin.col.active")}</th><th>{tr!("admin.col.staff")}</th><th>{tr!("admin.col.configs")}</th>
                                        <th>{tr!("admin.col.joined")}</th><th>{tr!("admin.col.last_login")}</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {p.items.into_iter().map(|u| view! {
                                        <tr>
                                            <td class="mono">{u.id}</td>
                                            <td><a href=format!("/admin/users/{}", u.id)>{u.username}</a></td>
                                            <td>{u.email}</td>
                                            <td>{yes_no(u.is_active)}</td>
                                            <td>{if u.is_superuser { tr!("admin.users.super") } else { yes_no(u.is_staff) }}</td>
                                            <td class="mono">{u.config_count}</td>
                                            <td class="mono">{short_time(&u.date_joined)}</td>
                                            <td class="mono">{u.last_login.as_deref().map(short_time).unwrap_or_default()}</td>
                                        </tr>
                                    }).collect_view()}
                                </tbody>
                            </table>
                            <Pager page pages=Signal::stored(pages) total=Signal::stored(total) />
                        }.into_any()
                    }
                    Err(e) => view! { <p class="text-danger">{api::error_text(&e)}</p> }.into_any(),
                }
            })}
        </Transition>
    }
}

#[component]
pub fn UserDetail() -> impl IntoView {
    let params = use_params_map();
    let id = move || params.read().get("id").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    let refresh = RwSignal::new(0u32);
    let detail = Resource::new(move || (id(), refresh.get()), |(id, _)| admin::user_detail(id));
    view! {
        <Transition>
            {move || Suspend::new(async move {
                match detail.await {
                    Ok(d) => view! { <Detail d refresh /> }.into_any(),
                    Err(e) => view! { <p class="text-danger">{api::error_text(&e)}</p> }.into_any(),
                }
            })}
        </Transition>
    }
}

#[component]
fn Detail(d: AdminUserDetail, refresh: RwSignal<u32>) -> impl IntoView {
    let me = expect_context::<AdminMe>().0;
    let id = d.user.id;
    let error = RwSignal::new(None::<String>);
    let new_token = RwSignal::new(None::<String>);
    let delete_open = RwSignal::new(false);
    let deleted = RwSignal::new(false);
    let username = d.user.username.clone();

    let run = move |fut: std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), ServerFnError>>>>| {
        spawn_local(async move {
            match fut.await {
                Ok(()) => {
                    error.set(None);
                    refresh.update(|n| *n += 1);
                }
                Err(e) => error.set(Some(api::error_text(&e))),
            }
        });
    };
    let flag =
        move |patch: AdminUserPatch| run(Box::pin(async move { admin::update_user(id, patch).await.map(|_| ()) }));
    let toggles = [
        (
            tr!("admin.users.flag_active"),
            d.user.is_active,
            false,
            AdminUserPatch { is_active: Some(!d.user.is_active), ..Default::default() },
        ),
        (
            tr!("admin.users.flag_staff"),
            d.user.is_staff,
            true,
            AdminUserPatch { is_staff: Some(!d.user.is_staff), ..Default::default() },
        ),
        (
            tr!("admin.users.flag_superuser"),
            d.user.is_superuser,
            true,
            AdminUserPatch { is_superuser: Some(!d.user.is_superuser), ..Default::default() },
        ),
        (
            tr!("admin.users.flag_force_pro"),
            d.user.force_pro,
            false,
            AdminUserPatch { force_pro: Some(!d.user.force_pro), ..Default::default() },
        ),
    ];

    view! {
        <header class="adm-header">
            <a class="btn btn-link" href="/admin/users" title=tr!("admin.users.all")><Fa i=Icon::Back /></a>
            <h3>{d.user.username.clone()}</h3>
            <span class="text-muted mono">"#" {id} " · " {d.user.email.clone()}</span>
        </header>
        <ErrorLine message=error />
        <Show when=move || deleted.get()>
            <leptos_router::components::Redirect path="/admin/users" />
        </Show>
        <div class="adm-grid">
            <section class="adm-card">
                <h5>{tr!("admin.users.flags")}</h5>
                {toggles.into_iter().map(|(label, on, needs_super, patch)| {
                    let disabled = needs_super && !me.is_superuser;
                    view! {
                        <label class="switch" title=disabled.then(|| tr!("admin.users.needs_superuser"))>
                            <input type="checkbox" prop:checked=on disabled=disabled on:change=move |_| flag(patch.clone()) />
                            <span>{label}</span>
                        </label>
                    }
                }).collect_view()}
            </section>
            <section class="adm-card">
                <h5>{tr!("admin.users.connection_limit")}</h5>
                <p class="mono">{logic::limit_text(d.connection_limit)}</p>
                <table class="adm-table">
                    <tbody>
                        {d.roles.iter().map(|r| view! {
                            <tr><td>{r.name.clone()}</td><td class="mono">{logic::limit_text(r.max_connections)}</td><td class="text-muted">{r.source.clone()}</td></tr>
                        }).collect_view()}
                    </tbody>
                </table>
            </section>
            <section class="adm-card">
                <h5>{tr!("admin.users.sync_token")}</h5>
                <p class="text-muted">{tr!("admin.users.regenerate_help")}</p>
                <button class="btn btn-warning btn-sm" on:click=move |_| spawn_local(async move {
                    match admin::regenerate_token(id).await {
                        Ok(t) => new_token.set(Some(t)),
                        Err(e) => error.set(Some(api::error_text(&e))),
                    }
                })>
                    <Fa i=Icon::Rotate /><span>{tr!("admin.users.regenerate")}</span>
                </button>
                <Show when=move || new_token.with(Option::is_some)>
                    <p class="mono adm-token">{move || new_token.get().unwrap_or_default()}</p>
                </Show>
                <h5 class="mt-4">{tr!("admin.users.custom_gateway")}</h5>
                <p class="mono">{d.custom_connection_gateway.clone().unwrap_or_else(|| "–".into())}
                    {d.has_gateway_token.then(|| tr!("admin.users.with_token"))}</p>
                <Show when={let has = d.custom_connection_gateway.is_some(); move || has}>
                    <button class="btn btn-semi btn-sm" on:click=move |_| flag(AdminUserPatch { custom_connection_gateway: Some(None), ..Default::default() })>
                        {tr!("admin.users.clear_gateway")}
                    </button>
                </Show>
            </section>
            <section class="adm-card">
                <h5>{tr!("settings.logins")}</h5>
                <table class="adm-table">
                    <thead><tr><th>{tr!("admin.col.provider")}</th><th>{tr!("admin.col.uid")}</th><th>{tr!("admin.col.groups_read")}</th><th></th></tr></thead>
                    <tbody>
                        {d.social.iter().map(|s| {
                            let sid = s.id;
                            view! {
                                <tr>
                                    <td>{s.provider.clone()}</td>
                                    <td class="mono">{s.uid.clone()}</td>
                                    <td class="mono">{s.groups_refreshed_at.as_deref().map(short_time).unwrap_or_else(|| "–".into())}</td>
                                    <td><button class="btn btn-link btn-sm" title=tr!("common.disconnect") on:click=move |_| run(Box::pin(admin::delete_social(id, sid)))><Fa i=Icon::Close /></button></td>
                                </tr>
                            }
                        }).collect_view()}
                    </tbody>
                </table>
            </section>
            <section class="adm-card adm-wide">
                <h5>{tr!("admin.users.configs")}</h5>
                <table class="adm-table">
                    <thead><tr><th>{tr!("admin.col.id")}</th><th>{tr!("admin.col.name")}</th><th>{tr!("admin.col.size")}</th><th>{tr!("admin.col.version")}</th><th>{tr!("admin.col.modified")}</th><th></th></tr></thead>
                    <tbody>
                        {d.configs.iter().map(|c| {
                            let cid = c.id;
                            view! {
                                <tr>
                                    <td class="mono">{c.id}</td>
                                    <td>{c.name.clone()}</td>
                                    <td class="mono">{format!("{} B", c.size)}</td>
                                    <td class="mono">{c.last_used_with_version.clone().unwrap_or_default()}</td>
                                    <td class="mono">{short_time(&c.modified_at)}</td>
                                    <td><button class="btn btn-link btn-sm" title=tr!("admin.users.delete_config") on:click=move |_| run(Box::pin(admin::delete_config(cid)))><Fa i=Icon::Trash /></button></td>
                                </tr>
                            }
                        }).collect_view()}
                    </tbody>
                </table>
            </section>
            <section class="adm-card adm-danger">
                <h5>{tr!("admin.users.delete")}</h5>
                <p class="text-muted">{tr!("admin.users.delete_help")}</p>
                <button class="btn btn-danger btn-sm" on:click=move |_| delete_open.set(true)>
                    <Fa i=Icon::Trash /><span>{tr!("admin.users.delete")}</span>
                </button>
            </section>
        </div>
        <TypedConfirm
            open=delete_open
            word=Signal::stored(username.clone())
            message=Signal::stored(tr!("admin.users.delete_confirm", name = username))
            action=tr!("admin.users.delete")
            on_confirm=move || {
                let username = d.user.username.clone();
                spawn_local(async move {
                    match admin::delete_user(id, username).await {
                        Ok(()) => deleted.set(true),
                        Err(e) => error.set(Some(api::error_text(&e))),
                    }
                });
            }
        />
    }
}
