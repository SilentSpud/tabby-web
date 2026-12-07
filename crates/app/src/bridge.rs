//! The Rust side of `window.tabbyBridge` (bridge/README.md, plan §4.4). Browser only: on the server every call
//! is a no-op, and nothing here may run while rendering.
use serde::Deserialize;

/// `SocketInfo` from the bridge.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SocketInfo {
    pub id: u32,
    pub host: String,
    pub port: u16,
    pub url: Option<String>,
}

/// `LoadOptions` without the iframe, which `load` takes separately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Load {
    pub config_id: i64,
    pub temporary: bool,
    pub version: String,
    pub plugins: Vec<String>,
    pub gateway: Option<(String, String)>,
    pub connection_limit: Option<u32>,
}

pub const DIST_URL: &str = "/app-dist";

#[cfg(feature = "hydrate")]
mod imp {
    use js_sys::{Array, Function, Object, Promise, Reflect};
    use wasm_bindgen::prelude::*;

    use super::{Load, SocketInfo};

    #[wasm_bindgen]
    extern "C" {
        /// The page API from `bridge/src/bridge.ts`; `types/bridge.d.ts` is the reference.
        pub type TabbyBridge;

        #[wasm_bindgen(method)]
        fn load(this: &TabbyBridge, options: &Object) -> Promise;
        #[wasm_bindgen(method)]
        fn unload(this: &TabbyBridge) -> Promise;
        #[wasm_bindgen(method)]
        fn flush(this: &TabbyBridge) -> Promise;
        #[wasm_bindgen(method, js_name = closeSocket)]
        fn close_socket(this: &TabbyBridge, id: u32);
        #[wasm_bindgen(method, js_name = copyTemporaryConfig)]
        fn copy_temporary_config(this: &TabbyBridge, from: f64, to: f64);
        #[wasm_bindgen(method, js_name = onSockets)]
        fn on_sockets(this: &TabbyBridge, f: &JsValue);
        #[wasm_bindgen(method, js_name = onLimitReached)]
        fn on_limit_reached(this: &TabbyBridge, f: &JsValue);
        #[wasm_bindgen(method, js_name = onSaveFailed)]
        fn on_save_failed(this: &TabbyBridge, f: &JsValue);
    }

    fn get() -> Option<TabbyBridge> {
        let w = web_sys::window()?;
        let b = Reflect::get(&w, &JsValue::from_str("tabbyBridge")).ok()?;
        (!b.is_undefined() && !b.is_null()).then(|| b.unchecked_into())
    }

    /// Runs `f` once `bridge.js` (a module script, so it may evaluate after hydration) has set the global.
    pub fn when_ready(f: impl FnOnce(TabbyBridge) + 'static) {
        fn attempt(f: Box<dyn FnOnce(TabbyBridge)>, left: u32) {
            match get() {
                Some(b) => f(b),
                None if left > 0 => leptos::prelude::set_timeout(
                    move || attempt(f, left - 1),
                    std::time::Duration::from_millis(50),
                ),
                None => leptos::logging::warn!(
                    "window.tabbyBridge never appeared; is /bridge/bridge.js served?"
                ),
            }
        }
        attempt(Box::new(f), 200)
    }

    fn set(o: &Object, k: &str, v: impl Into<JsValue>) {
        let _ = Reflect::set(o, &JsValue::from_str(k), &v.into());
    }

    pub fn load(iframe: web_sys::HtmlIFrameElement, args: Load) {
        when_ready(move |b| {
            let o = Object::new();
            set(&o, "iframe", iframe);
            set(&o, "configId", args.config_id as f64);
            set(&o, "temporary", args.temporary);
            set(&o, "version", args.version.as_str());
            set(
                &o,
                "plugins",
                args.plugins
                    .iter()
                    .map(|p| JsValue::from_str(p))
                    .collect::<Array>(),
            );
            set(&o, "distUrl", super::DIST_URL);
            let gateway = match &args.gateway {
                Some((url, token)) => {
                    let g = Object::new();
                    set(&g, "url", url.as_str());
                    set(&g, "authToken", token.as_str());
                    g.into()
                }
                None => JsValue::NULL,
            };
            set(&o, "gateway", gateway);
            set(
                &o,
                "connectionLimit",
                args.connection_limit
                    .map(|n| JsValue::from(n as f64))
                    .unwrap_or(JsValue::NULL),
            );
            let _ = b.load(&o);
        });
    }

    pub fn unload() {
        when_ready(|b| {
            let _ = b.unload();
        });
    }

    /// Resolves once every debounced save has settled; at once when the bridge isn't there.
    pub async fn flush() {
        if let Some(b) = get() {
            let _ = wasm_bindgen_futures::JsFuture::from(b.flush()).await;
        }
    }

    pub fn close_socket(id: u32) {
        if let Some(b) = get() {
            b.close_socket(id);
        }
    }

    pub fn copy_temporary_config(from: i64, to: i64) {
        if let Some(b) = get() {
            b.copy_temporary_config(from as f64, to as f64);
        }
    }

    /// Registers the callbacks once; closures live for the page's lifetime.
    pub fn register(
        sockets: impl Fn(Vec<SocketInfo>) + 'static,
        limit: impl Fn() -> Promise + 'static,
        save_failed: impl Fn(String) + 'static,
    ) {
        when_ready(move |b| {
            let s = Closure::<dyn Fn(JsValue)>::new(move |list: JsValue| {
                sockets(serde_wasm_list(&list));
            });
            b.on_sockets(s.as_ref());
            s.forget();
            let l = Closure::<dyn Fn() -> Promise>::new(limit);
            b.on_limit_reached(l.as_ref());
            l.forget();
            let f = Closure::<dyn Fn(JsValue, JsValue)>::new(move |_id: JsValue, msg: JsValue| {
                save_failed(msg.as_string().unwrap_or_default());
            });
            b.on_save_failed(f.as_ref());
            f.forget();
        });
    }

    fn serde_wasm_list(list: &JsValue) -> Vec<SocketInfo> {
        // A few small objects: JSON is simpler than pulling in serde-wasm-bindgen
        js_sys::JSON::stringify(list)
            .ok()
            .and_then(|s| s.as_string())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// A promise plus its resolve function, for answering `onLimitReached` from the upgrade dialog.
    pub fn deferred() -> (Promise, Function) {
        let mut resolve = None;
        let p = Promise::new(&mut |res, _| resolve = Some(res));
        (p, resolve.expect("Promise executor runs synchronously"))
    }
}

#[cfg(feature = "hydrate")]
pub use imp::*;

#[cfg(not(feature = "hydrate"))]
mod imp_ssr {
    pub async fn flush() {}
    pub fn close_socket(_: u32) {}
    pub fn copy_temporary_config(_: i64, _: i64) {}
    pub fn unload() {}
}

#[cfg(not(feature = "hydrate"))]
pub use imp_ssr::*;
