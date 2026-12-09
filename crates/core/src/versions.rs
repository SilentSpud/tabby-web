//! The Tabby app this server serves. `webapp/` builds it from the `vendor/tabby` submodule into the site
//! root's `tabby-app/`, with `tabby-app/version.json` naming the version; there is exactly one, so nothing to install.
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppVersion {
    pub version: String,
    /// Kept for `/api/1/versions` clients; the built-in plugins are bundled, so it is empty.
    #[serde(default)]
    pub plugins: Vec<String>,
}

/// Reads `<app_dir>/version.json`, or `None` (logged) when the app wasn't built.
pub fn bundled(app_dir: &Path) -> Option<AppVersion> {
    let path = app_dir.join("version.json");
    let parsed = std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str::<AppVersion>(&text).map_err(|e| e.to_string()));
    match parsed {
        Ok(v) => Some(AppVersion { plugins: vec![], ..v }),
        Err(e) => {
            tracing::warn!("no Tabby app at {}: {e} (build it with `bun run --cwd webapp build`)", path.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_build_manifest() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(bundled(dir.path()), None);
        std::fs::write(dir.path().join("version.json"), r#"{"version":"1.2.3","commit":"abc"}"#).unwrap();
        assert_eq!(bundled(dir.path()), Some(AppVersion { version: "1.2.3".into(), plugins: vec![] }));
        std::fs::write(dir.path().join("version.json"), "nope").unwrap();
        assert_eq!(bundled(dir.path()), None);
    }
}
