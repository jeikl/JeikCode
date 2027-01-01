//! Stage 5C HTTP control endpoints for legacy-to-SQLite storage migration, archive cleanup,
//! permanent dismissal, and one-click rollback.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use jeikcode_capabilities::session::storage_migration::set_progress_detail;
use jeikcode_capabilities::session::{
    clean_legacy_archives, collect_storage_status, execute_rollback_to_legacy,
    mark_reset_client_cache, set_migration_dismissed, set_progress, take_reset_client_cache,
    try_begin_migration_operation, MigrationBusyMarkerGuard, StorageMigrationProgress,
};
use jeikcode_config::Config;

use crate::{spawn_blocking_isolated, AppState};

#[cfg(not(test))]
fn run_migration_in_subprocess(home: &std::path::Path) -> std::io::Result<()> {
    use std::io::{BufRead, BufReader, Read};
    use std::process::{Command, Stdio};

    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg("__migrate_storage")
        .arg("--home")
        .arg(home)
        .env("JEIKCODE_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn()?;
    let mut last_error: Option<String> = None;
    let stderr_handle = child.stderr.take().map(|mut err_pipe| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = err_pipe.read_to_string(&mut buf);
            buf
        })
    });
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(prog) = serde_json::from_str::<StorageMigrationProgress>(&line) {
                if prog.reset_client_cache {
                    mark_reset_client_cache();
                }
                if let Some(err) = prog.error.clone() {
                    last_error = Some(err);
                }
                set_progress_detail(
                    &prog.phase,
                    prog.percent_exact,
                    prog.current,
                    prog.total,
                    &prog.message,
                    prog.busy,
                    prog.error,
                );
            }
        }
    }
    let status = child.wait()?;
    let stderr_text = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if status.success() {
        Ok(())
    } else if let Some(err) = last_error {
        Err(std::io::Error::new(std::io::ErrorKind::Other, err))
    } else {
        let detail = stderr_text.trim();
        let msg = if detail.is_empty() {
            format!("migration subprocess exited with status {status}")
        } else {
            let tail: String = detail
                .chars()
                .rev()
                .take(400)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            format!("migration subprocess failed ({status}): {tail}")
        };
        Err(std::io::Error::new(std::io::ErrorKind::Other, msg))
    }
}

#[cfg(test)]
fn run_migration_in_subprocess(home: &std::path::Path) -> std::io::Result<()> {
    jeikcode_capabilities::session::execute_legacy_to_sqlite_migration(home).map(|_| ())
}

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
    if !try_begin_migration_operation("scan", 1, "Starting migration") {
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
    let home = Config::config_dir();
    let marker_guard = MigrationBusyMarkerGuard::acquire(&home);
    let _ = tokio::task::spawn_blocking(move || {
        let _marker_guard = marker_guard;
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
        if let Err(err) = run_migration_in_subprocess(&home) {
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
    let home = Config::config_dir();
    let _marker_guard = MigrationBusyMarkerGuard::acquire(&home);
    let res = spawn_blocking_isolated(move || execute_rollback_to_legacy(&home)).await;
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
