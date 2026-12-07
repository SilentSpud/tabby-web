//! The few widgets the views share: an icon, a modal on `<dialog>`, a menu on `popover`.
pub mod icons;

use leptos::prelude::*;

pub use icons::Icon;

/// A Font Awesome icon as inline SVG, one em high.
#[component]
pub fn Fa(i: Icon, #[prop(optional)] class: &'static str) -> impl IntoView {
    let (w, h, d) = i.data();
    view! {
        <svg class=format!("fa {class}") viewBox=format!("0 0 {w} {h}") aria-hidden="true" focusable="false">
            <path fill="currentColor" d=d></path>
        </svg>
    }
}

/// A modal on the native `<dialog>`: Esc and a backdrop click close it. The body only exists while open, so each
/// opening starts from fresh state.
#[component]
pub fn Dialog(open: RwSignal<bool>, #[prop(optional)] class: &'static str, children: ChildrenFn) -> impl IntoView {
    let node = NodeRef::<leptos::html::Dialog>::new();
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        let want = open.get();
        if let Some(d) = node.get() {
            if want && !d.open() {
                let _ = d.show_modal();
            } else if !want && d.open() {
                d.close();
            }
        }
    });
    let backdrop = move |ev: leptos::ev::MouseEvent| {
        // The box fills the dialog, so a click whose target is the dialog itself landed on the backdrop
        #[cfg(feature = "hydrate")]
        {
            use leptos::wasm_bindgen::JsCast;
            let on_self = ev.target().zip(node.get()).is_some_and(|(t, d)| t.unchecked_ref::<web_sys::Element>() == d.unchecked_ref::<web_sys::Element>());
            if on_self {
                open.set(false);
            }
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = ev;
    };
    view! {
        <dialog node_ref=node class=format!("dlg {class}") on:close=move |_| open.set(false) on:click=backdrop>
            <Show when=move || open.get()>
                <div class="dlg-box">{children()}</div>
            </Show>
        </dialog>
    }
}

/// The header of a dialog, with its title.
#[component]
pub fn DialogHeader(children: Children) -> impl IntoView {
    view! { <header class="dlg-header">{children()}</header> }
}

/// A dropdown on the `popover` attribute: no script needed to open, close or dismiss it.
#[component]
pub fn Menu(id: &'static str, #[prop(into)] label: Signal<String>, children: Children) -> impl IntoView {
    view! {
        <button class="btn btn-semi menu-toggle" popovertarget=id style=format!("anchor-name: --{id}")>
            <span>{move || label.get()}</span>
            <Fa i=Icon::ChevronDown class="fa-sm" />
        </button>
        <div class="menu" id=id popover="auto" role="menu" style=format!("position-anchor: --{id}")>
            {children()}
        </div>
    }
}

/// A menu item that closes its menu when picked.
#[component]
pub fn MenuItem(
    menu: &'static str,
    #[prop(into)] active: Signal<bool>,
    on_pick: impl Fn() + 'static,
    children: Children,
) -> impl IntoView {
    view! {
        <button
            class="menu-item"
            class:active=move || active.get()
            role="menuitem"
            popovertarget=menu
            popovertargetaction="hide"
            on:click=move |_| on_pick()
        >
            {children()}
        </button>
    }
}

/// An inline error line for a failed call.
#[component]
pub fn ErrorLine(#[prop(into)] message: Signal<Option<String>>) -> impl IntoView {
    view! {
        <Show when=move || message.get().is_some()>
            <div class="alert alert-danger" role="alert">
                <Fa i=Icon::Warning />
                <div>{move || message.get().unwrap_or_default()}</div>
            </div>
        </Show>
    }
}
