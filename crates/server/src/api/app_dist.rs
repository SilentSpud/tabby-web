//! `/app-dist/<version>/<path>`: the Tabby app files. Local storage streams them; a bucket gets a redirect.
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use http::{HeaderValue, StatusCode, header};
use tabby_core::storage::Located;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::AppState;
use crate::error::ApiResult;
use crate::web;

/// A version directory never changes once installed.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// Shorter than the signed URL's hour, so a cached redirect never outlives it.
const REDIRECT_CACHE: &str = "public, max-age=600";

/// Django's bare `HttpResponseNotFound`.
fn not_found() -> Response {
    (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/html; charset=utf-8")]).into_response()
}

fn content_type(path: &str) -> HeaderValue {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    // The terminal loads these as <script>; some guessers still say application/javascript
    if matches!(ext.as_str(), "js" | "mjs" | "cjs") {
        return HeaderValue::from_static("text/javascript");
    }
    let guess = mime_guess::from_ext(&ext).first_or_octet_stream();
    HeaderValue::from_str(guess.as_ref()).unwrap_or(HeaderValue::from_static("application/octet-stream"))
}

async fn serve(
    State(state): State<AppState>,
    Path((version, path)): Path<(String, String)>,
    req: Request,
) -> ApiResult<Response> {
    match state.storage.locate(&version, &path).await? {
        Located::Missing => Ok(not_found()),
        Located::Redirect(url) => {
            let mut res = web::found(&url);
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(REDIRECT_CACHE));
            Ok(res)
        }
        Located::File(file) => {
            let res = ServeFile::new(file).oneshot(req).await.map_err(anyhow::Error::from)?;
            let mut res = res.map(Body::new);
            if res.status().is_success() || res.status() == StatusCode::NOT_MODIFIED {
                let h = res.headers_mut();
                h.insert(header::CONTENT_TYPE, content_type(&path));
                h.insert(header::CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
            }
            Ok(res)
        }
    }
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/app-dist/{version}/{*path}", get(serve))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types() {
        assert_eq!(content_type("tabby-core/dist/index.js"), "text/javascript");
        assert_eq!(content_type("x/package.json"), "application/json");
        assert_eq!(content_type("x/style.css"), "text/css");
        assert_eq!(content_type("x/LICENSE"), "application/octet-stream");
    }
}
