//! UI translations (`locales/*.yml`, rust-i18n). The server picks a locale per request and writes it into
//! `<html lang>`; the browser reads it back from there, so SSR and hydration render the same text.
//! rust-i18n's own current locale is process-wide, so it is never set: every lookup names its locale.

/// Set by the language picker; wins over `Accept-Language`.
pub const COOKIE: &str = "tabby-lang";
pub const DEFAULT: &str = "en-US";

/// The desktop app's locale codes with their own names. For a bare language tag, the first entry with that
/// language wins.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("af-ZA", "Afrikaans"),
    ("bg-BG", "Български"),
    ("cs-CZ", "Čeština"),
    ("da-DK", "Dansk"),
    ("de-DE", "Deutsch"),
    ("en-US", "English (US)"),
    ("en-GB", "English (UK)"),
    ("es-ES", "Español"),
    ("fr-FR", "Français"),
    ("hr-HR", "Hrvatski"),
    ("id-ID", "Bahasa Indonesia"),
    ("it-IT", "Italiano"),
    ("ja-JP", "日本語"),
    ("ko-KR", "한국어"),
    ("pl-PL", "Polski"),
    ("pt-PT", "Português (Portugal)"),
    ("pt-BR", "Português (Brasil)"),
    ("ru-RU", "Русский"),
    ("sr-SP", "Српски"),
    ("sv-SE", "Svenska"),
    ("tr-TR", "Türkçe"),
    ("uk-UA", "Українська"),
    ("zh-CN", "简体中文"),
    ("zh-TW", "繁體中文"),
];

/// The request's locale, in the Leptos context during SSR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Locale(pub &'static str);

/// A supported code, matched exactly but case-insensitively.
pub fn supported(tag: &str) -> Option<&'static str> {
    LANGUAGES.iter().map(|(c, _)| *c).find(|c| c.eq_ignore_ascii_case(tag.trim()))
}

/// The supported locale closest to one BCP 47 tag: exact, then traditional Chinese, then by language.
pub fn best_match(tag: &str) -> Option<&'static str> {
    let tag = tag.trim().replace('_', "-");
    if let Some(c) = supported(&tag) {
        return Some(c);
    }
    let lower = tag.to_ascii_lowercase();
    let lang = lower.split('-').next().unwrap_or_default();
    if lang == "zh" && ["-hant", "-tw", "-hk", "-mo"].iter().any(|s| lower.contains(s)) {
        return Some("zh-TW");
    }
    LANGUAGES.iter().map(|(c, _)| *c).find(|c| c.split('-').next().is_some_and(|l| l.eq_ignore_ascii_case(lang)))
}

/// The cookie if it names a supported locale, else the best `Accept-Language` match by weight, else [`DEFAULT`].
pub fn negotiate(cookie: Option<&str>, accept_language: Option<&str>) -> &'static str {
    if let Some(c) = cookie.and_then(supported) {
        return c;
    }
    let mut ranges: Vec<(f32, &str)> = accept_language
        .unwrap_or_default()
        .split(',')
        .filter_map(|part| {
            let mut it = part.split(';');
            let tag = it.next()?.trim();
            let q = it.find_map(|p| p.trim().strip_prefix("q=")).map_or(Some(1.0), |q| q.trim().parse::<f32>().ok())?;
            (!tag.is_empty() && tag != "*" && q > 0.0).then_some((q, tag))
        })
        .collect();
    // Stable, so equal weights keep the header's order
    ranges.sort_by(|a, b| b.0.total_cmp(&a.0));
    ranges.into_iter().find_map(|(_, tag)| best_match(tag)).unwrap_or(DEFAULT)
}

/// Resolves the request's locale and puts it in the context for everything rendered below. SSR only.
#[cfg(feature = "ssr")]
pub fn provide() -> &'static str {
    use http::header;
    use leptos::prelude::*;

    let parts = use_context::<http::request::Parts>();
    let get = |name| parts.as_ref().and_then(|p| p.headers.get(name)).and_then(|v| v.to_str().ok());
    let cookie = get(header::COOKIE).and_then(|all| {
        all.split(';').find_map(|kv| kv.trim().split_once('=').filter(|(k, _)| *k == COOKIE).map(|(_, v)| v.trim()))
    });
    let locale = negotiate(cookie, get(header::ACCEPT_LANGUAGE));
    if let Some(res) = use_context::<leptos_axum::ResponseOptions>() {
        res.append_header(header::VARY, http::HeaderValue::from_static("Accept-Language, Cookie"));
    }
    provide_context(Locale(locale));
    locale
}

/// The locale to render in: the request's on the server, `<html lang>` in the browser.
#[cfg(not(feature = "hydrate"))]
pub fn current() -> &'static str {
    leptos::prelude::use_context::<Locale>().map_or(DEFAULT, |l| l.0)
}

#[cfg(feature = "hydrate")]
pub fn current() -> &'static str {
    thread_local! {
        static LOCALE: &'static str = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.document_element())
            .and_then(|e| e.get_attribute("lang"))
            .and_then(|l| supported(&l))
            .unwrap_or(DEFAULT);
    }
    LOCALE.with(|l| *l)
}

/// Splits a translated text at `%{name}`, for wrapping that part in markup.
pub fn around(text: &str, name: &str) -> (String, String) {
    let mark = format!("%{{{name}}}");
    match text.split_once(&mark) {
        Some((a, b)) => (a.to_owned(), b.to_owned()),
        None => (text.to_owned(), String::new()),
    }
}

/// The text before `%{name}`.
pub fn before(text: &str, name: &str) -> String {
    around(text, name).0
}

/// The text after `%{name}`.
pub fn after(text: &str, name: &str) -> String {
    around(text, name).1
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    use super::*;

    #[test]
    fn negotiation_prefers_cookie_then_weighted_accept_language() {
        assert_eq!(negotiate(None, None), "en-US");
        assert_eq!(negotiate(Some("de-de"), Some("fr")), "de-DE");
        assert_eq!(negotiate(Some("xx-YY"), Some("fr-CA,fr;q=0.9")), "fr-FR");
        assert_eq!(negotiate(None, Some("en;q=0.5, ja;q=0.8")), "ja-JP");
        assert_eq!(negotiate(None, Some("nl-NL, pt-BR;q=0.9")), "pt-BR");
        assert_eq!(negotiate(None, Some("pt")), "pt-PT");
        assert_eq!(negotiate(None, Some("en")), "en-US");
        assert_eq!(negotiate(None, Some("zh-Hant-TW")), "zh-TW");
        assert_eq!(negotiate(None, Some("zh-HK")), "zh-TW");
        assert_eq!(negotiate(None, Some("zh")), "zh-CN");
        assert_eq!(negotiate(None, Some("sr-Latn-RS")), "sr-SP");
        assert_eq!(negotiate(None, Some("de;q=0, *")), "en-US");
        assert_eq!(negotiate(None, Some("garbage;q=x")), "en-US");
    }

    #[test]
    fn around_splits_at_the_placeholder() {
        assert_eq!(around("Delete %{name}? Sure?", "name"), ("Delete ".into(), "? Sure?".into()));
        assert_eq!(around("no mark", "name"), ("no mark".into(), String::new()));
    }

    #[test]
    fn missing_keys_fall_back_to_english() {
        assert_eq!(rust_i18n::t!("common.cancel", locale = "en-US"), "Cancel");
        assert_eq!(rust_i18n::t!("common.cancel", locale = "xx-XX"), "Cancel");
    }

    fn flatten(prefix: &str, v: &serde_json::Value, out: &mut BTreeMap<String, String>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, v) in m.iter().filter(|(k, _)| *k != "_version") {
                    let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                    flatten(&key, v, out);
                }
            }
            serde_json::Value::String(s) => {
                out.insert(prefix.to_owned(), s.clone());
            }
            other => panic!("{prefix}: not a string: {other}"),
        }
    }

    fn load(path: &Path) -> BTreeMap<String, String> {
        let text = std::fs::read_to_string(path).unwrap();
        let value: serde_json::Value = serde_saphyr::from_str(&text).unwrap();
        let mut out = BTreeMap::new();
        flatten("", &value, &mut out);
        out
    }

    fn placeholders(s: &str) -> BTreeSet<&str> {
        s.match_indices("%{").filter_map(|(i, _)| s[i + 2..].split_once('}').map(|(n, _)| n)).collect()
    }

    fn locales_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("locales")
    }

    #[test]
    fn locale_files_only_translate_english_keys_with_the_same_placeholders() {
        let en = load(&locales_dir().join("en.yml"));
        for (code, _) in LANGUAGES {
            let path = locales_dir().join(format!("{code}.yml"));
            if !path.exists() {
                continue;
            }
            for (key, text) in load(&path) {
                let source = en.get(&key).unwrap_or_else(|| panic!("{code}: {key} is not in en.yml"));
                assert_eq!(placeholders(&text), placeholders(source), "{code}: {key}");
            }
        }
        for entry in std::fs::read_dir(locales_dir()).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let code = name.trim_end_matches(".yml");
            assert!(code == "en" || supported(code) == Some(code), "{name} is not a supported locale");
        }
    }

    /// Every `tr!` key in the sources exists in English, so nothing renders as a raw key.
    #[test]
    fn every_key_used_exists_in_english() {
        let en = load(&locales_dir().join("en.yml"));
        let mut stack = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut used = 0;
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let src = std::fs::read_to_string(&path).unwrap();
                for (i, _) in src.match_indices("tr!(\"") {
                    let key = src[i + 5..].split('"').next().unwrap();
                    assert!(en.contains_key(key), "{}: {key} is missing from en.yml", path.display());
                    used += 1;
                }
            }
        }
        assert!(used > 100, "found only {used} keys");
    }
}
