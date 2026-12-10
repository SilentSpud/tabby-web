//! The built site's static files: cache policy per kind and precompressed variants.
use axum::Router;
use axum::body::Body;
use http::{HeaderMap, Request, StatusCode, header};
use leptos::config::LeptosOptions;
use tower::ServiceExt;

async fn get(app: &Router, path: &str, encoding: Option<&str>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut req = Request::builder().uri(path);
    if let Some(e) = encoding {
        req = req.header(header::ACCEPT_ENCODING, e);
    }
    let res = app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    (status, headers, axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
}

#[tokio::test]
async fn cache_policy_and_precompressed_files() {
    let dir = tempfile::tempdir().unwrap();
    let site = dir.path();
    for (path, body) in [
        ("tabby-app/index.html", "<html>"),
        ("tabby-app/assets/index-abc123.js", "plain"),
        ("tabby-app/assets/index-abc123.js.br", "brotli"),
        ("pkg/tabby-web.wasm", "wasm"),
        ("pkg/tabby-web.wasm.gz", "gzip"),
        ("fonts/a.woff2", "font"),
    ] {
        std::fs::create_dir_all(site.join(path).parent().unwrap()).unwrap();
        std::fs::write(site.join(path), body).unwrap();
    }
    let options = LeptosOptions::builder().output_name("tabby-web").site_root(site.display().to_string()).build();
    let csp = http::HeaderValue::from_static("default-src 'self'");
    let app: Router = tabby_app::server::assets(&options).merge(tabby_app::server::terminal_assets(&options, csp));

    let (status, h, body) = get(&app, "/tabby-app/assets/index-abc123.js", Some("gzip, br")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((h[header::CONTENT_ENCODING].to_str().unwrap(), body.as_slice()), ("br", &b"brotli"[..]));
    assert_eq!(h[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
    assert_eq!(h[header::CONTENT_SECURITY_POLICY], "default-src 'self'");
    assert_eq!(h[header::CONTENT_TYPE], "text/javascript");

    let (_, h, body) = get(&app, "/tabby-app/assets/index-abc123.js", None).await;
    assert!(!h.contains_key(header::CONTENT_ENCODING));
    assert_eq!(body, b"plain");

    let (status, h, _) = get(&app, "/tabby-app/index.html", None).await;
    assert_eq!((status, h[header::CACHE_CONTROL].to_str().unwrap()), (StatusCode::OK, "no-cache"));
    assert_eq!(h[header::CONTENT_SECURITY_POLICY], "default-src 'self'");

    let (_, h, body) = get(&app, "/pkg/tabby-web.wasm", Some("gzip")).await;
    assert_eq!((h[header::CONTENT_ENCODING].to_str().unwrap(), body.as_slice()), ("gzip", &b"gzip"[..]));
    assert_eq!(h[header::CACHE_CONTROL], "no-cache");

    let (_, h, _) = get(&app, "/fonts/a.woff2", Some("br")).await;
    assert_eq!(h[header::CACHE_CONTROL], "public, max-age=86400");

    // A file a deploy hasn't finished copying must not be cached for a year
    let (status, h, _) = get(&app, "/tabby-app/assets/missing-0000.js", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!h.contains_key(header::CACHE_CONTROL));
}
