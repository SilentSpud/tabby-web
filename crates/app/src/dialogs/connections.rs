//! Open connections, fed by the bridge's `onSockets` (Angular's `ConnectionListComponent`).
use leptos::prelude::*;

use crate::bridge;
use crate::state::AppCtx;
use crate::ui::{Fa, Icon};

#[component]
pub fn ConnectionList() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    view! {
        <div class="list">
            <For each=move || ctx.sockets.get() key=|s| s.id let:socket>
                <div class="list-row">
                    <Fa i=Icon::Circle class="text-success" />
                    <div class="grow mono">
                        <div>{format!("{}:{}", socket.host, socket.port)}</div>
                        <div class="text-muted">"via " {socket.url.clone().unwrap_or_else(|| "custom gateway".into())}</div>
                    </div>
                    <button class="btn btn-link" title="Close connection" on:click=move |_| bridge::close_socket(socket.id)>
                        <Fa i=Icon::Close />
                    </button>
                </div>
            </For>
        </div>
    }
}
