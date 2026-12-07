//! Shown when the bridge hits the connection limit: the limit, the roles that would raise it, and the open
//! connections (F13, plan §3.9).
use leptos::prelude::*;

use super::connections::ConnectionList;
use crate::browser;
use crate::logic;
use crate::state::AppCtx;
use crate::ui::{Dialog, DialogHeader, Fa, Icon};

/// sessionStorage: connect past the limit for the rest of this tab's life.
pub const SKIP_ACTIVE: &str = "upgrade-skip-active";
/// localStorage: "skip once" was used; it's offered only once per browser.
pub const SKIPPED: &str = "upgrade-modal-skipped";

/// The pending `onLimitReached` promise's resolve function.
#[derive(Clone, Copy)]
pub struct UpgradeAnswer(StoredValue<Option<js_sys_fn::Function>, LocalStorage>);

#[cfg(feature = "hydrate")]
mod js_sys_fn {
    pub use js_sys::Function;
}
#[cfg(not(feature = "hydrate"))]
mod js_sys_fn {
    pub type Function = ();
}

impl UpgradeAnswer {
    pub fn provide() -> Self {
        let a = UpgradeAnswer(StoredValue::new_local(None));
        provide_context(a);
        a
    }

    pub fn set(&self, f: js_sys_fn::Function) {
        self.0.set_value(Some(f));
    }

    /// Resolves the pending promise, once.
    pub fn answer(&self, skip: bool) {
        let pending = self.0.try_update_value(Option::take).flatten();
        #[cfg(feature = "hydrate")]
        if let Some(f) = pending {
            let _ = f.call1(
                &wasm_bindgen::JsValue::NULL,
                &wasm_bindgen::JsValue::from_bool(skip),
            );
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = (pending, skip);
    }
}

#[component]
pub fn UpgradeDialog(open: RwSignal<bool>) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    // Closing the dialog any other way means "don't connect"
    Effect::new(move |_| {
        if !open.get()
            && let Some(a) = use_context::<UpgradeAnswer>()
        {
            a.answer(false);
        }
    });
    let skip = move |_| {
        browser::set_flag(false, SKIPPED);
        browser::set_flag(true, SKIP_ACTIVE);
        if let Some(a) = use_context::<UpgradeAnswer>() {
            a.answer(true);
        }
        open.set(false);
    };
    let offers = move || {
        ctx.offers
            .with_value(|o| logic::raising_offers(ctx.limit.get(), o))
    };
    let github_link = move || {
        ctx.github_login
            && ctx
                .user
                .with(|u| u.as_ref().is_some_and(|u| u.github_username.is_none()))
    };

    view! {
        <Dialog open class="dlg-upgrade">
            <DialogHeader>
                <h3>"Connection limit reached"</h3>
            </DialogHeader>
            <div class="dlg-body">
                <p>"You can have " <strong>{move || logic::limit_text(ctx.limit.get())}</strong> " open at the same time."</p>
                <Show when=move || !offers().is_empty()>
                    <h5>"Get more"</h5>
                    <div class="list mb-3">
                        <For each=offers key=|o| o.name.clone() let:o>
                            <div class="list-row">
                                <Fa i=Icon::Heart class="text-danger" />
                                <div class="grow">
                                    <div>
                                        <strong>{o.name.clone()}</strong>
                                        <span class="text-muted">" · " {logic::limit_text(o.max_connections)}</span>
                                    </div>
                                    <div>{o.upgrade_text.clone()}</div>
                                </div>
                                {o.upgrade_url.clone().map(|url| view! {
                                    <a class="btn btn-primary btn-sm" href=url target="_blank" rel="noopener">"Open"</a>
                                })}
                            </div>
                        </For>
                    </div>
                    <Show when=github_link>
                        <a class="btn btn-info mb-3" href="/api/1/auth/social/login/github" rel="external">
                            <Fa i=Icon::Github />
                            <span>"Connect your GitHub account to link a sponsorship"</span>
                        </a>
                    </Show>
                </Show>
                // Read only when the dialog opens: storage isn't there during SSR
                <Show when=move || open.get() && !browser::flag(false, SKIPPED)>
                    <button class="btn btn-warning w-100 mb-3" on:click=skip>
                        <Fa i=Icon::Gift />
                        <span>"Skip - just this one time"</span>
                    </button>
                </Show>
                <p>"You can also close an open connection below to free up a slot."</p>
                <ConnectionList />
            </div>
            <footer class="dlg-footer">
                <div class="grow"></div>
                <button class="btn btn-secondary" on:click=move |_| open.set(false)>"Close"</button>
            </footer>
        </Dialog>
    }
}
