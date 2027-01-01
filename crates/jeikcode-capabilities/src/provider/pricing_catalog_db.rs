//! SQLite primary-key backing index (`models-dev.db`) for `pricing_catalog`.
//!
//! Keeps single-model lookups for unseen providers/models at O(1) disk reads
//! (`< 0.1 ms`, zero 13 MB JSON parse spikes) while staying strictly gated on
//! `feature = "codeintel"` so `--features "provider,tools"` builds stay light.

use super::{
    family_key, normalize_api_url, replace_cache_file, CapabilityIndex, CatalogCapabilities,
    CatalogPricing,
};
use jeikcode_config::config::model_metadata::{canonical_provider_id, ModelCatalog, ModelRoute};
use jeikcode_config::config::provider_preset::normalize_model_id_for_catalog;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

const DB_SCHEMA_VERSION: &str = "1";

struct DbModelRow {
    provider_raw_id: String,
    pricing_json: Option<String>,
    caps_json: Option<String>,
    routes_json: String,
    recommended_proto: Option<String>,
}

fn open_readonly(db_path: &Path) -> Option<Connection> {
    if !db_path.is_file() {
        return None;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(db_path, flags).ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(250));
    Some(conn)
}

fn stamp_strings(stamp: (Option<u128>, u64)) -> (String, String) {
    (
        stamp.0.map(|n| n.to_string()).unwrap_or_default(),
        stamp.1.to_string(),
    )
}

fn conn_stamp_matches(conn: &Connection, stamp: (Option<u128>, u64)) -> bool {
    let (want_mod, want_len) = stamp_strings(stamp);
    let get = |key: &str| -> Option<String> {
        conn.query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .ok()
    };
    get("schema_version").as_deref() == Some(DB_SCHEMA_VERSION)
        && get("modified_nanos").as_deref() == Some(want_mod.as_str())
        && get("source_len").as_deref() == Some(want_len.as_str())
}

pub(super) fn db_stamp_matches(db_path: &Path, stamp: (Option<u128>, u64)) -> bool {
    open_readonly(db_path).is_some_and(|conn| conn_stamp_matches(&conn, stamp))
}

/// Atomically build `models-dev.db` from a parsed `ModelCatalog` and its voted `CapabilityIndex`.
pub(super) fn build_db_atomic(
    db_path: &Path,
    catalog: &ModelCatalog,
    capabilities: &CapabilityIndex,
    stamp: (Option<u128>, u64),
) -> bool {
    let Some(parent) = db_path.parent() else {
        return false;
    };
    if fs::create_dir_all(parent).is_err() {
        return false;
    }
    let tmp_path = db_path.with_file_name(format!(
        "models-dev.db.{}.{}.tmp",
        std::process::id(),
        stamp.1
    ));
    let _ = fs::remove_file(&tmp_path);

    let ok = (|| -> rusqlite::Result<()> {
        let mut conn = Connection::open(&tmp_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=DELETE;
             PRAGMA synchronous=OFF;
             CREATE TABLE meta (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             CREATE TABLE provider_aliases (
                 alias        TEXT PRIMARY KEY,
                 provider_key TEXT NOT NULL
             );
             CREATE TABLE provider_models (
                 provider_key       TEXT NOT NULL,
                 provider_raw_id    TEXT NOT NULL,
                 model_key          TEXT NOT NULL,
                 model_id           TEXT NOT NULL,
                 canonical_model_id TEXT,
                 pricing_json       TEXT,
                 caps_json          TEXT,
                 routes_json        TEXT NOT NULL,
                 recommended_proto  TEXT,
                 PRIMARY KEY (provider_key, model_key)
             );
             CREATE TABLE capability_votes (
                 model_key TEXT PRIMARY KEY,
                 caps_json TEXT NOT NULL
             );
             CREATE TABLE family_levels (
                 family_key  TEXT PRIMARY KEY,
                 levels_json TEXT NOT NULL
             );",
        )?;

        let tx = conn.transaction()?;
        {
            let mut stmt_meta =
                tx.prepare_cached("INSERT INTO meta (key, value) VALUES (?1, ?2)")?;
            let (mod_str, len_str) = stamp_strings(stamp);
            stmt_meta.execute(params!["schema_version", DB_SCHEMA_VERSION])?;
            stmt_meta.execute(params!["modified_nanos", mod_str])?;
            stmt_meta.execute(params!["source_len", len_str])?;

            let mut stmt_alias_primary = tx.prepare_cached(
                "INSERT OR REPLACE INTO provider_aliases (alias, provider_key) VALUES (?1, ?2)",
            )?;
            let mut stmt_alias_fallback = tx.prepare_cached(
                "INSERT OR IGNORE INTO provider_aliases (alias, provider_key) VALUES (?1, ?2)",
            )?;
            let mut stmt_model = tx.prepare_cached(
                "INSERT INTO provider_models (
                     provider_key, provider_raw_id, model_key, model_id, canonical_model_id,
                     pricing_json, caps_json, routes_json, recommended_proto
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;

            let mut provider_keys: Vec<&String> = catalog.providers.keys().collect();
            provider_keys.sort();
            for pkey in &provider_keys {
                let provider = &catalog.providers[*pkey];
                stmt_alias_primary.execute(params![pkey.as_str(), pkey.as_str()])?;
                stmt_alias_fallback.execute(params![provider.id.as_str(), pkey.as_str()])?;

                let mut model_keys: Vec<&String> = provider.models.keys().collect();
                model_keys.sort();
                for mkey in model_keys {
                    let model = &provider.models[mkey];
                    let pricing_json = model
                        .pricing
                        .as_ref()
                        .map(|p| CatalogPricing {
                            input_per_million: p.input_per_million,
                            output_per_million: p.output_per_million,
                            cached_input_per_million: p.cached_input_per_million,
                        })
                        .and_then(|p| serde_json::to_string(&p).ok());
                    let caps_json =
                        serde_json::to_string(&CatalogCapabilities::from_metadata(model)).ok();
                    let routes_json =
                        serde_json::to_string(&model.routes).unwrap_or_else(|_| "[]".to_string());
                    stmt_model.execute(params![
                        pkey.as_str(),
                        provider.id.as_str(),
                        mkey.as_str(),
                        model.id.as_str(),
                        model.canonical_model_id.as_deref(),
                        pricing_json,
                        caps_json,
                        routes_json,
                        model.recommended_protocol.as_deref(),
                    ])?;
                }
            }

            let mut stmt_vote = tx.prepare_cached(
                "INSERT INTO capability_votes (model_key, caps_json) VALUES (?1, ?2)",
            )?;
            for (model_key, caps) in &capabilities.models {
                if let Ok(json) = serde_json::to_string(caps) {
                    stmt_vote.execute(params![model_key.as_str(), json])?;
                }
            }

            let mut stmt_family = tx.prepare_cached(
                "INSERT INTO family_levels (family_key, levels_json) VALUES (?1, ?2)",
            )?;
            for (fkey, fam) in &capabilities.families {
                if let Ok(json) = serde_json::to_string(&fam.levels) {
                    stmt_family.execute(params![fkey.as_str(), json])?;
                }
            }
        }
        tx.commit()?;

        conn.execute_batch(
            "CREATE INDEX idx_pm_provider_model_id ON provider_models(provider_key, model_id);
             CREATE INDEX idx_pm_provider_canonical ON provider_models(provider_key, canonical_model_id)
                 WHERE canonical_model_id IS NOT NULL;
             CREATE INDEX idx_pm_model_id ON provider_models(model_id);
             CREATE INDEX idx_pm_canonical ON provider_models(canonical_model_id)
                 WHERE canonical_model_id IS NOT NULL;",
        )?;
        Ok(())
    })();

    if ok.is_ok() {
        replace_cache_file(&tmp_path, db_path);
        db_path.is_file()
    } else {
        let _ = fs::remove_file(&tmp_path);
        false
    }
}

fn row_from_stmt(row: &rusqlite::Row<'_>) -> rusqlite::Result<DbModelRow> {
    Ok(DbModelRow {
        provider_raw_id: row.get(0)?,
        pricing_json: row.get(1)?,
        caps_json: row.get(2)?,
        routes_json: row.get(3)?,
        recommended_proto: row.get(4)?,
    })
}

fn find_provider_key(conn: &Connection, provider_id: &str) -> Option<String> {
    let id = canonical_provider_id(provider_id);
    conn.query_row(
        "SELECT provider_key FROM provider_aliases WHERE alias = ?1",
        params![id],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn find_model_in_provider(
    conn: &Connection,
    provider_key: &str,
    model_id: &str,
) -> Option<DbModelRow> {
    const BY_KEY: &str =
        "SELECT provider_raw_id, pricing_json, caps_json, routes_json, recommended_proto
                          FROM provider_models WHERE provider_key = ?1 AND model_key = ?2 LIMIT 1";
    const BY_ID: &str =
        "SELECT provider_raw_id, pricing_json, caps_json, routes_json, recommended_proto
                         FROM provider_models WHERE provider_key = ?1 AND model_id = ?2 LIMIT 1";
    const BY_CANON: &str = "SELECT provider_raw_id, pricing_json, caps_json, routes_json, recommended_proto
                            FROM provider_models WHERE provider_key = ?1 AND canonical_model_id = ?2 LIMIT 1";
    for sql in [BY_KEY, BY_ID, BY_CANON] {
        if let Ok(Some(row)) = conn
            .query_row(sql, params![provider_key, model_id], row_from_stmt)
            .optional()
        {
            return Some(row);
        }
    }
    None
}

fn routes_match_url(routes_json: &str, normalized_url: &str) -> bool {
    let Ok(routes) = serde_json::from_str::<Vec<ModelRoute>>(routes_json) else {
        return false;
    };
    routes
        .iter()
        .any(|route| normalize_api_url(&route.base_url).as_deref() == Some(normalized_url))
}

fn query_exact_model(
    conn: &Connection,
    provider_id: &str,
    base_url: &str,
    model_id: &str,
) -> Option<DbModelRow> {
    let requested_url = if base_url.trim().is_empty() {
        None
    } else {
        Some(normalize_api_url(base_url)?)
    };
    if let Some(pkey) = find_provider_key(conn, provider_id) {
        let row = find_model_in_provider(conn, &pkey, model_id)?;
        if let Some(url) = requested_url {
            let routes: Vec<ModelRoute> = serde_json::from_str(&row.routes_json).ok()?;
            if !routes.is_empty()
                && !routes
                    .iter()
                    .any(|route| normalize_api_url(&route.base_url).as_ref() == Some(&url))
            {
                return None;
            }
        }
        return Some(row);
    }

    // 未知/自定义 provider_id 仅在官方 API URL 唯一命中单个 provider 时才借用其元数据。
    let url = requested_url?;
    let mut stmt = conn
        .prepare(
            "SELECT provider_raw_id, pricing_json, caps_json, routes_json, recommended_proto
             FROM provider_models
             WHERE model_id = ?1 OR canonical_model_id = ?1",
        )
        .ok()?;
    let rows = stmt.query_map(params![model_id], row_from_stmt).ok()?;
    let mut matches = HashSet::new();
    let mut found = None;
    for row in rows.flatten() {
        if routes_match_url(&row.routes_json, &url) && matches.insert(row.provider_raw_id.clone()) {
            if found.is_some() {
                return None;
            }
            found = Some(row);
        }
    }
    found
}

/// Returns `Some(result)` when `models-dev.db` matches `stamp` and answered the query,
/// or `None` when the DB is missing/stale and the caller should fall back to JSON parsing.
pub(super) fn lookup_pricing(
    db_path: &Path,
    stamp: (Option<u128>, u64),
    provider_id: &str,
    base_url: &str,
    model_id: &str,
) -> Option<Option<CatalogPricing>> {
    let conn = open_readonly(db_path)?;
    if !conn_stamp_matches(&conn, stamp) {
        return None;
    }
    let price = query_exact_model(&conn, provider_id, base_url, model_id)
        .and_then(|row| row.pricing_json)
        .and_then(|json| serde_json::from_str::<CatalogPricing>(&json).ok());
    Some(price)
}

pub(super) fn lookup_capabilities(
    db_path: &Path,
    stamp: (Option<u128>, u64),
    provider_id: &str,
    base_url: &str,
    model_id: &str,
) -> Option<(Option<CatalogCapabilities>, Option<Vec<String>>)> {
    let conn = open_readonly(db_path)?;
    if !conn_stamp_matches(&conn, stamp) {
        return None;
    }
    let exact = query_exact_model(&conn, provider_id, base_url, model_id)
        .and_then(|row| row.caps_json)
        .and_then(|json| serde_json::from_str::<CatalogCapabilities>(&json).ok());

    let metadata = exact.or_else(|| {
        let key = normalize_model_id_for_catalog(model_id);
        let fetch = |k: &str| -> Option<CatalogCapabilities> {
            conn.query_row(
                "SELECT caps_json FROM capability_votes WHERE model_key = ?1",
                params![k],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str(&json).ok())
        };
        if let Some(hit) = fetch(&key) {
            return Some(hit);
        }
        let parts: Vec<_> = key.split('-').collect();
        for start in 1..parts.len() {
            let candidate = parts[start..].join("-");
            if let Some(hit) = fetch(&candidate) {
                return Some(hit);
            }
        }
        None
    });

    let norm_key = normalize_model_id_for_catalog(model_id);
    let fkey = family_key(&norm_key);
    let family_levels = conn
        .query_row(
            "SELECT levels_json FROM family_levels WHERE family_key = ?1",
            params![fkey],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
        .and_then(|json| serde_json::from_str::<Vec<String>>(&json).ok());

    Some((metadata, family_levels))
}

pub(super) fn lookup_recommended_route(
    db_path: &Path,
    stamp: (Option<u128>, u64),
    provider_id: &str,
    base_url: &str,
    model_id: &str,
) -> Option<Option<ModelRoute>> {
    let conn = open_readonly(db_path)?;
    if !conn_stamp_matches(&conn, stamp) {
        return None;
    }
    let row = find_provider_key(&conn, provider_id)
        .and_then(|pkey| find_model_in_provider(&conn, &pkey, model_id))
        .or_else(|| query_exact_model(&conn, provider_id, base_url, model_id));
    let route = row.and_then(|row| {
        let protocol = row.recommended_proto?;
        let routes: Vec<ModelRoute> = serde_json::from_str(&row.routes_json).ok()?;
        routes.into_iter().find(|r| r.protocol == protocol)
    });
    Some(route)
}
