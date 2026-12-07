//! Tabby versions: list, install (a background job, polled), remove.
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::{TypedConfirm, short_time};
use crate::api::{self, admin, types::*};
use crate::ui::{ErrorLine, Fa, Icon};

#[component]
pub fn Versions() -> impl IntoView {
    let refresh = RwSignal::new(0u32);
    let list = Resource::new(move || refresh.get(), |_| admin::versions());
    let error = RwSignal::new(None::<String>);
    let wanted = RwSignal::new(String::new());
    let job = RwSignal::new(None::<Job>);
    let removing = RwSignal::new(String::new());
    let remove_open = RwSignal::new(false);

    let install = move |_| {
        spawn_local(async move {
            match admin::install_version(wanted.get_untracked()).await {
                Ok(j) => {
                    job.set(Some(j));
                    poll(job, error, refresh);
                }
                Err(e) => error.set(Some(api::error_text(&e))),
            }
        });
    };
    view! {
        <header class="adm-header"><h3>"Versions"</h3></header>
        <ErrorLine message=error />
        <section class="adm-card adm-form">
            <h5>"Install a version"</h5>
            <div class="row">
                <input class="input mono grow" type="text" placeholder="1.0.200" aria-label="Version" bind:value=wanted />
                <button class="btn btn-primary btn-sm" disabled=move || job.with(|j| j.as_ref().is_some_and(|j| j.state == JobState::Running)) on:click=install>
                    <Fa i=Icon::Plus /><span>"Install"</span>
                </button>
            </div>
            {move || job.get().map(|j| view! {
                <div class="adm-job">
                    <div class="adm-progress"><div class="adm-progress-bar" style=format!("width: {}%", j.progress)></div></div>
                    <span class="mono">{format!("{} · {:?} · {}", j.version, j.state, j.message)}</span>
                </div>
            })}
        </section>
        <Transition>
            {move || Suspend::new(async move {
                match list.await {
                    Ok(list) => view! {
                        <table class="adm-table mt-4">
                            <thead><tr><th>"version"</th><th>"plugins"</th><th>"size"</th><th>"installed"</th><th></th></tr></thead>
                            <tbody>
                                {list.into_iter().map(|v| {
                                    let name = v.version.clone();
                                    view! {
                                        <tr>
                                            <td class="mono">{v.version.clone()}</td>
                                            <td class="mono">{v.plugins}</td>
                                            <td class="mono">{v.size.map(|s| format!("{:.1} MB", s as f64 / 1e6)).unwrap_or_default()}</td>
                                            <td class="mono">{v.installed_at.as_deref().map(short_time).unwrap_or_default()}</td>
                                            <td>
                                                <button class="btn btn-link btn-sm" title="Remove" on:click=move |_| {
                                                    removing.set(name.clone());
                                                    remove_open.set(true);
                                                }>
                                                    <Fa i=Icon::Trash />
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
            open=remove_open
            word=removing
            message=Signal::derive(move || format!("Remove Tabby {} from this server? Configs that use it fall back to the newest version.", removing.get()))
            action="Remove version"
            on_confirm=move || spawn_local(async move {
                match admin::delete_version(removing.get_untracked()).await {
                    Ok(()) => refresh.update(|n| *n += 1),
                    Err(e) => error.set(Some(api::error_text(&e))),
                }
            })
        />
    }
}

/// Polls the job once a second until it ends, then reloads the list.
fn poll(job: RwSignal<Option<Job>>, error: RwSignal<Option<String>>, refresh: RwSignal<u32>) {
    let Some(id) = job.with_untracked(|j| j.as_ref().map(|j| j.id)) else {
        return;
    };
    set_timeout(
        move || {
            spawn_local(async move {
                match admin::job_status(id).await {
                    Ok(j) => {
                        let running = j.state == JobState::Running;
                        job.set(Some(j));
                        if running {
                            poll(job, error, refresh);
                        } else {
                            refresh.update(|n| *n += 1);
                        }
                    }
                    Err(e) => error.set(Some(api::error_text(&e))),
                }
            })
        },
        std::time::Duration::from_secs(1),
    );
}
