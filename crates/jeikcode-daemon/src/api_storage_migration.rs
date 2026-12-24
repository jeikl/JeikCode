//! Stage 5C HTTP control endpoints for legacy-to-SQLite storage migration, archive cleanup,
//! permanent dismissal, and one-click rollback.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use jeikcode_capabilities::session::{
    clean_legacy_archives, collect_storage_status, execute_legacy_to_sqlite_migration,
    execute_rollback_to_legacy, set_migration_dismissed, set_progress, take_reset_client_cache,
    try_begin_migration_operation,
};
use jeikcode_config::Config;

use crate::{spawn_blocking_isolated, AppState};

pub fn register_storage_migration_routes(router: Router<AppState>) -> Router<AppState> {
    router
        .route("/api/system/storage-status", get(get_storage_status))
        .route("/api/system/storage-migrate", post(start_storage_migration))
        .route("/api/system/storage-rollback", post(start_storage_rollback))
        .route("/api/system/storage-dismiss", post(dismiss_storage_prompt))
        .route(
            "/api/system/storage-archive-clean",
            post(clean_storage_archives),
        )
}

async fn get_storage_status() -> Response {
    let status = spawn_blocking_isolated(|| {
        let mut snap = collect_storage_status(&Config::config_dir());
        snap.progress.reset_client_cache = take_reset_client_cache();
        snap
    })
    .await;
    match status {
        Ok(snap) => (StatusCode::OK, Json(snap)).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn start_storage_migration(State(state): State<AppState>) -> Response {
    let status = collect_storage_status(&Config::config_dir());
    if !status.runtime_ready {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({
                "code": "RUNTIME_NOT_READY",
                "error": "SQLite runtime storage adapter is not enabled in this build",
            })),
        )
            .into_response();
    }
    if !try_begin_migration_operation("scan", 5, "Starting migration") {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "migration already in progress" })),
        )
            .into_response();
    }
    if state.active_chats.active_operation_count() > 0 {
        set_progress("idle", 0, "", false, None);
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "code": "ACTIVE_TURNS",
                "error": "stop active chats before migrating storage",
            })),
        )
            .into_response();
    }
    let _ = tokio::task::spawn_blocking(|| {
        struct BusyResetGuard(bool);
        impl Drop for BusyResetGuard {
            fn drop(&mut self) {
                if !self.0 {
                    set_progress(
                        "error",
                        0,
                        "Migration aborted",
                        false,
                        Some("migration task panicked".into()),
                    );
                }
            }
        }
        let mut guard = BusyResetGuard(false);
        let home = Config::config_dir();
        if let Err(err) = execute_legacy_to_sqlite_migration(&home) {
            tracing::error!(
                target: "jeikcode::storage_migration",
                error = %err,
                "legacy-to-SQLite migration failed"
            );
            set_progress("error", 0, "Migration failed", false, Some(err.to_string()));
        }
        guard.0 = true;
    });
    (
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "started": true })),
    )
        .into_response()
}

async fn start_storage_rollback(State(state): State<AppState>) -> Response {
    if !try_begin_migration_operation("rollback", 10, "Starting rollback") {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "storage operation already in progress" })),
        )
            .into_response();
    }
    if state.active_chats.active_operation_count() > 0 {
        set_progress("idle", 0, "", false, None);
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "code": "ACTIVE_TURNS",
                "error": "stop active chats before rolling back storage",
            })),
        )
            .into_response();
    }
    let res = spawn_blocking_isolated(|| execute_rollback_to_legacy(&Config::config_dir())).await;
    match res {
        Ok(Ok(())) => (
            StatusCode::OK,
            Json(serde_json::json!({ "rolledBack": true, "resetClientCache": true })),
        )
            .into_response(),
        Ok(Err(err)) => {
            set_progress("error", 0, "Rollback failed", false, Some(err.to_string()));
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": err.to_string() })),
            )
                .into_response()
        }
        Err(err) => {
            set_progress("error", 0, "Rollback failed", false, Some(err.to_string()));
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": err.to_string() })),
            )
                .into_response()
        }
    }
}

async fn dismiss_storage_prompt() -> Response {
    let res =
        spawn_blocking_isolated(|| set_migration_dismissed(&Config::config_dir(), true)).await;
    match res {
        Ok(Ok(())) => (
            StatusCode::OK,
            Json(serde_json::json!({ "dismissed": true })),
        )
            .into_response(),
        Ok(Err(err)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn clean_storage_archives() -> Response {
    let res = spawn_blocking_isolated(|| clean_legacy_archives(&Config::config_dir())).await;
    match res {
        Ok(Ok(freed_bytes)) => (
            StatusCode::OK,
            Json(serde_json::json!({ "freedBytes": freed_bytes })),
        )
            .into_response(),
        Ok(Err(err)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}
