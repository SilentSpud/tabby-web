//! App distribution storage: a local directory, or a GCS/S3 bucket served by redirect (plan §3.5, B1).
use std::collections::HashSet;
use std::path::{Component, Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow};
use futures::{StreamExt, TryStreamExt};
use moka::future::Cache;
use object_store::path::Path as ObjectPath;
use object_store::signer::Signer;
use object_store::{ObjectStore, ObjectStoreExt};
use url::Url;

use crate::{CoreError, CoreResult};

/// How long a redirect to a signed URL stays usable.
const SIGNED_FOR: Duration = Duration::from_secs(3600);
/// Signing can cost an API call (GCS without a key file), so reuse a URL for part of its lifetime.
const SIGNED_CACHE_FOR: Duration = Duration::from_secs(1800);
const UPLOAD_CONCURRENCY: usize = 16;

pub enum Storage {
    Local { root: PathBuf },
    Remote(Remote),
}

pub struct Remote {
    store: Arc<dyn ObjectStore>,
    signer: Arc<dyn Signer>,
    prefix: ObjectPath,
    /// Unsigned object URL base, as fsspec's `url()` gave it; used when the credentials can't sign.
    public_base: Url,
    signed: Cache<String, String>,
}

/// Where an app-dist request should go.
#[derive(Debug, PartialEq, Eq)]
pub enum Located {
    File(PathBuf),
    Redirect(String),
    Missing,
}

/// One path segment that can't climb out of, or reinterpret, the directory it's joined to (B1).
pub fn is_safe_segment(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', '\0', ':'])
}

/// A relative `a/b/c` path made only of safe segments.
pub fn safe_segments(path: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = path.split('/').collect();
    parts.iter().all(|p| is_safe_segment(p)).then_some(parts)
}

impl Storage {
    /// `APP_DIST_STORAGE`: `file://<path>` (or a bare path), `gs://bucket/prefix`, `s3://bucket/prefix`.
    /// Bucket credentials come from the provider's usual environment variables.
    pub fn from_url(raw: &str) -> CoreResult<Storage> {
        let invalid = |reason: String| CoreError::Other(anyhow!("APP_DIST_STORAGE is invalid: {reason}"));
        if let Some(path) = raw.strip_prefix("file://") {
            return Ok(Storage::Local { root: PathBuf::from(path) });
        }
        if !raw.contains("://") {
            return Ok(Storage::Local { root: PathBuf::from(raw) });
        }
        let url = Url::parse(raw).map_err(|e| invalid(e.to_string()))?;
        let bucket = url.host_str().filter(|b| !b.is_empty()).ok_or_else(|| invalid("no bucket".into()))?;
        let prefix = ObjectPath::from(url.path().trim_matches('/'));
        let (store, signer, public_base): (Arc<dyn ObjectStore>, Arc<dyn Signer>, String) = match url.scheme() {
            "gs" | "gcs" => {
                let s = Arc::new(
                    object_store::gcp::GoogleCloudStorageBuilder::from_env()
                        .with_bucket_name(bucket)
                        .build()
                        .map_err(|e| invalid(e.to_string()))?,
                );
                (s.clone(), s, format!("https://storage.googleapis.com/{bucket}/"))
            }
            "s3" => {
                let s = Arc::new(
                    object_store::aws::AmazonS3Builder::from_env()
                        .with_bucket_name(bucket)
                        .build()
                        .map_err(|e| invalid(e.to_string()))?,
                );
                (s.clone(), s, format!("https://{bucket}.s3.amazonaws.com/"))
            }
            other => return Err(invalid(format!("unsupported scheme {other:?}"))),
        };
        let public_base = Url::parse(&public_base).map_err(|e| invalid(e.to_string()))?;
        Ok(Storage::remote(store, signer, prefix, public_base))
    }

    fn remote(store: Arc<dyn ObjectStore>, signer: Arc<dyn Signer>, prefix: ObjectPath, public_base: Url) -> Storage {
        let signed = Cache::builder().time_to_live(SIGNED_CACHE_FOR).max_capacity(10_000).build();
        Storage::Remote(Remote { store, signer, prefix, public_base, signed })
    }

    /// Subdirectory names under `parts`, sorted (object stores list in key order; local listing order is
    /// arbitrary). Staging directories, which start with a dot, are left out.
    pub async fn list_dirs(&self, parts: &[&str]) -> CoreResult<Vec<String>> {
        let mut names = match self {
            Storage::Local { root } => {
                let dir = parts.iter().fold(root.clone(), |p, s| p.join(s));
                let mut names = vec![];
                let mut entries = match tokio::fs::read_dir(&dir).await {
                    Ok(e) => e,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
                    Err(e) => return Err(anyhow::Error::from(e).context(format!("listing {}", dir.display())).into()),
                };
                while let Some(entry) = entries.next_entry().await.context("listing app-dist")? {
                    if entry.file_type().await.context("listing app-dist")?.is_dir()
                        && let Ok(name) = entry.file_name().into_string()
                    {
                        names.push(name);
                    }
                }
                names
            }
            Storage::Remote(r) => {
                let prefix = r.path(parts);
                let listing = r.store.list_with_delimiter(Some(&prefix)).await.context("listing app-dist")?;
                listing.common_prefixes.iter().filter_map(|p| p.filename().map(str::to_owned)).collect()
            }
        };
        names.retain(|n| !n.starts_with('.'));
        names.sort();
        Ok(names)
    }

    /// Resolves `/app-dist/<version>/<path>`. Anything that isn't plain relative segments is missing (B1).
    pub async fn locate(&self, version: &str, path: &str) -> CoreResult<Located> {
        let Some(segments) = safe_segments(path).filter(|_| is_safe_segment(version)) else {
            return Ok(Located::Missing);
        };
        match self {
            Storage::Local { root } => {
                let Ok(root) = tokio::fs::canonicalize(root).await else { return Ok(Located::Missing) };
                let joined = segments.iter().fold(root.join(version), |p, s| p.join(s));
                // Checked again after resolving, in case a symlink inside storage points out of it
                match tokio::fs::canonicalize(&joined).await {
                    Ok(real)
                        if real.starts_with(&root) && tokio::fs::metadata(&real).await.is_ok_and(|m| m.is_file()) =>
                    {
                        Ok(Located::File(real))
                    }
                    _ => Ok(Located::Missing),
                }
            }
            Storage::Remote(r) => {
                let mut parts = vec![version];
                parts.extend(segments);
                Ok(Located::Redirect(r.url_for(&parts).await))
            }
        }
    }

    /// A scratch directory to build a version in; on local storage it sits beside the versions so the
    /// install is a rename.
    pub fn staging_dir(&self) -> CoreResult<tempfile::TempDir> {
        let dir = match self {
            Storage::Local { root } => {
                std::fs::create_dir_all(root).with_context(|| format!("creating {}", root.display()))?;
                tempfile::Builder::new().prefix(".staging-").tempdir_in(root)
            }
            Storage::Remote(_) => tempfile::Builder::new().prefix("tabby-app-dist-").tempdir(),
        };
        Ok(dir.context("creating a staging directory")?)
    }

    /// Replaces `version` with the contents of `staged` (from [`Storage::staging_dir`]).
    pub async fn install_version(&self, version: &str, staged: tempfile::TempDir) -> CoreResult<()> {
        if !is_safe_segment(version) {
            return Err(CoreError::field("version", "Not a valid version."));
        }
        match self {
            Storage::Local { root } => {
                let target = root.join(version);
                let staged = staged.keep();
                let old = root.join(format!(".{version}.old-{}", crate::util::random_string(8)));
                let had_old = tokio::fs::try_exists(&target).await.unwrap_or(false);
                if had_old {
                    tokio::fs::rename(&target, &old).await.context("moving the old version aside")?;
                }
                if let Err(e) = tokio::fs::rename(&staged, &target).await {
                    if had_old {
                        let _ = tokio::fs::rename(&old, &target).await;
                    }
                    let _ = tokio::fs::remove_dir_all(&staged).await;
                    return Err(anyhow::Error::from(e).context("installing the new version").into());
                }
                if had_old {
                    tokio::fs::remove_dir_all(&old).await.context("removing the old version")?;
                }
                Ok(())
            }
            Storage::Remote(r) => {
                let files = tokio::task::spawn_blocking({
                    let root = staged.path().to_owned();
                    move || walk_files(&root)
                })
                .await
                .context("walking the staged version")??;
                let base = r.path(&[version]);
                let uploaded: HashSet<ObjectPath> = futures::stream::iter(files)
                    .map(|(rel, abs)| {
                        let store = r.store.clone();
                        let key = rel.iter().fold(base.clone(), |p, s| p.join(s.as_str()));
                        async move {
                            let data =
                                tokio::fs::read(&abs).await.with_context(|| format!("reading {}", abs.display()))?;
                            store.put(&key, data.into()).await.with_context(|| format!("uploading {key}"))?;
                            Ok::<_, anyhow::Error>(key)
                        }
                    })
                    .buffer_unordered(UPLOAD_CONCURRENCY)
                    .try_collect()
                    .await?;
                // Uploading first and pruning after keeps the version servable throughout
                let stale: Vec<ObjectPath> = r
                    .store
                    .list(Some(&base))
                    .map_ok(|m| m.location)
                    .try_filter(|p| futures::future::ready(!uploaded.contains(p)))
                    .try_collect()
                    .await
                    .context("listing the old version")?;
                r.delete_all(stale).await?;
                drop(staged);
                Ok(())
            }
        }
    }

    /// Deletes a version; false if it wasn't there.
    pub async fn remove_version(&self, version: &str) -> CoreResult<bool> {
        if !is_safe_segment(version) {
            return Ok(false);
        }
        match self {
            Storage::Local { root } => match tokio::fs::remove_dir_all(root.join(version)).await {
                Ok(()) => Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(anyhow::Error::from(e).context("removing the version").into()),
            },
            Storage::Remote(r) => {
                let base = r.path(&[version]);
                let all: Vec<ObjectPath> = r
                    .store
                    .list(Some(&base))
                    .map_ok(|m| m.location)
                    .try_collect()
                    .await
                    .context("listing the version")?;
                let found = !all.is_empty();
                r.delete_all(all).await?;
                Ok(found)
            }
        }
    }
}

impl Remote {
    fn path(&self, parts: &[&str]) -> ObjectPath {
        parts.iter().fold(self.prefix.clone(), |p, s| p.join(*s))
    }

    async fn url_for(&self, parts: &[&str]) -> String {
        let key = self.path(parts);
        let cache_key = key.to_string();
        self.signed
            .get_with(cache_key, async {
                match self.signer.signed_url(object_store::signer::Method::GET, &key, SIGNED_FOR).await {
                    Ok(url) => url.to_string(),
                    Err(e) => {
                        tracing::warn!("signing an app-dist URL failed, redirecting to the unsigned URL: {e}");
                        let mut url = self.public_base.clone();
                        if let Ok(mut segments) = url.path_segments_mut() {
                            segments.pop_if_empty().extend(key.parts().map(|p| p.as_ref().to_owned()));
                        }
                        url.to_string()
                    }
                }
            })
            .await
    }

    async fn delete_all(&self, paths: Vec<ObjectPath>) -> CoreResult<()> {
        let stream = futures::stream::iter(paths.into_iter().map(Ok)).boxed();
        self.store.delete_stream(stream).try_collect::<Vec<_>>().await.context("deleting objects")?;
        Ok(())
    }
}

/// Every regular file under `root`, as (relative segments, absolute path).
fn walk_files(root: &FsPath) -> anyhow::Result<Vec<(Vec<String>, PathBuf)>> {
    let mut out = vec![];
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() {
                let path = entry.path();
                let rel = path
                    .strip_prefix(root)?
                    .components()
                    .map(|c| match c {
                        Component::Normal(s) => s.to_str().map(str::to_owned).ok_or_else(|| anyhow!("non-UTF-8 name")),
                        _ => Err(anyhow!("unexpected path component")),
                    })
                    .collect::<anyhow::Result<_>>()?;
                out.push((rel, path));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments() {
        for ok in ["1.0.187-nightly.1", "tabby-web-container", "package.json", "a b"] {
            assert!(is_safe_segment(ok), "{ok}");
        }
        for bad in ["", ".", "..", "a/b", "a\\b", "a\0b", "C:", "c:x"] {
            assert!(!is_safe_segment(bad), "{bad:?}");
        }
        assert_eq!(safe_segments("a/b/c.js"), Some(vec!["a", "b", "c.js"]));
        for bad in ["/etc/passwd", "../x", "a/../../x", "a//b", "a/", "..\\x", "a/./b"] {
            assert_eq!(safe_segments(bad), None, "{bad}");
        }
    }

    #[test]
    fn urls() {
        assert!(
            matches!(Storage::from_url("file:///app/app-dist").unwrap(), Storage::Local { root } if root == FsPath::new("/app/app-dist"))
        );
        assert!(
            matches!(Storage::from_url("file://./app-dist").unwrap(), Storage::Local { root } if root == FsPath::new("./app-dist"))
        );
        assert!(matches!(Storage::from_url("app-dist").unwrap(), Storage::Local { .. }));
        assert!(Storage::from_url("ftp://host/x").is_err());
        assert!(Storage::from_url("s3:///nobucket").is_err());
    }

    #[tokio::test]
    async fn remote_redirects_are_signed() {
        let s3 = Arc::new(
            object_store::aws::AmazonS3Builder::new()
                .with_bucket_name("dist")
                .with_region("us-east-1")
                .with_access_key_id("AKIDEXAMPLE")
                .with_secret_access_key("secret")
                .build()
                .unwrap(),
        );
        let base = Url::parse("https://dist.s3.amazonaws.com/").unwrap();
        let storage = Storage::remote(s3.clone(), s3, ObjectPath::from("app-dist"), base);
        let Located::Redirect(url) = storage.locate("1.0.0", "tabby-core/index.js").await.unwrap() else { panic!() };
        assert!(url.contains("/app-dist/1.0.0/tabby-core/index.js?"), "{url}");
        assert!(url.contains("X-Amz-Signature=") && url.contains("X-Amz-Expires=3600"), "{url}");
        assert_eq!(storage.locate("1.0.0", "../x").await.unwrap(), Located::Missing);
    }

    #[tokio::test]
    async fn local_layout() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::Local { root: dir.path().join("dist") };
        assert!(storage.list_dirs(&[]).await.unwrap().is_empty());

        let staged = storage.staging_dir().unwrap();
        std::fs::create_dir_all(staged.path().join("tabby-core")).unwrap();
        std::fs::write(staged.path().join("tabby-core/index.js"), "v1").unwrap();
        storage.install_version("1.0.0", staged).await.unwrap();
        // A second install replaces the first wholesale
        let staged = storage.staging_dir().unwrap();
        std::fs::create_dir_all(staged.path().join("tabby-ssh")).unwrap();
        std::fs::write(staged.path().join("tabby-ssh/index.js"), "v2").unwrap();
        assert_eq!(storage.list_dirs(&[]).await.unwrap(), vec!["1.0.0"], "staging dirs are hidden");
        storage.install_version("1.0.0", staged).await.unwrap();
        assert_eq!(storage.list_dirs(&[]).await.unwrap(), vec!["1.0.0"]);
        assert_eq!(storage.list_dirs(&["1.0.0"]).await.unwrap(), vec!["tabby-ssh"]);

        let Located::File(f) = storage.locate("1.0.0", "tabby-ssh/index.js").await.unwrap() else { panic!() };
        assert_eq!(std::fs::read_to_string(f).unwrap(), "v2");
        assert_eq!(storage.locate("1.0.0", "tabby-core/index.js").await.unwrap(), Located::Missing);
        assert_eq!(storage.locate("1.0.0", "tabby-ssh").await.unwrap(), Located::Missing, "directories aren't files");
        assert_eq!(storage.locate("1.0.0", "../1.0.0/tabby-ssh/index.js").await.unwrap(), Located::Missing);

        assert!(storage.remove_version("1.0.0").await.unwrap());
        assert!(!storage.remove_version("1.0.0").await.unwrap());
        assert!(!storage.remove_version("..").await.unwrap());
    }
}
