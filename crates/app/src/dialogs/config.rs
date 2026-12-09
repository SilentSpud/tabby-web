//! Config file dialog: active config, version menu, other configs, new config (Angular's `ConfigModalComponent`).
use leptos::prelude::*;

use crate::state::AppCtx;
use crate::ui::{Dialog, DialogHeader, Fa, Icon, Menu, MenuItem};

#[component]
pub fn ConfigDialog(open: RwSignal<bool>) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    // F3: confirmation inside the dialog; Cancel changes nothing
    let confirming = RwSignal::new(false);
    let close = move || {
        confirming.set(false);
        open.set(false);
    };
    let active_name = move || ctx.active_config().map(|c| c.name).unwrap_or_default();
    let version_label = Signal::derive(move || ctx.version.get().map(|v| v.version).unwrap_or_default());
    let others = move || {
        let active = ctx.active.get();
        ctx.configs.get().into_iter().filter(|c| Some(c.id) != active).collect::<Vec<_>>()
    };

    view! {
        <Dialog open class="dlg-config">
            <DialogHeader>
                <h5>{tr!("config.title")}</h5>
            </DialogHeader>
            <div class="dlg-body">
                <Show when=move || ctx.active.get().is_some()>
                    <div class="dlg-config-header">
                        <div class="row py-2">
                            <div class="grow">
                                <label class="label">{tr!("config.active")}</label>
                                <div class="dlg-config-title">
                                    <Fa i=Icon::File />
                                    <span>{active_name}</span>
                                </div>
                            </div>
                            <button class="btn btn-semi" title=tr!("config.duplicate") on:click=move |_| ctx.duplicate()>
                                <Fa i=Icon::Copy />
                            </button>
                            <button class="btn btn-semi" title=tr!("common.delete") on:click=move |_| confirming.set(true)>
                                <Fa i=Icon::Trash />
                            </button>
                        </div>
                        <Show when=move || confirming.get()>
                            <div class="alert alert-danger dlg-confirm" role="alertdialog">
                                <div class="grow">{crate::i18n::before(&tr!("config.delete_confirm"), "name")} <strong>{active_name}</strong> {crate::i18n::after(&tr!("config.delete_confirm"), "name")}</div>
                                <button
                                    class="btn btn-danger btn-sm"
                                    on:click=move |_| {
                                        if let Some(id) = ctx.active.get_untracked() {
                                            ctx.delete(id);
                                        }
                                        close();
                                    }
                                >
                                    {tr!("common.delete")}
                                </button>
                                <button class="btn btn-secondary btn-sm" on:click=move |_| confirming.set(false)>
                                    {tr!("common.cancel")}
                                </button>
                            </div>
                        </Show>
                        <Show when=move || ctx.version.with(Option::is_some)>
                            <div class="row py-2">
                                <div class="grow">{tr!("config.app_version")}</div>
                                <Menu id="dlg-version-menu" label=version_label>
                                    <For each=move || ctx.versions.get() key=|v| v.version.clone() let:v>
                                        {
                                            let name = v.version.clone();
                                            let active = Signal::derive({
                                                let name = name.clone();
                                                move || ctx.version.with(|cur| cur.as_ref().is_some_and(|c| c.version == name))
                                            });
                                            view! {
                                                <MenuItem
                                                    menu="dlg-version-menu"
                                                    active
                                                    on_pick=move || {
                                                        ctx.select_version(v.clone());
                                                        close();
                                                    }
                                                >
                                                    {name}
                                                </MenuItem>
                                            }
                                        }
                                    </For>
                                </Menu>
                            </div>
                        </Show>
                    </div>
                </Show>
                <Show when=move || !others().is_empty()>
                    <div class="pt-3">
                        <h5>{tr!("config.others")}</h5>
                        <div class="list">
                            <For each=others key=|c| (c.id, c.name.clone()) let:c>
                                <button
                                    class="list-row list-action"
                                    on:click=move |_| {
                                        ctx.select(c.id);
                                        close();
                                    }
                                >
                                    <Fa i=Icon::File />
                                    <span>{c.name.clone()}</span>
                                </button>
                            </For>
                        </div>
                    </div>
                </Show>
                <div class="py-3">
                    <button
                        class="btn btn-semi w-100"
                        on:click=move |_| {
                            ctx.create();
                            close();
                        }
                    >
                        <Fa i=Icon::Plus />
                        <span>{tr!("config.new")}</span>
                    </button>
                </div>
            </div>
        </Dialog>
    }
}
