use axum::Router;
use axum::extract::Request;
use axum::middleware::from_fn_with_state;
use http::Uri;
use tower_http::trace::TraceLayer;

use crate::AppState;
use crate::{api, auth, security, session, ui, web};

/// Layers run outside in: headers, CORS, session, auth, then the handler; static files skip session and auth.
pub fn build(state: AppState) -> Router {
    Router::new()
        .merge(web::routes())
        .merge(api::routes())
        // The Leptos UI, which answers unknown paths with `web::not_found` itself
        .fallback_service(ui::routes(&state))
        .layer(from_fn_with_state(state.clone(), auth::layer))
        .layer(from_fn_with_state(state.clone(), session::layer))
        // Static files: no session or user lookup for each of the Tabby app's dozens of requests
        .merge(tabby_app::server::assets(&state.leptos))
        .merge(web::terminal_routes(&state))
        .layer(from_fn_with_state(state.clone(), security::cors))
        .layer(from_fn_with_state(state.clone(), security::headers))
        .layer(TraceLayer::new_for_http().make_span_with(
            |req: &Request| tracing::debug_span!("request", method = %req.method(), uri = %redacted(req.uri())),
        ))
        .with_state(state)
}

/// The URI with `?auth_token=` blanked: the desktop app still sends its sync token there (B11).
pub fn redacted(uri: &Uri) -> String {
    let Some(query) = uri.query() else { return uri.to_string() };
    let query: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some(("auth_token", _)) => "auth_token=[redacted]".to_owned(),
            _ => pair.to_owned(),
        })
        .collect();
    format!("{}?{}", uri.path(), query.join("&"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction() {
        let uri: Uri = "/api/1/configs?x=1&auth_token=secret&y=2".parse().unwrap();
        assert_eq!(redacted(&uri), "/api/1/configs?x=1&auth_token=[redacted]&y=2");
        let uri: Uri = "/api/1/user".parse().unwrap();
        assert_eq!(redacted(&uri), "/api/1/user");
    }
}
