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
            <h3>"Duplicates"</h3>
            <span class="text-muted">"Accounts with the same verified email, or the same name on one provider."</span>
        </header>
        <ErrorLine message=error />
        <Show when=move || result.with(Option::is_some)>
            {move || result.get().map(|(loser, r)| view! {
                <div class="alert alert-success">
                    <Fa i=Icon::Check />
                    <div>
                        <div>{format!("Merged {loser} into #{}: {} configs and {} logins moved.", r.survivor_id, r.moved_configs, r.moved_social)}</div>
                        <div>"Tell " {loser} " their old sync token stops working: " <span class="mono adm-token">{r.loser_token}</span></div>
                    </div>
                </div>
            })}
        </Show>
        <Transition>
            {move || Suspend::new(async move {
                match pairs.await {
                    Ok(list) if list.is_empty() => view! { <p class="text-muted">"No duplicates found."</p> }.into_any(),
                    Ok(list) => view! {
                        <table class="adm-table">
                            <thead><tr><th>"account a"</th><th>"account b"</th><th>"why"</th><th>"merge"</th></tr></thead>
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
                                                    {format!("keep {}", p.a.username)}
                                                </button>
                                                <button class="btn btn-semi btn-sm" on:click=move |_| pick(a2.clone(), b2.clone())>
                                                    {format!("keep {}", p.b.username)}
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
            message=Signal::derive(move || pending.get().map(|(l, s)| format!(
                "Move {}'s configs and logins to {}, then delete {}? The survivor keeps its own sync token.",
                l.username, s.username, l.username
            )).unwrap_or_default())
            action="Merge"
            on_confirm=merge
        />
    }
}

#[component]
fn UserCell(u: AdminUser) -> impl IntoView {
    view! {
        <a href=format!("/admin/users/{}", u.id)>{u.username}</a>
        <div class="text-muted mono">{format!("#{} · {} · {} configs · joined {}", u.id, u.email, u.config_count, short_time(&u.date_joined))}</div>
    }
}
