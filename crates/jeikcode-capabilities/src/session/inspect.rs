//! Read-only session-to-shard resolver (`jeikcode storage inspect`).
//!
//! Resolves a session ID or keyword (title, `working_dir`, or message quote fallback via
//! `timeline_fts`) to its owning shard file path (`data/shards/sessions-XX.db`). Fixed
//! singleton databases (`catalog.db`, `telemetry.db`, `blobs/meta.db`) and table schemas are
//! intentionally omitted here — they stay documented in `jeikcode storage guide`.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;

const MAX_MATCHES: usize = 20;

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum StorageInspectReport {
    One {
        session_id: String,
        shard: String,
    },
    Many(Vec<SessionMatchItem>),
    Legacy {
        query: String,
        legacy_paths: Vec<String>,
    },
}

#[derive(Debug, Serialize)]
pub struct SessionMatchItem {
    pub session_id: String,
    pub name: String,
    pub shard: String,
}

struct CatalogHit {
    id: String,
    shard_id: i64,
    name: String,
    updated_at_ms: i64,
}

fn io_err(err: impl ToString) -> io::Error {
    io::Error::other(err.to_string())
}

fn open_read_only(path: &Path) -> io::Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(io_err)?;
    let mmap_pragma = if cfg!(windows) {
        "PRAGMA mmap_size = 0;"
    } else {
        "PRAGMA mmap_size = 268435456;"
    };
    let _ = conn.execute_batch(&format!(
        "PRAGMA busy_timeout = 5000; PRAGMA query_only = ON; {mmap_pragma}"
    ));
    Ok(conn)
}

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type IN ('table', 'view') AND name = ?1 LIMIT 1",
        params![table],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

fn shard_path(shards_dir: &Path, shard_id: i64) -> String {
    shards_dir
        .join(format!("sessions-{shard_id:02}.db"))
        .to_string_lossy()
        .to_string()
}

fn map_catalog_hit(row: &rusqlite::Row<'_>) -> rusqlite::Result<CatalogHit> {
    Ok(CatalogHit {
        id: row.get(0)?,
        shard_id: row.get(1)?,
        name: row.get(2)?,
        updated_at_ms: row.get(3)?,
    })
}

fn lookup_catalog_sessions(conn: &Connection, query: &str) -> io::Result<Vec<CatalogHit>> {
    if let Some(hit) = conn
        .query_row(
            "SELECT id, shard_id, name, updated_at_ms FROM sessions WHERE id = ?1 LIMIT 1",
            params![query],
            map_catalog_hit,
        )
        .optional()
        .map_err(io_err)?
    {
        return Ok(vec![hit]);
    }

    if query.chars().count() >= 3 && table_exists(conn, "sessions_fts") {
        let fts_query = format!("\"{}\"", query.replace('"', "\"\""));
        if let Ok(mut stmt) = conn.prepare(
            "SELECT s.id, s.shard_id, s.name, s.updated_at_ms \
             FROM sessions_fts f JOIN sessions s ON s.doc_id = f.rowid \
             WHERE sessions_fts MATCH ?1 AND s.deleted_at_ms IS NULL \
             ORDER BY s.updated_at_ms DESC LIMIT ?2",
        ) {
            if let Ok(rows) =
                stmt.query_map(params![fts_query, MAX_MATCHES as i64], map_catalog_hit)
            {
                let hits: Vec<_> = rows.flatten().collect();
                if !hits.is_empty() {
                    return Ok(hits);
                }
            }
        }
    }

    let id_prefix = format!("{query}%");
    let contains = format!("%{query}%");
    let mut stmt = conn
        .prepare(
            "SELECT id, shard_id, name, updated_at_ms FROM sessions \
             WHERE deleted_at_ms IS NULL \
               AND (id LIKE ?1 OR name LIKE ?2 OR working_dir LIKE ?2) \
             ORDER BY updated_at_ms DESC LIMIT ?3",
        )
        .map_err(io_err)?;
    let hits = stmt
        .query_map(
            params![id_prefix, contains, MAX_MATCHES as i64],
            map_catalog_hit,
        )
        .map_err(io_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(io_err)?;
    Ok(hits)
}

fn search_shards_by_keyword(
    cat_conn: &Connection,
    shards_dir: &Path,
    query: &str,
) -> Vec<CatalogHit> {
    let Ok(entries) = fs::read_dir(shards_dir) else {
        return Vec::new();
    };
    let mut shard_files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("sessions-") && n.ends_with(".db"))
        })
        .collect();
    shard_files.sort();

    let use_fts = query.chars().count() >= 3;
    let fts_query = format!("\"{}\"", query.replace('"', "\"\""));
    let like_pat = format!("%{query}%");
    let mut seen_ids = HashSet::new();

    for path in shard_files {
        let Ok(sh) = open_read_only(&path) else {
            continue;
        };
        if !table_exists(&sh, "timeline_items") {
            continue;
        }
        let ids: Vec<String> = if use_fts && table_exists(&sh, "timeline_fts") {
            sh.prepare(
                "SELECT DISTINCT t.session_id \
                 FROM timeline_fts f JOIN timeline_items t ON t.doc_id = f.rowid \
                 WHERE timeline_fts MATCH ?1 LIMIT ?2",
            )
            .ok()
            .and_then(|mut stmt| {
                stmt.query_map(params![fts_query, MAX_MATCHES as i64], |r| r.get(0))
                    .ok()
                    .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default()
        } else {
            sh.prepare(
                "SELECT DISTINCT session_id FROM timeline_items \
                 WHERE content_text LIKE ?1 \
                    OR COALESCE(reasoning_text, '') LIKE ?1 \
                    OR COALESCE(tool_args_idx, '') LIKE ?1 \
                    OR COALESCE(tool_output_idx, '') LIKE ?1 \
                 LIMIT ?2",
            )
            .ok()
            .and_then(|mut stmt| {
                stmt.query_map(params![like_pat, MAX_MATCHES as i64], |r| r.get(0))
                    .ok()
                    .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default()
        };
        for id in ids {
            seen_ids.insert(id);
        }
    }

    let mut hits = Vec::new();
    for id in seen_ids {
        if let Ok(Some(hit)) = cat_conn
            .query_row(
                "SELECT id, shard_id, name, updated_at_ms FROM sessions \
                 WHERE id = ?1 AND deleted_at_ms IS NULL LIMIT 1",
                params![id],
                map_catalog_hit,
            )
            .optional()
        {
            hits.push(hit);
        }
    }
    hits.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
    hits.truncate(MAX_MATCHES);
    hits
}

pub fn inspect_session_storage(home: &Path, raw_query: &str) -> io::Result<StorageInspectReport> {
    let query = raw_query.trim();
    if query.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "query must not be empty",
        ));
    }

    let data_dir = home.join("data");
    let catalog_db = data_dir.join("catalog.db");
    if !catalog_db.exists() {
        return Ok(StorageInspectReport::Legacy {
            query: query.to_string(),
            legacy_paths: vec![
                home.join("sessions")
                    .join("<project_bucket>")
                    .join(format!("{query}.*"))
                    .to_string_lossy()
                    .to_string(),
                home.join("session-inputs")
                    .join(format!("{query}.jsonl"))
                    .to_string_lossy()
                    .to_string(),
                home.join("session-partials")
                    .join(format!("{query}.*"))
                    .to_string_lossy()
                    .to_string(),
            ],
        });
    }

    let shards_dir = data_dir.join("shards");
    let cat_conn = open_read_only(&catalog_db)?;
    let mut hits = lookup_catalog_sessions(&cat_conn, query)?;
    if hits.is_empty() {
        hits = search_shards_by_keyword(&cat_conn, &shards_dir, query);
    }
    drop(cat_conn);

    if hits.len() == 1 {
        let hit = hits.into_iter().next().expect("checked len == 1");
        return Ok(StorageInspectReport::One {
            session_id: hit.id,
            shard: shard_path(&shards_dir, hit.shard_id),
        });
    }

    let items = hits
        .into_iter()
        .map(|h| SessionMatchItem {
            session_id: h.id,
            name: h.name,
            shard: shard_path(&shards_dir, h.shard_id),
        })
        .collect();
    Ok(StorageInspectReport::Many(items))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::sqlite_engine::ShardedSqliteEngine;

    fn setup_fixture_home() -> (tempfile::TempDir, String, usize) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let engine = ShardedSqliteEngine::open(&data, Some(4)).unwrap();
        let sid = "9f47308b-20db-4c1f-bd2b-b017ccd170dd".to_string();
        let shard_id = engine.shard_idx(&sid);

        engine
            .catalog
            .write_immediate({
                let sid = sid.clone();
                move |tx| {
                    tx.execute(
                        "INSERT INTO sessions (
                            id, shard_id, project_bucket, working_dir, name, origin,
                            preferred_model, turn_count, message_count, has_error, generation,
                            created_at_ms, last_sent_at_ms, updated_at_ms
                        ) VALUES (?1, ?2, 'bucket1', 'E:\\code\\jeikcode', 'Smoke Alpha', 'manual',
                                  'deepseek-v4.1-flash', 2, 10, 0, 1, 1000, 2000, 2000)",
                        params![sid, shard_id as i64],
                    )
                    .map_err(io_err)?;
                    tx.execute(
                        "INSERT INTO sessions (
                            id, shard_id, project_bucket, working_dir, name, origin,
                            preferred_model, turn_count, message_count, has_error, generation,
                            created_at_ms, last_sent_at_ms, updated_at_ms
                        ) VALUES ('other-id', 0, 'bucket1', 'E:\\code\\jeikcode', 'Smoke Beta', 'manual',
                                  'deepseek-v4.1-flash', 1, 2, 0, 1, 900, 1500, 1500)",
                        [],
                    )
                    .map_err(io_err)?;
                    Ok(())
                }
            })
            .unwrap();

        let sid_clone = sid.clone();
        engine
            .shard_at(shard_id)
            .unwrap()
            .write_immediate(move |tx| {
                tx.execute(
                    "INSERT INTO session_heads (id, generation, next_seq, cache_epoch, turn_counter, request_counter, meta_json, updated_at_ms)
                     VALUES (?1, 1, 2, 0, 0, 0, '{}', 2000)",
                    params![sid_clone],
                )
                .map_err(io_err)?;
                tx.execute(
                    "INSERT INTO timeline_items (id, session_id, seq, turn_id, role, item_kind, content_text, created_at_ms)
                     VALUES ('m1', ?1, 1, 1, 'user', 'message', 'unique ghost steer card phrase', 2000)",
                    params![sid_clone],
                )
                .map_err(io_err)?;
                Ok(())
            })
            .unwrap();

        (dir, sid, shard_id)
    }

    #[test]
    fn inspect_returns_only_session_id_and_shard() {
        let (dir, sid, shard_id) = setup_fixture_home();
        let report = inspect_session_storage(dir.path(), &sid).unwrap();
        let val = serde_json::to_value(&report).unwrap();
        let mut keys: Vec<&str> = val
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        assert_eq!(keys, vec!["session_id", "shard"]);
        assert_eq!(val["session_id"], sid);
        assert!(val["shard"]
            .as_str()
            .unwrap()
            .ends_with(&format!("sessions-{shard_id:02}.db")));
    }

    #[test]
    fn inspect_resolves_message_keyword_and_multiple_matches() {
        let (dir, sid, shard_id) = setup_fixture_home();

        let by_quote = inspect_session_storage(dir.path(), "ghost steer card").unwrap();
        let val = serde_json::to_value(&by_quote).unwrap();
        assert_eq!(val["session_id"], sid);
        assert!(val["shard"]
            .as_str()
            .unwrap()
            .ends_with(&format!("sessions-{shard_id:02}.db")));

        let multi = inspect_session_storage(dir.path(), "Smoke").unwrap();
        assert_eq!(
            serde_json::to_value(&multi)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );

        let missing = inspect_session_storage(dir.path(), "nonexistent-xyz").unwrap();
        assert_eq!(
            serde_json::to_value(&missing).unwrap(),
            serde_json::json!([])
        );
    }

    #[test]
    fn inspect_reports_legacy_when_catalog_absent() {
        let dir = tempfile::tempdir().unwrap();
        let report = inspect_session_storage(dir.path(), "abc").unwrap();
        assert!(matches!(report, StorageInspectReport::Legacy { .. }));
    }
}
