//! Installed Tabby versions and add-version (plan §3.5).
use std::io::Read;
use std::path::{Component, Path};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use base64::Engine;
use moka::future::Cache;
use serde::Serialize;
use sha2::{Digest, Sha512};

use crate::storage::{Storage, is_safe_segment};
use crate::{CoreError, CoreResult};

/// What add-version installs, in the order `add_version.py` listed them.
pub const PACKAGES: [&str; 10] = [
    "tabby-web-container",
    "tabby-core",
    "tabby-settings",
    "tabby-terminal",
    "tabby-ssh",
    "tabby-community-color-schemes",
    "tabby-serial",
    "tabby-telnet",
    "tabby-web",
    "tabby-web-demo",
];

/// Installed beside the plugins but not plugins themselves: the versions list leaves them out.
pub const NOT_PLUGINS: [&str; 2] = ["tabby-web-container", "tabby-web-demo"];

const LIST_TTL: Duration = Duration::from_secs(60);
/// Per tarball, and for everything one tarball extracts to: far above any real Tabby package.
const MAX_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppVersion {
    pub version: String,
    pub plugins: Vec<String>,
}

/// A version string safe to use as a directory name.
pub fn validate(version: &str) -> CoreResult<()> {
    if semver::Version::parse(version).is_err() || !is_safe_segment(version) {
        return Err(CoreError::field("version", format!("{version:?} is not a semver version")));
    }
    Ok(())
}

pub async fn list(storage: &Storage) -> CoreResult<Vec<AppVersion>> {
    let mut out = vec![];
    for version in storage.list_dirs(&[]).await? {
        let plugins =
            storage.list_dirs(&[&version]).await?.into_iter().filter(|p| !NOT_PLUGINS.contains(&p.as_str())).collect();
        out.push(AppVersion { version, plugins });
    }
    Ok(out)
}

/// The versions list, cached for a minute as Django's `cache_page(60)` did.
pub struct Catalog {
    storage: Arc<Storage>,
    cache: Cache<(), Arc<Vec<AppVersion>>>,
}

impl Catalog {
    pub fn new(storage: Arc<Storage>) -> Self {
        Catalog { storage, cache: Cache::builder().time_to_live(LIST_TTL).max_capacity(1).build() }
    }

    pub async fn list(&self) -> CoreResult<Arc<Vec<AppVersion>>> {
        self.cache
            .try_get_with((), async { list(&self.storage).await.map(Arc::new) })
            .await
            .map_err(|e| CoreError::Other(anyhow!("listing versions: {e}")))
    }

    /// After an install or removal, so the next listing sees it at once.
    pub async fn invalidate(&self) {
        self.cache.invalidate(&()).await;
    }
}

/// Downloads every package of `version` from the npm registry and swaps it into storage.
pub async fn add(storage: &Storage, registry: &str, version: &str) -> CoreResult<()> {
    validate(version)?;
    let client = reqwest::Client::builder()
        .user_agent("tabby-web")
        .timeout(Duration::from_secs(300))
        .build()
        .context("building the HTTP client")?;
    let staged = storage.staging_dir()?;
    let fetches = PACKAGES.iter().map(|package| {
        let client = client.clone();
        let dest = staged.path().join(package);
        async move {
            let tarball =
                fetch(&client, registry, package, version).await.with_context(|| format!("{package}@{version}"))?;
            tokio::task::spawn_blocking(move || extract(&tarball, &dest))
                .await
                .context("extraction task")?
                .with_context(|| format!("extracting {package}@{version}"))
        }
    });
    futures::future::try_join_all(fetches).await?;
    storage.install_version(version, staged).await
}

pub async fn remove(storage: &Storage, version: &str) -> CoreResult<bool> {
    storage.remove_version(version).await
}

async fn fetch(client: &reqwest::Client, registry: &str, package: &str, version: &str) -> anyhow::Result<Vec<u8>> {
    tracing::info!("resolving {package}@{version}");
    let info: serde_json::Value =
        client.get(format!("{registry}/{package}/{version}")).send().await?.error_for_status()?.json().await?;
    let dist = &info["dist"];
    let url = dist["tarball"].as_str().ok_or_else(|| anyhow!("no dist.tarball in the registry's answer"))?;
    tracing::info!("downloading {url}");
    let res = client.get(url).send().await?.error_for_status()?;
    if res.content_length().is_some_and(|n| n > MAX_BYTES) {
        bail!("tarball is over {MAX_BYTES} bytes");
    }
    let bytes = res.bytes().await?;
    verify(&bytes, dist)?;
    Ok(bytes.to_vec())
}

/// Checks npm's `dist.integrity` (SRI sha512) when the registry gives one.
fn verify(bytes: &[u8], dist: &serde_json::Value) -> anyhow::Result<()> {
    let Some(want) =
        dist["integrity"].as_str().and_then(|s| s.split_whitespace().find_map(|h| h.strip_prefix("sha512-")))
    else {
        return Ok(());
    };
    let got = base64::engine::general_purpose::STANDARD.encode(Sha512::digest(bytes));
    if got != want {
        bail!("tarball doesn't match its sha512 integrity");
    }
    Ok(())
}

/// Unpacks the tarball's `package/` directory into `dest`. Only plain files and directories are taken, and
/// every entry must be a relative path without `..`.
fn extract(tarball: &[u8], dest: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dest)?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(tarball));
    let mut total = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let mut components = path.components();
        if components.next() != Some(Component::Normal("package".as_ref())) {
            continue;
        }
        let rest = components.as_path();
        if rest.as_os_str().is_empty() {
            continue;
        }
        if !rest.components().all(|c| matches!(c, Component::Normal(s) if s.to_str().is_some_and(is_safe_segment))) {
            bail!("unsafe path in tarball: {}", path.display());
        }
        let target = dest.join(rest);
        match entry.header().entry_type() {
            tar::EntryType::Directory => std::fs::create_dir_all(&target)?,
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                total += entry.header().size()?;
                if total > MAX_BYTES {
                    bail!("tarball extracts to over {MAX_BYTES} bytes");
                }
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut file = std::fs::File::create(&target)?;
                std::io::copy(&mut (&mut entry).take(MAX_BYTES), &mut file)?;
            }
            // Links could point outside dest; npm packages don't need them
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// A gzipped tarball; entries are written raw so unsafe names can be tested.
    fn tarball(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(vec![], flate2::Compression::fast()));
        for (name, data) in entries {
            let mut header = tar::Header::new_gnu();
            let bytes = name.as_bytes();
            header.as_gnu_mut().unwrap().name[..bytes.len()].copy_from_slice(bytes);
            header.set_size(data.len() as u64);
            header.set_entry_type(if name.ends_with('/') {
                tar::EntryType::Directory
            } else {
                tar::EntryType::Regular
            });
            header.set_mode(0o644);
            header.set_cksum();
            builder.append(&header, *data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn versions_are_semver() {
        validate("1.0.187-nightly.1").unwrap();
        validate("1.0.0").unwrap();
        for bad in ["latest", "../1.0.0", "1.0", "", "1.0.0/../x"] {
            assert!(validate(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn extraction_is_confined() {
        let dir = tempfile::tempdir().unwrap();
        let ok = tarball(&[
            ("package/", b""),
            ("package/package.json", b"{}"),
            ("package/dist/index.js", b"x"),
            ("other/x", b"y"),
        ]);
        extract(&ok, &dir.path().join("p")).unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("p/dist/index.js")).unwrap(), "x");
        assert!(!dir.path().join("p/other").exists());

        for bad in
            ["package/../../escape", "package/a/../../../escape", "package/C:/escape", "package/a\\..\\..\\escape"]
        {
            let t = tarball(&[(bad, b"z")]);
            assert!(extract(&t, &dir.path().join("q")).is_err(), "{bad}");
        }
        assert!(!dir.path().join("escape").exists());
        // Absolute entries don't start with package/ and are skipped
        extract(&tarball(&[("/package/x", b"z")]), &dir.path().join("r")).unwrap();
        assert!(!dir.path().join("r/x").exists());
    }

    #[tokio::test]
    async fn add_and_remove() {
        let server = MockServer::start().await;
        let body = tarball(&[("package/package.json", b"{\"name\": \"x\"}")]);
        let integrity = format!("sha512-{}", base64::engine::general_purpose::STANDARD.encode(Sha512::digest(&body)));
        for package in PACKAGES {
            Mock::given(method("GET"))
                .and(path(format!("/{package}/1.2.3")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "dist": {"tarball": format!("{}/t/{package}.tgz", server.uri()), "integrity": integrity}
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/t/{package}.tgz")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
                .mount(&server)
                .await;
        }
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::Local { root: dir.path().to_owned() };
        add(&storage, &server.uri(), "1.2.3").await.unwrap();
        let listed = list(&storage).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].version, "1.2.3");
        let mut want: Vec<String> =
            PACKAGES.iter().filter(|p| !NOT_PLUGINS.contains(p)).map(|p| (*p).to_owned()).collect();
        want.sort();
        assert_eq!(listed[0].plugins, want);
        assert!(dir.path().join("1.2.3/tabby-web-container/package.json").is_file());

        // A failed download leaves the installed version alone
        assert!(add(&storage, &server.uri(), "9.9.9").await.is_err());
        assert_eq!(list(&storage).await.unwrap().len(), 1);
        assert!(add(&storage, &server.uri(), "../x").await.is_err());

        assert!(remove(&storage, "1.2.3").await.unwrap());
        assert!(list(&storage).await.unwrap().is_empty());
    }

    #[test]
    fn integrity_mismatch() {
        let dist = serde_json::json!({"integrity": "sha512-AAAA"});
        assert!(verify(b"data", &dist).is_err());
        assert!(verify(b"data", &serde_json::json!({})).is_ok());
    }
}
