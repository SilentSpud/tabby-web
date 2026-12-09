//! `/login`: one button per configured provider, in the first HTML (Angular's `LoginComponent`).
use leptos::prelude::*;
use leptos_router::components::Redirect;

use crate::api::{self, types::Provider};
use crate::ui::{Fa, Icon};

#[component]
pub fn Login() -> impl IntoView {
    let state = Resource::new_blocking(|| (), |_| api::get_login_state());
    view! {
        <div class="login">
            <Suspense>
                {move || Suspend::new(async move {
                    match state.await {
                        // F15: nothing to do here once signed in
                        Ok((true, _)) => view! { <Redirect path="/" /> }.into_any(),
                        Ok((false, providers)) => view! { <Providers providers /> }.into_any(),
                        Err(e) => view! { <p class="text-muted">{api::error_text(&e)}</p> }.into_any(),
                    }
                })}
            </Suspense>
        </div>
    }
}

#[component]
fn Providers(providers: Vec<Provider>) -> impl IntoView {
    if providers.is_empty() {
        return view! {
            <div class="login-view login-none">
                <p>{tr!("login.no_providers")}</p>
                <p class="text-muted">{tr!("login.contact_admin")}</p>
            </div>
        }
        .into_any();
    }
    view! {
        <div class="login-view login-buttons">
            {providers
                .into_iter()
                .map(|p| {
                    view! {
                        <a class=format!("btn {}", p.cls) href=format!("/api/1/auth/social/login/{}", p.id) rel="external">
                            <Fa i=Icon::for_provider(&p.icon) />
                            <span>{tr!("login.log_in_with", name = p.name)}</span>
                        </a>
                    }
                })
                .collect_view()}
        </div>
    }
    .into_any()
}
