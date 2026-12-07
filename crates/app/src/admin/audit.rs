//! The audit log: every admin change from the web zone and the CLI.
use leptos::prelude::*;

use super::{Pager, short_time};
use crate::api::{self, admin};

#[component]
pub fn Audit() -> impl IntoView {
    let actor = RwSignal::new(String::new());
    let action = RwSignal::new(String::new());
    let page = RwSignal::new(1u32);
    let list = Resource::new(
        move || (actor.get(), action.get(), page.get()),
        |(a, b, p)| admin::audit(a, b, p),
    );
    view! {
        <header class="adm-header">
            <h3>"Audit"</h3>
            <div class="row">
                <input class="input" type="search" placeholder="actor" aria-label="Actor" bind:value=actor on:input=move |_| page.set(1) />
                <input class="input" type="search" placeholder="action" aria-label="Action" bind:value=action on:input=move |_| page.set(1) />
            </div>
        </header>
        <Transition>
            {move || Suspend::new(async move {
                match list.await {
                    Ok(p) => {
                        let (pages, total) = (p.pages, p.total);
                        view! {
                            <table class="adm-table">
                                <thead><tr><th>"at"</th><th>"actor"</th><th>"via"</th><th>"action"</th><th>"target"</th><th>"detail"</th></tr></thead>
                                <tbody>
                                    {p.items.into_iter().map(|e| view! {
                                        <tr>
                                            <td class="mono">{short_time(&e.at)}</td>
                                            <td>{e.actor.unwrap_or_else(|| "–".into())}</td>
                                            <td class="mono">{e.actor_kind}</td>
                                            <td class="mono">{e.action}</td>
                                            <td class="mono">{format!("{} {}", e.target_type, e.target_id)}</td>
                                            <td class="mono text-muted">{e.detail.to_string()}</td>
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
