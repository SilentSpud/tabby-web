//! Small browser-only helpers; no-ops on the server. Only call them from handlers and `Effect`s.

/// `POST /api/1/auth/logout` with the CSRF header the REST API wants, then back to `/`.
pub fn logout() {
    post_then_home("/api/1/auth/logout");
}

/// Ends every session of the user, this one included, then back to `/`.
pub fn logout_everywhere() {
    post_then_home("/api/1/auth/logout-everywhere");
}

fn post_then_home(_path: &'static str) {
    #[cfg(feature = "hydrate")]
    leptos::task::spawn_local(async move {
        let Some(w) = web_sys::window() else { return };
        let init = web_sys::RequestInit::new();
        init.set_method("POST");
        init.set_credentials(web_sys::RequestCredentials::SameOrigin);
        let headers = js_sys::Object::new();
        if let Some(t) = cookie("XSRF-TOKEN") {
            let _ = js_sys::Reflect::set(&headers, &"X-XSRF-TOKEN".into(), &t.into());
        }
        init.set_headers(&headers);
        if let Ok(req) = web_sys::Request::new_with_str_and_init(_path, &init) {
            let _ = wasm_bindgen_futures::JsFuture::from(w.fetch_with_request(&req)).await;
        }
        let _ = w.location().set_href("/");
    });
}

#[cfg(feature = "hydrate")]
fn cookie(name: &str) -> Option<String> {
    use wasm_bindgen::JsCast;
    let doc = web_sys::window()?.document()?.dyn_into::<web_sys::HtmlDocument>().ok()?;
    doc.cookie().ok()?.split(';').find_map(|kv| {
        let (k, v) = kv.trim().split_once('=')?;
        (k == name).then(|| v.to_owned())
    })
}

/// Remembers the picked UI language for a year and reloads, so the server renders the page in it.
pub fn set_language(code: &str) {
    #[cfg(feature = "hydrate")]
    {
        use wasm_bindgen::JsCast;
        let Some(code) = crate::i18n::supported(code) else { return };
        let Some(w) = web_sys::window() else { return };
        if let Some(doc) = w.document().and_then(|d| d.dyn_into::<web_sys::HtmlDocument>().ok()) {
            let _ = doc.set_cookie(&format!("{}={code}; Path=/; Max-Age=31536000; SameSite=Lax", crate::i18n::COOKIE));
        }
        let _ = w.location().reload();
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = code;
}

pub fn copy_to_clipboard(text: String) {
    #[cfg(feature = "hydrate")]
    if let Some(w) = web_sys::window() {
        let _ = w.navigator().clipboard().write_text(&text);
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = text;
}

#[cfg(feature = "hydrate")]
fn storage(session: bool) -> Option<web_sys::Storage> {
    let w = web_sys::window()?;
    if session { w.session_storage().ok()? } else { w.local_storage().ok()? }
}

/// Whether a storage key is set, as the old `window.localStorage['…']` checks did.
pub fn flag(session: bool, key: &str) -> bool {
    #[cfg(feature = "hydrate")]
    return storage(session).and_then(|s| s.get_item(key).ok().flatten()).is_some();
    #[cfg(not(feature = "hydrate"))]
    {
        let _ = (session, key);
        false
    }
}

pub fn set_flag(session: bool, key: &str) {
    #[cfg(feature = "hydrate")]
    if let Some(s) = storage(session) {
        let _ = s.set_item(key, "true");
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = (session, key);
}
