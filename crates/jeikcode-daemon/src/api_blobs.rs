//! Immutable content-addressed blob HTTP route (`GET /api/blobs/:sha256`).
//!
//! Serves deduplicated images and artifacts from `$JEIKCODE_HOME/data/blobs/` with long-lived
//! `immutable` cache headers and `If-None-Match` 304 support so WebUI never re-downloads inline
//! base64 payloads on every session switch or refresh.

use axum::body::Body;
use axum::extract::Path;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use jeikcode_capabilities::session::{is_valid_sha256, GlobalBlobStore};

use crate::{spawn_blocking_isolated, AppState};

pub fn register_blob_routes(router: Router<AppState>) -> Router<AppState> {
    router.route("/api/blobs/:sha256", get(get_blob))
}

async fn get_blob(Path(sha256): Path<String>, headers: HeaderMap) -> Response {
    if !is_valid_sha256(&sha256) {
        return (StatusCode::BAD_REQUEST, "invalid blob digest").into_response();
    }
    let etag = format!("\"{sha256}\"");
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|raw| raw.trim() == etag || raw.trim() == sha256)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::NOT_MODIFIED.into_response());
    }

    let digest = sha256.clone();
    let fetched = spawn_blocking_isolated(move || {
        let store = GlobalBlobStore::open_default().ok()?;
        store.get_typed(&digest).ok().flatten()
    })
    .await;

    match fetched {
        Ok(Some((bytes, media_type))) => {
            let ct = media_type
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| "application/octet-stream".to_string());
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, ct)
                .header(header::ETAG, etag)
                .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
                .header("X-Content-Type-Options", "nosniff")
                .body(Body::from(bytes))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Ok(None) => (StatusCode::NOT_FOUND, "blob not found").into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "blob read failed").into_response(),
    }
}
