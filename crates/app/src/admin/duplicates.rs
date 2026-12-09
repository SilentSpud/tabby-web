//! Duplicate accounts and the merge action (plan §3.4 step 5).
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::{TypedConfirm, short_time};
use crate::api::{self, admin, types::*};
use crate::ui::{ErrorLine, Fa, Icon};

#[component]
pub fn Duplicates() -> impl IntoView {
    let refresh = RwSignal::new(0u32);
    let pairs = Resource::new(move || refresh.get(), |_| admin::duplicates());
    let error = RwSignal::new(None::<String>);
    let result = RwSignal::new(None::<(String, MergeResult)>);
    // (loser, survivor)
    let pending = RwSignal::new(None::<(AdminUser, AdminUser)>);
    let confirm_open = RwSignal::new(false);
    let merge = move || {
        let Some((loser, survivor)) = pending.get_untracked() else {
            return;
        };
        spawn_local(async move {
            match admin::merge(loser.id, survivor.id).await {
                Ok(r) => {
                    result.set(Some((loser.username, r)));
                    refresh.update(|n| *n += 1);
                }
                Err(e) => error.set(Some(api::error_text(&e))),
            }
        });
    };
    let pick = move |loser: AdminUser, survivor: AdminUser| {
        pending.set(Some((loser, survivor)));
        confirm_open.set(true);
    };
    view! {
        <header class="adm-header">
            <h3>{tr!("admin.nav.duplicates")}</h3>
            <span class="text-muted">{tr!("admin.duplicates.help")}</span>
        </header>
        <ErrorLine message=error />
        <Show when=move || result.with(Option::is_some)>
            {move || result.get().map(|(loser, r)| {
                let (tell_before, tell_after) =
                    crate::i18n::around(&tr!("admin.duplicates.tell", name = loser.clone()), "token");
                view! {
                    <div class="alert alert-success">
                        <Fa i=Icon::Check />
                        <div>
                            <div>{tr!("admin.duplicates.merged", name = loser, id = r.survivor_id, configs = r.moved_configs, logins = r.moved_social)}</div>
                            <div>{tell_before} <span class="mono adm-token">{r.loser_token}</span> {tell_after}</div>
                        </div>
                    </div>
                }
            })}
        </Show>
        <Transition>
            {move || Suspend::new(async move {
                match pairs.await {
                    Ok(list) if list.is_empty() => view! { <p class="text-muted">{tr!("admin.duplicates.none")}</p> }.into_any(),
                    Ok(list) => view! {
                        <table class="adm-table">
                            <thead><tr><th>{tr!("admin.duplicates.account_a")}</th><th>{tr!("admin.duplicates.account_b")}</th><th>{tr!("admin.duplicates.why")}</th><th>{tr!("admin.duplicates.merge_col")}</th></tr></thead>
                            <tbody>
                                {list.into_iter().map(|p| {
                                    let (a1, b1, a2, b2) = (p.a.clone(), p.b.clone(), p.a.clone(), p.b.clone());
                                    view! {
                                        <tr>
                                            <td><UserCell u=p.a.clone() /></td>
                                            <td><UserCell u=p.b.clone() /></td>
                                            <td class="text-muted">{p.reason}</td>
                                            <td class="adm-actions">
                                                <button class="btn btn-semi btn-sm" on:click=move |_| pick(b1.clone(), a1.clone())>
                                                    {tr!("admin.duplicates.keep", name = p.a.username)}
                                                </button>
                                                <button class="btn btn-semi btn-sm" on:click=move |_| pick(a2.clone(), b2.clone())>
                                                    {tr!("admin.duplicates.keep", name = p.b.username)}
                                                </button>
                                            </td>
                                        </tr>
                                    }
                                }).collect_view()}
                            </tbody>
                        </table>
                    }.into_any(),
                    Err(e) => view! { <p class="text-danger">{api::error_text(&e)}</p> }.into_any(),
                }
            })}
        </Transition>
        <TypedConfirm
            open=confirm_open
            word=Signal::derive(move || pending.get().map(|(l, _)| l.username).unwrap_or_default())
            message=Signal::derive(move || pending.get().map(|(l, s)| tr!(
                "admin.duplicates.confirm", loser = l.username, survivor = s.username
            )).unwrap_or_default())
            action=tr!("admin.duplicates.merge")
            on_confirm=merge
        />
    }
}

#[component]
fn UserCell(u: AdminUser) -> impl IntoView {
    view! {
        <a href=format!("/admin/users/{}", u.id)>{u.username}</a>
        <div class="text-muted mono">{tr!("admin.duplicates.user", id = u.id, email = u.email, configs = u.config_count, joined = short_time(&u.date_joined))}</div>
    }
}
