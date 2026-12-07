//! Roles: limits, rules (with a preview of who matches), manual grants (plan §3.9). Changes need a superuser.
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::{AdminMe, short_time};
use crate::api::{self, admin, types::*};
use crate::logic;
use crate::ui::{ErrorLine, Fa, Icon};

#[component]
pub fn Roles() -> impl IntoView {
    let refresh = RwSignal::new(0u32);
    let roles = Resource::new(move || refresh.get(), |_| admin::roles());
    let me = expect_context::<AdminMe>().0;
    view! {
        <header class="adm-header">
            <h3>"Roles"</h3>
            <span class="text-muted">"The most generous role a user has sets their connection limit."</span>
        </header>
        {(!me.is_superuser).then(|| view! { <p class="alert alert-warning"><Fa i=Icon::Warning /><span>"Read only: changing roles needs a superuser."</span></p> })}
        <Transition>
            {move || Suspend::new(async move {
                match roles.await {
                    Ok(list) => view! {
                        <div class="adm-grid">
                            {list.into_iter().map(|r| view! { <RoleCard role=r refresh /> }).collect_view()}
                            <RoleForm input=RoleInput::default() refresh title="New role" />
                        </div>
                    }.into_any(),
                    Err(e) => view! { <p class="text-danger">{api::error_text(&e)}</p> }.into_any(),
                }
            })}
        </Transition>
    }
}

#[component]
fn RoleCard(role: Role, refresh: RwSignal<u32>) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let id = role.id;
    let done = move |r: Result<(), ServerFnError>| match r {
        Ok(()) => refresh.update(|n| *n += 1),
        Err(e) => error.set(Some(api::error_text(&e))),
    };
    let kind = RwSignal::new("oidc_group".to_owned());
    let params = RwSignal::new(r#"{"provider": "oidc", "group": ""}"#.to_owned());
    let preview = RwSignal::new(None::<Vec<String>>);
    let grantee = RwSignal::new(String::new());
    let input = RoleInput {
        id: Some(role.id),
        name: role.name.clone(),
        description: role.description.clone(),
        max_connections: role.max_connections,
        upgrade_text: role.upgrade_text.clone(),
        upgrade_url: role.upgrade_url.clone(),
        is_default: role.is_default,
    };
    view! {
        <section class="adm-card">
            <h5>
                {role.name.clone()}
                {role.is_default.then(|| view! { <span class="badge">"default"</span> })}
                <small class="text-muted mono">" · " {logic::limit_text(role.max_connections)}</small>
            </h5>
            <ErrorLine message=error />
            <details>
                <summary>"Edit"</summary>
                <RoleForm input refresh title="" />
                {(!role.is_default).then(|| view! {
                    <button class="btn btn-danger btn-sm mt-2" on:click=move |_| spawn_local(async move { done(admin::delete_role(id).await) })>
                        <Fa i=Icon::Trash /><span>"Delete role"</span>
                    </button>
                })}
            </details>
            <h6 class="mt-3">"Rules"</h6>
            <div class="list">
                {role.rules.iter().map(|rule| {
                    let rid = rule.id;
                    view! {
                        <div class="list-row">
                            <span class="mono grow">{format!("{} {}", rule.kind, rule.params)}</span>
                            <button class="btn btn-link btn-sm" title="Remove rule" on:click=move |_| spawn_local(async move { done(admin::remove_rule(rid).await) })>
                                <Fa i=Icon::Close />
                            </button>
                        </div>
                    }
                }).collect_view()}
            </div>
            <div class="row mt-2">
                <select class="input" prop:value=move || kind.get() on:change:target=move |ev| kind.set(ev.target().value())>
                    <option value="oidc_group">"oidc_group"</option>
                    <option value="github_sponsor">"github_sponsor"</option>
                    <option value="staff">"staff"</option>
                    <option value="logged_in">"logged_in"</option>
                </select>
                <input class="input mono grow" type="text" aria-label="Rule parameters (JSON)" bind:value=params />
            </div>
            <div class="row mt-2">
                <button class="btn btn-semi btn-sm" on:click=move |_| spawn_local(async move {
                    match admin::preview_rule(kind.get_untracked(), params.get_untracked()).await {
                        Ok(names) => preview.set(Some(names)),
                        Err(e) => error.set(Some(api::error_text(&e))),
                    }
                })>"Preview"</button>
                <button class="btn btn-primary btn-sm" on:click=move |_| spawn_local(async move {
                    done(admin::add_rule(id, kind.get_untracked(), params.get_untracked()).await.map(|_| ()))
                })>"Add rule"</button>
            </div>
            <Show when=move || preview.with(Option::is_some)>
                <p class="text-muted mono">"Matches: " {move || preview.get().map(|p| if p.is_empty() { "nobody".into() } else { p.join(", ") })}</p>
            </Show>
            <h6 class="mt-3">"Manual grants"</h6>
            <div class="list">
                {role.grants.iter().map(|g| {
                    let uid = g.user_id;
                    view! {
                        <div class="list-row">
                            <span class="grow">{g.username.clone()}</span>
                            <span class="text-muted mono">{g.granted_by.clone().unwrap_or_default()} " " {short_time(&g.granted_at)}</span>
                            <button class="btn btn-link btn-sm" title="Revoke" on:click=move |_| spawn_local(async move { done(admin::revoke(id, uid).await) })>
                                <Fa i=Icon::Close />
                            </button>
                        </div>
                    }
                }).collect_view()}
            </div>
            <div class="row mt-2">
                <input class="input grow" type="text" placeholder="username" aria-label="Username to grant" bind:value=grantee />
                <button class="btn btn-semi btn-sm" on:click=move |_| spawn_local(async move {
                    done(admin::grant(id, grantee.get_untracked()).await.map(|_| ()))
                })>"Grant"</button>
            </div>
        </section>
    }
}

#[component]
fn RoleForm(input: RoleInput, refresh: RwSignal<u32>, title: &'static str) -> impl IntoView {
    let id = input.id;
    let name = RwSignal::new(input.name);
    let description = RwSignal::new(input.description);
    let limit = RwSignal::new(
        input
            .max_connections
            .map(|n| n.to_string())
            .unwrap_or_default(),
    );
    let text = RwSignal::new(input.upgrade_text);
    let url = RwSignal::new(input.upgrade_url.unwrap_or_default());
    let is_default = RwSignal::new(input.is_default);
    let error = RwSignal::new(None::<String>);
    let save = move |_| {
        let limit = limit.get_untracked();
        let max_connections = match limit.trim() {
            "" => None,
            n => match n.parse() {
                Ok(n) => Some(n),
                Err(_) => {
                    return error.set(Some(
                        "The limit is a whole number, or empty for unlimited.".into(),
                    ));
                }
            },
        };
        let input = RoleInput {
            id,
            name: name.get_untracked(),
            description: description.get_untracked(),
            max_connections,
            upgrade_text: text.get_untracked(),
            upgrade_url: Some(url.get_untracked()),
            is_default: is_default.get_untracked(),
        };
        spawn_local(async move {
            match admin::save_role(input).await {
                Ok(_) => refresh.update(|n| *n += 1),
                Err(e) => error.set(Some(api::error_text(&e))),
            }
        });
    };
    let field = |label: &'static str, sig: RwSignal<String>, ph: &'static str| {
        view! {
            <label class="adm-field">
                <span>{label}</span>
                <input class="input" type="text" placeholder=ph bind:value=sig />
            </label>
        }
    };
    view! {
        <div class=if title.is_empty() { "adm-form" } else { "adm-card adm-form" }>
            {(!title.is_empty()).then(|| view! { <h5>{title}</h5> })}
            <ErrorLine message=error />
            {field("Name", name, "")}
            {field("Description", description, "")}
            {field("Max connections", limit, "unlimited")}
            {field("Upgrade text", text, "Shown in the upgrade dialog")}
            {field("Upgrade link", url, "https://…")}
            <label class="switch"><input type="checkbox" bind:checked=is_default /><span>"Default role (applies to everyone)"</span></label>
            <button class="btn btn-primary btn-sm mt-2" on:click=save>"Save"</button>
        </div>
    }
}
