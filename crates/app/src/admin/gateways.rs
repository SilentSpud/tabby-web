//! Connection gateways: list, add, enable, probe, remove.
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::api::{self, admin, types::*};
use crate::ui::{ErrorLine, Fa, Icon};

#[component]
pub fn Gateways() -> impl IntoView {
    let refresh = RwSignal::new(0u32);
    let list = Resource::new(move || refresh.get(), |_| admin::gateways());
    let error = RwSignal::new(None::<String>);
    let probes = RwSignal::new(std::collections::BTreeMap::<i64, ProbeResult>::new());
    let host = RwSignal::new(String::new());
    let port = RwSignal::new("1234".to_owned());
    let admin_port = RwSignal::new("1235".to_owned());
    let done = move |r: Result<(), ServerFnError>| match r {
        Ok(()) => {
            error.set(None);
            refresh.update(|n| *n += 1);
        }
        Err(e) => error.set(Some(api::error_text(&e))),
    };
    let save = move |g: GatewayInput| spawn_local(async move { done(admin::save_gateway(g).await.map(|_| ())) });
    let add = move |_| {
        let (Ok(p), Ok(a)) = (port.get_untracked().trim().parse(), admin_port.get_untracked().trim().parse()) else {
            return error.set(Some(tr!("admin.gateways.ports_invalid")));
        };
        save(GatewayInput {
            id: None,
            host: host.get_untracked(),
            port: p,
            admin_port: a,
            enabled: true,
            secure: true,
        });
        host.set(String::new());
    };
    view! {
        <header class="adm-header"><h3>{tr!("admin.nav.gateways")}</h3></header>
        <ErrorLine message=error />
        <Transition>
            {move || Suspend::new(async move {
                match list.await {
                    Ok(list) => view! {
                        <table class="adm-table">
                            <thead><tr>
                                <th>{tr!("admin.col.id")}</th><th>{tr!("admin.col.host")}</th><th>{tr!("admin.col.port")}</th>
                                <th>{tr!("admin.col.admin_port")}</th><th>{tr!("admin.col.tls")}</th><th>{tr!("admin.col.enabled")}</th>
                                <th>{tr!("admin.col.probe")}</th><th></th>
                            </tr></thead>
                            <tbody>
                                {list.into_iter().map(|g| {
                                    let id = g.id;
                                    let toggle = GatewayInput { id: Some(g.id), host: g.host.clone(), port: g.port, admin_port: g.admin_port, enabled: !g.enabled, secure: g.secure };
                                    view! {
                                        <tr>
                                            <td class="mono">{g.id}</td>
                                            <td class="mono">{g.host.clone()}</td>
                                            <td class="mono">{g.port}</td>
                                            <td class="mono">{g.admin_port}</td>
                                            <td>{if g.secure { tr!("admin.yes") } else { tr!("admin.no") }}</td>
                                            <td>
                                                <label class="switch"><input type="checkbox" prop:checked=g.enabled on:change=move |_| save(toggle.clone()) /><span class="sr-only">{tr!("admin.gateways.enabled")}</span></label>
                                            </td>
                                            <td class="mono">
                                                <button class="btn btn-semi btn-sm" on:click=move |_| spawn_local(async move {
                                                    match admin::probe_gateway(id).await {
                                                        Ok(r) => probes.update(|p| { p.insert(id, r); }),
                                                        Err(e) => error.set(Some(api::error_text(&e))),
                                                    }
                                                })>
                                                    <Fa i=Icon::Plug /><span>{tr!("admin.gateways.probe")}</span>
                                                </button>
                                                {move || probes.with(|p| p.get(&id).cloned()).map(|r| view! {
                                                    <span class=if r.ok { "text-success" } else { "text-danger" }>{format!(" {} ({} ms)", r.message, r.millis)}</span>
                                                })}
                                            </td>
                                            <td>
                                                <button class="btn btn-link btn-sm" title=tr!("common.remove") on:click=move |_| spawn_local(async move { done(admin::delete_gateway(id).await) })>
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
        <section class="adm-card adm-form mt-4">
            <h5>{tr!("admin.gateways.add_title")}</h5>
            <div class="row">
                <label class="adm-field grow"><span>{tr!("admin.gateways.host")}</span><input class="input mono" type="text" placeholder="gw.example.com" bind:value=host /></label>
                <label class="adm-field"><span>{tr!("admin.gateways.port")}</span><input class="input mono" type="text" inputmode="numeric" bind:value=port /></label>
                <label class="adm-field"><span>{tr!("admin.gateways.admin_port")}</span><input class="input mono" type="text" inputmode="numeric" bind:value=admin_port /></label>
            </div>
            <button class="btn btn-primary btn-sm" on:click=add><Fa i=Icon::Plus /><span>{tr!("admin.gateways.add")}</span></button>
        </section>
    }
}
