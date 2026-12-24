//! `jeikcode storage guide` — emit the read-only AI lookup map for storage layout.
//!
//! Outputs exact SQLite paths, table/column names, `session_docs.doc_kind` values,
//! shard routing formula, zstd framing, cross-DB join keys, and pitfalls without
//! scanning session data or opening any database. Output stays in native English
//! so AI agents can consume it directly without translation noise.

use std::fs;
use std::path::Path;

use anyhow::Result;
use clap::Subcommand;
use serde::Serialize;

const ZSTD_MAGIC_TEXT: &str = "JEIKCODE-ZSTD-V1\\0";
const DEFAULT_SHARD_COUNT: usize = 8;

#[derive(Subcommand)]
pub enum StorageCli {
    /// Print the AI lookup map (which file, table, key, and columns to read per scenario).
    Guide {
        /// Emit structured JSON instead of Markdown.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Serialize)]
struct ScenarioEntry {
    scenario: &'static str,
    file: &'static str,
    table: &'static str,
    filter_key: &'static str,
    columns: &'static str,
    notes: &'static str,
}

#[derive(Debug, Serialize)]
struct DocKindEntry {
    doc_kind: &'static str,
    legacy_path: &'static str,
    purpose: &'static str,
}

#[derive(Debug, Serialize)]
struct StorageLayoutSnapshot {
    home_dir: String,
    data_dir: String,
    storage_mode: &'static str,
    shard_count: usize,
    shard_files: Vec<String>,
}

#[derive(Debug, Serialize)]
struct StorageGuidePayload {
    schema_version: u32,
    home_dir: String,
    data_dir: String,
    storage_mode: &'static str,
    shard_count: usize,
    shard_files: Vec<String>,
    read_only_rules: &'static [&'static str],
    zstd_framing: &'static str,
    shard_formula: &'static str,
    steps: &'static [&'static str],
    scenarios: Vec<ScenarioEntry>,
    session_doc_kinds: Vec<DocKindEntry>,
    join_keys: &'static [&'static str],
    pitfalls: &'static [&'static str],
    multi_match_contract: &'static str,
    quick_query_node: &'static str,
    screenshot_search_node: &'static str,
}

pub fn handle_storage(cmd: &StorageCli) -> Result<()> {
    match cmd {
        StorageCli::Guide { json } => {
            let home = jeikcode_config::Config::config_dir();
            let payload = build_guide(&home);
            if *json {
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                print!("{}", render_markdown(&payload));
            }
            Ok(())
        }
    }
}

fn detect_storage_layout(home: &Path) -> StorageLayoutSnapshot {
    let data_dir = home.join("data");
    let has_catalog = data_dir.join("catalog.db").exists();
    let env_override = std::env::var("JEIKCODE_STORAGE_ENGINE")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase());
    let marker_done = fs::read(data_dir.join("new_session_done"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|val| val.get("done").and_then(|v| v.as_bool()))
        == Some(true);
    let storage_mode = match env_override.as_deref() {
        Some("sqlite") => "sqlite",
        Some("legacy") => "legacy",
        _ if has_catalog && marker_done => "sqlite",
        _ if has_catalog => "sqlite_initializing",
        _ => "legacy",
    };

    let mut shard_files = Vec::new();
    if let Ok(entries) = fs::read_dir(data_dir.join("shards")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("sessions-") && name.ends_with(".db") {
                shard_files.push(name);
            }
        }
    }
    shard_files.sort();
    let shard_count = if shard_files.is_empty() {
        DEFAULT_SHARD_COUNT
    } else {
        shard_files.len()
    };

    StorageLayoutSnapshot {
        home_dir: home.to_string_lossy().to_string(),
        data_dir: data_dir.to_string_lossy().to_string(),
        storage_mode,
        shard_count,
        shard_files,
    }
}

fn build_guide(home: &Path) -> StorageGuidePayload {
    let layout = detect_storage_layout(home);
    StorageGuidePayload {
        schema_version: 1,
        home_dir: layout.home_dir,
        data_dir: layout.data_dir,
        storage_mode: layout.storage_mode,
        shard_count: layout.shard_count,
        shard_files: layout.shard_files,
        read_only_rules: &[
            "Always open SQLite files read-only (`{ readOnly: true }` or `?mode=ro`).",
            "Never delete `*.db-wal` or `*.db-shm` files while SQLite WAL mode is active.",
            "Never recursively scan `data/blobs/00..ff/`; query `data/blobs/meta.db` instead.",
        ],
        zstd_framing: "If payload starts with `JEIKCODE-ZSTD-V1\\0` (17 bytes), skip 17 + 8 \
                       bytes (uint64_le raw length) and zstd-decompress the remainder; otherwise \
                       the bytes are plain JSON/JSONL/raw content.",
        shard_formula: "FNV-1a-64(session_id_utf8) % shard_count \
                        (offset=0xcbf29ce484222325, prime=0x100000001b3); \
                        shard file is `data/shards/sessions-XX.db` (2-digit zero-padded).",
        steps: &[
            "1. Query `data/catalog.db` (`sessions` or `sessions_fts`) for `id`, `shard_id`, \
             `project_bucket`, and `working_dir`.",
            "2. Open only the single shard `data/shards/sessions-XX.db` matching `shard_id`.",
            "3. Query `data/telemetry.db` for timings, retries, errors, eval deltas, and model \
             switches.",
            "4. Query `data/blobs/meta.db` (`blobs_meta` + `blob_refs`) for images, tool \
             artifacts, and eval bundles.",
        ],
        scenarios: scenario_entries(),
        session_doc_kinds: doc_kind_entries(),
        join_keys: &[
            "`session_id` (`trace_spans.root_session_id` for telemetry spans; \
             `trace_spans.agent_run_id` for subagent runs)",
            "`turn_id` + `call_id` / `event_id` / `part_id` (links `trace_spans`, \
             `timeline_parts`, and `display_log`)",
            "`context_bundle_sha256` (links `eval_round_deltas` to `blobs_meta.sha256`)",
        ],
        pitfalls: &[
            "`trace_spans` keys sessions by `root_session_id` (and `agent_run_id`), NOT \
             `session_id`.",
            "`catalog.db` (`sessions_fts`) only indexes title and `working_dir`, NOT message \
             bodies. To locate a session from a screenshot/chat quote, query `timeline_fts` / \
             `timeline_items` across all `data/shards/sessions-*.db` shards.",
            "`session_inputs` and `stream_checkpoints` tables are reserved/unused DDL; active \
             writes live in `session_docs` (`inputs`, `partial`, `partial_archived`, \
             `snapshot_inflight`, `pending_permission`, `rewind`, `rewind_txn`, `todo`, `tasks`, \
             `precompact`).",
            "`timeline_items` does not index `notice_*` columns separately in schema v2 (v3+ \
             adds `notice_kind` and `severity`); decode `session_docs` (`doc_kind = 'display_log'`) \
             for full system notice cards.",
            "Per-round `thinking_budget` (when set) is recorded inside \
             `eval_round_deltas.options_json.thinking_budget` (older rows only have the latest \
             value in `session_heads.meta_json.thinking_budget`).",
            "If a `blob:<sha256>` file is missing, check `blobs_meta.unpinned_at_ms` and \
             `blob_refs` (24-hour unpin grace window before GC).",
        ],
        multi_match_contract: "When a title, keyword, or message snippet matches multiple \
                               sessions, return a JSON array of compact session outline objects \
                               (`id`, `shard_id`, `name`, `working_dir`, `turn_count`, \
                               `message_count`, `updated_at_ms`, `hit_count`, `sample_matches[]`) \
                               sorted by `updated_at_ms DESC` — never pick one silently.",
        quick_query_node: QUICK_QUERY_NODE,
        screenshot_search_node: SCREENSHOT_SEARCH_NODE,
    }
}

fn scenario_entries() -> Vec<ScenarioEntry> {
    vec![
        ScenarioEntry {
            scenario: "Find session by id, title, or project",
            file: "data/catalog.db",
            table: "sessions / sessions_fts",
            filter_key: "id | name | working_dir",
            columns: "id, shard_id, project_bucket, working_dir, name, origin, parent_id, \
                      preferred_model, turn_count, message_count, has_error, generation, \
                      created_at_ms, last_sent_at_ms, updated_at_ms, deleted_at_ms",
            notes: "Use FTS5 for >=3-char phrases; fallback to LIKE for <3 chars.",
        },
        ScenarioEntry {
            scenario: "Find session from screenshot or historical message quote",
            file: "data/shards/sessions-00..XX.db + data/catalog.db",
            table: "timeline_fts + timeline_items (+ catalog.sessions)",
            filter_key: "content_text | reasoning_text | tool_args_idx",
            columns: "session_id, seq, turn_id, role, created_at_ms, substr(content_text, 1, 160)",
            notes: "Quote >=3-char phrase in `timeline_fts MATCH '\"phrase\"'` (trigram); use \
                    LIKE for <3 chars. Live `display_log` sync leaves `tool_output_idx` NULL and \
                    indexes only the first tool call; read `session_docs('display_log')` for full \
                    tool calls/outputs. Group hits by `session_id`, enrich via `catalog.db`, and \
                    return a JSON array of session outline objects when multiple sessions match.",
        },
        ScenarioEntry {
            scenario: "Global app/sidebar/git/MCP state",
            file: "data/catalog.db",
            table: "kv_state",
            filter_key: "namespace, key",
            columns: "namespace, key, value_json",
            notes: "Namespaces: app, sidebar, git_binding, git_poll, mcp_trust.",
        },
        ScenarioEntry {
            scenario: "Session head, epoch, and sequence",
            file: "data/shards/sessions-XX.db",
            table: "session_heads",
            filter_key: "id",
            columns: "generation, next_seq, cache_epoch, turn_counter, request_counter, \
                      meta_json, updated_at_ms",
            notes: "Monotonic fencing epoch (`generation`) and sequence cursor (`next_seq`).",
        },
        ScenarioEntry {
            scenario: "Backend model context (latest snapshot)",
            file: "data/shards/sessions-XX.db",
            table: "context_snapshots",
            filter_key: "session_id",
            columns: "cache_epoch, payload_blob, updated_at_ms",
            notes: "Zstd-framed SessionSnapshot (legacy `.snapshot`).",
        },
        ScenarioEntry {
            scenario: "Per-round API params and message deltas",
            file: "data/telemetry.db",
            table: "eval_round_deltas",
            filter_key: "session_id",
            columns: "eval_seq, turn_id, round_index, provider, model, provider_model, \
                      options_json, context_bundle_sha256, total_non_sys_msgs, prefix_keep, \
                      messages_delta_blob, response_msg_blob, ttft_ms, reasoning_elapsed_ms, \
                      elapsed_ms, tokens_in, tokens_cached, tokens_out, used_tokens, \
                      ctx_window, utilization, finish_reason, rewound",
            notes: "Join `context_bundle_sha256` into `blobs/meta.db` for static system/tools.",
        },
        ScenarioEntry {
            scenario: "Frontend display log, reasoning, tools, yellow notices",
            file: "data/shards/sessions-XX.db",
            table: "session_docs",
            filter_key: "session_id, doc_kind = 'display_log'",
            columns: "payload_blob, raw_len, updated_at_ms",
            notes: "Lossless JSONL preserving content, reasoning, tool_calls, and \
                    notice_kind/severity/status/event_id/part_id/anchor_*/system_event.",
        },
        ScenarioEntry {
            scenario: "Fast text search without zstd decoding",
            file: "data/shards/sessions-XX.db",
            table: "timeline_items / timeline_fts",
            filter_key: "session_id",
            columns: "seq, turn_id, role, item_kind, audience, content_text, reasoning_text, \
                      tool_name, tool_args_idx, tool_output_idx, stop_reason, is_error, \
                      elapsed_ms, notice_kind, severity",
            notes: "Use `timeline_fts` for >=3 chars, `LIKE` for <3 chars; v3 shards index \
                    `notice_kind`/`severity` directly.",
        },
        ScenarioEntry {
            scenario: "Request origin, inflight checkpoint, inputs, partial, permission",
            file: "data/shards/sessions-XX.db",
            table: "session_docs",
            filter_key: "session_id, doc_kind",
            columns: "doc_kind, payload_blob, raw_len, updated_at_ms",
            notes: "Check `request`, `snapshot_inflight`, `inputs`, `partial`, \
                    `partial_archived`, `pending_permission`.",
        },
        ScenarioEntry {
            scenario: "Compaction log and archived outputs",
            file: "data/shards/sessions-XX.db + data/blobs/meta.db",
            table: "session_docs + blobs_meta + blob_refs",
            filter_key: "session_id / owner_id",
            columns: "display_log notices; blobs_meta(kind='tool_artifact', pinned, \
                      unpinned_at_ms)",
            notes: "System notice cards live in `display_log`; archived payloads live in blobs.",
        },
        ScenarioEntry {
            scenario: "Precompaction hot cache",
            file: "data/shards/sessions-XX.db",
            table: "session_docs",
            filter_key: "session_id, doc_kind = 'precompact'",
            columns: "payload_blob, raw_len, updated_at_ms",
            notes: "Legacy `.precompact.json` moved into SQLite; deleted once consumed or stale.",
        },
        ScenarioEntry {
            scenario: "Tool timings, TTFT, retries, backoff, HTTP errors",
            file: "data/telemetry.db",
            table: "trace_spans / trace_errors_fts",
            filter_key: "root_session_id (or agent_run_id)",
            columns: "kind, name, turn_id, round_index, call_id, event_id, part_id, \
                      parent_call_id, started_at_ms, first_token_ms, reasoning_elapsed_ms, \
                      ended_at_ms, duration_ms, switch_ms, approval_wait_ms, status, \
                      error_kind, error_message, http_status, retry_attempt, backoff_ms, \
                      target_resource, repaired_args, truncated, result_bytes, \
                      is_repeat_failure, stop_reason, rewound, tokens_in, tokens_out, \
                      tokens_cached, detail_json",
            notes: "Filter `kind = 'tool_call'` for legacy `.toolmetrics.jsonl` records.",
        },
        ScenarioEntry {
            scenario: "Model switch timeline and wait latency",
            file: "data/telemetry.db",
            table: "model_switches",
            filter_key: "session_id",
            columns: "provider, model, reasoning_effort, status, requested_at, applied_at, \
                      wait_ms, message_id",
            notes: "Ordered by `id`.",
        },
        ScenarioEntry {
            scenario: "Session cumulative telemetry and provider activity",
            file: "data/telemetry.db",
            table: "session_telemetry_kv / provider_activity",
            filter_key: "session_id / (entity_kind, entity_id)",
            columns: "payload_json, rev / last_used_at, created_at",
            notes: "Replaces legacy `.telemetry.json`.",
        },
        ScenarioEntry {
            scenario: "Deduplicated images, tool artifacts, eval bundles, GC state",
            file: "data/blobs/meta.db",
            table: "blobs_meta / blob_refs / blobs_gc_meta",
            filter_key: "sha256 | (owner_kind, owner_id)",
            columns: "sha256, kind, media_type, raw_bytes, stored_bytes, pinned, \
                      unpinned_at_ms, created_at_ms, last_access_ms",
            notes: "Physical path: `data/blobs/<sha256[0..2]>/<sha256>`. Tiered TTL: \
                    eval_bundle 7d, tool_artifact 14d, image 30d.",
        },
    ]
}

fn doc_kind_entries() -> Vec<DocKindEntry> {
    vec![
        DocKindEntry {
            doc_kind: "presentation",
            legacy_path: "sessions/<bucket>/<id>.ui.json",
            purpose: "UI presentation state",
        },
        DocKindEntry {
            doc_kind: "transcript",
            legacy_path: "sessions/<bucket>/<id>.jsonl",
            purpose: "Session transcript log",
        },
        DocKindEntry {
            doc_kind: "display_meta",
            legacy_path: "sessions/<bucket>/<id>.display.meta.json",
            purpose: "Display projection metadata",
        },
        DocKindEntry {
            doc_kind: "display_log",
            legacy_path: "sessions/<bucket>/<id>.display.jsonl",
            purpose: "Lossless display JSONL (content, reasoning, tools, notices)",
        },
        DocKindEntry {
            doc_kind: "display_index",
            legacy_path: "sessions/<bucket>/<id>.display.idx.jsonl",
            purpose: "Display line/turn offset index",
        },
        DocKindEntry {
            doc_kind: "images",
            legacy_path: "sessions/<bucket>/<id>.images.json",
            purpose: "Session image metadata",
        },
        DocKindEntry {
            doc_kind: "request",
            legacy_path: "sessions/<bucket>/<id>.request.json",
            purpose: "Request working-dir/origin metadata",
        },
        DocKindEntry {
            doc_kind: "snapshot_inflight",
            legacy_path: "sessions/<bucket>/<id>.snapshot.inflight",
            purpose: "In-flight crash-recovery checkpoint",
        },
        DocKindEntry {
            doc_kind: "pending_permission",
            legacy_path: "sessions/<bucket>/<id>.pending_permission.json",
            purpose: "Pending tool approval state",
        },
        DocKindEntry {
            doc_kind: "inputs",
            legacy_path: "session-inputs/<id>.jsonl",
            purpose: "User prompt/steer/queue admission log",
        },
        DocKindEntry {
            doc_kind: "partial",
            legacy_path: "session-partials/<id>.partial.json",
            purpose: "Active streaming partial reply",
        },
        DocKindEntry {
            doc_kind: "partial_archived",
            legacy_path: "session-partials/<id>.interrupted.json",
            purpose: "Archived interrupted partial reply",
        },
        DocKindEntry {
            doc_kind: "rewind",
            legacy_path: "sessions/<bucket>/<id>.rewind.json",
            purpose: "Session rewind ledger",
        },
        DocKindEntry {
            doc_kind: "rewind_txn",
            legacy_path: "sessions/<bucket>/<id>.rewind.txn.json",
            purpose: "In-flight rewind transaction journal",
        },
        DocKindEntry {
            doc_kind: "todo",
            legacy_path: "sessions/<bucket>/<id>.todo",
            purpose: "Active session todo board",
        },
        DocKindEntry {
            doc_kind: "tasks",
            legacy_path: "sessions/<bucket>/<id>.tasks.json",
            purpose: "Background task and PTY ledger",
        },
        DocKindEntry {
            doc_kind: "precompact",
            legacy_path: "sessions/<bucket>/<id>.precompact.json",
            purpose: "Precompaction hot cache",
        },
    ]
}

fn render_markdown(p: &StorageGuidePayload) -> String {
    let mut out = String::with_capacity(6144);
    out.push_str("# JeikCode Storage Diagnostic Guide\n\n");
    out.push_str(&format!(
        "- `home_dir`: `{}`\n- `data_dir`: `{}`\n- `storage_mode`: `{}`\n- `shard_count`: `{}`\n",
        p.home_dir, p.data_dir, p.storage_mode, p.shard_count
    ));
    if !p.shard_files.is_empty() {
        out.push_str(&format!(
            "- `shard_files`: {}\n",
            p.shard_files
                .iter()
                .map(|s| format!("`{s}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    out.push_str(&format!(
        "- `zstd_framing`: {} (magic: `{}`)\n- `shard_formula`: {}\n\n",
        p.zstd_framing, ZSTD_MAGIC_TEXT, p.shard_formula
    ));

    out.push_str("## Read-Only Rules\n\n");
    for rule in p.read_only_rules {
        out.push_str(&format!("- {rule}\n"));
    }

    out.push_str("\n## 4-Step Locate Workflow\n\n");
    for step in p.steps {
        out.push_str(&format!("- {step}\n"));
    }

    out.push_str("\n## Scenario Lookup Table\n\n");
    out.push_str("| Scenario | File | Table | Filter Key | Columns | Notes |\n");
    out.push_str("| --- | --- | --- | --- | --- | --- |\n");
    for s in &p.scenarios {
        out.push_str(&format!(
            "| {} | `{}` | `{}` | `{}` | {} | {} |\n",
            s.scenario, s.file, s.table, s.filter_key, s.columns, s.notes
        ));
    }

    out.push_str("\n## `session_docs.doc_kind` Map\n\n");
    out.push_str("| `doc_kind` | Legacy Path | Purpose |\n| --- | --- | --- |\n");
    for d in &p.session_doc_kinds {
        out.push_str(&format!(
            "| `{}` | `{}` | {} |\n",
            d.doc_kind, d.legacy_path, d.purpose
        ));
    }

    out.push_str("\n## Cross-DB Join Keys\n\n");
    for key in p.join_keys {
        out.push_str(&format!("- {key}\n"));
    }

    out.push_str("\n## Pitfalls\n\n");
    for pitfall in p.pitfalls {
        out.push_str(&format!("- {pitfall}\n"));
    }

    out.push_str("\n## Multi-Match Output Contract\n\n");
    out.push_str(&format!("- {}\n", p.multi_match_contract));

    out.push_str("\n## Quick Read-Only Query (Node 24 `node:sqlite`)\n\n```js\n");
    out.push_str(p.quick_query_node);
    out.push_str("\n```\n");

    out.push_str("\n## Find Session by Message Snippet / Screenshot Quote (All Shards)\n\n```js\n");
    out.push_str(p.screenshot_search_node);
    out.push_str("\n```\n");
    out
}

const QUICK_QUERY_NODE: &str = r#"const { DatabaseSync } = require('node:sqlite');
const path = require('node:path');
const home = process.env.JEIKCODE_HOME || path.join(require('node:os').homedir(), '.jeikcode');
const q = (process.argv.length > 2 ? process.argv[2] : process.argv[1] || '').trim();
const cat = new DatabaseSync(path.join(home, 'data', 'catalog.db'), { readOnly: true });
const hits = cat.prepare(
  'SELECT id, shard_id, project_bucket, name, turn_count, message_count, working_dir ' +
  'FROM sessions WHERE id = ? OR name LIKE ? ORDER BY updated_at_ms DESC LIMIT 5'
).all(q, '%' + q + '%');
console.log('CATALOG:', hits);
if (hits.length !== 1) process.exit(0);
const sid = hits[0].id;
const shard = path.join(home, 'data', 'shards', 'sessions-' + String(hits[0].shard_id).padStart(2, '0') + '.db');
const sh = new DatabaseSync(shard, { readOnly: true });
console.log('HEAD:', sh.prepare('SELECT generation, next_seq, cache_epoch, turn_counter FROM session_heads WHERE id = ?').get(sid));
console.log('DOCS:', sh.prepare('SELECT doc_kind, raw_len, updated_at_ms FROM session_docs WHERE session_id = ?').all(sid));
const tel = new DatabaseSync(path.join(home, 'data', 'telemetry.db'), { readOnly: true });
console.log('TOOLS:', tel.prepare(
  "SELECT turn_id, name, duration_ms, retry_attempt, backoff_ms, http_status, error_kind " +
  "FROM trace_spans WHERE root_session_id = ? AND kind = 'tool_call' " +
  "ORDER BY COALESCE(duration_ms, 0) DESC LIMIT 10"
).all(sid));
console.log('MODEL_SWITCHES:', tel.prepare(
  'SELECT provider, model, status, wait_ms, requested_at FROM model_switches WHERE session_id = ? ORDER BY id'
).all(sid));
const bl = new DatabaseSync(path.join(home, 'data', 'blobs', 'meta.db'), { readOnly: true });
console.log('BLOBS:', bl.prepare(
  'SELECT m.kind, COUNT(*) AS cnt, SUM(m.stored_bytes) AS bytes ' +
  'FROM blob_refs r JOIN blobs_meta m ON m.sha256 = r.sha256 WHERE r.owner_id = ? GROUP BY m.kind'
).all(sid));"#;

const SCREENSHOT_SEARCH_NODE: &str = r#"const { DatabaseSync } = require('node:sqlite');
const fs = require('node:fs');
const path = require('node:path');
const home = process.env.JEIKCODE_HOME || path.join(require('node:os').homedir(), '.jeikcode');
const phrase = (process.argv.length > 2 ? process.argv[2] : process.argv[1] || '').trim();
if (!phrase) process.exit(1);
const useFts = [...phrase].length >= 3;
const ftsQuery = '"' + phrase.replace(/"/g, '""') + '"';
const likePat = '%' + phrase + '%';
const shardsDir = path.join(home, 'data', 'shards');
const shardFiles = fs.readdirSync(shardsDir).filter(f => /^sessions-\d+\.db$/.test(f)).sort();
const bySession = new Map();
for (const file of shardFiles) {
  const sh = new DatabaseSync(path.join(shardsDir, file), { readOnly: true });
  const rows = useFts
    ? sh.prepare(
        'SELECT t.session_id, t.seq, t.turn_id, t.role, t.created_at_ms, ' +
        'substr(COALESCE(NULLIF(t.content_text, \'\'), NULLIF(t.reasoning_text, \'\'), ' +
        't.tool_output_idx, t.tool_args_idx, \'\'), 1, 160) AS snippet ' +
        'FROM timeline_fts f JOIN timeline_items t ON t.doc_id = f.rowid ' +
        'WHERE timeline_fts MATCH ? ORDER BY t.created_at_ms DESC LIMIT 20'
      ).all(ftsQuery)
    : sh.prepare(
        'SELECT session_id, seq, turn_id, role, created_at_ms, ' +
        'substr(COALESCE(NULLIF(content_text, \'\'), NULLIF(reasoning_text, \'\'), ' +
        'tool_output_idx, tool_args_idx, \'\'), 1, 160) AS snippet FROM timeline_items ' +
        'WHERE content_text LIKE ? OR COALESCE(reasoning_text, \'\') LIKE ? ' +
        'OR COALESCE(tool_output_idx, \'\') LIKE ? ORDER BY created_at_ms DESC LIMIT 20'
      ).all(likePat, likePat, likePat);
  for (const r of rows) {
    let entry = bySession.get(r.session_id);
    if (!entry) {
      entry = { session_id: r.session_id, shard_file: 'shards/' + file, hit_count: 0, sample_matches: [] };
      bySession.set(r.session_id, entry);
    }
    entry.hit_count++;
    if (entry.sample_matches.length < 3) {
      entry.sample_matches.push({ turn_id: r.turn_id, seq: r.seq, role: r.role, snippet: r.snippet });
    }
  }
}
const cat = new DatabaseSync(path.join(home, 'data', 'catalog.db'), { readOnly: true });
const metaStmt = cat.prepare(
  'SELECT id, shard_id, name, working_dir, turn_count, message_count, updated_at_ms ' +
  'FROM sessions WHERE id = ? AND deleted_at_ms IS NULL'
);
const out = [];
for (const entry of bySession.values()) {
  const m = metaStmt.get(entry.session_id);
  if (m) out.push({ ...m, shard_file: entry.shard_file, hit_count: entry.hit_count, sample_matches: entry.sample_matches });
}
out.sort((a, b) => (b.updated_at_ms || 0) - (a.updated_at_ms || 0));
console.log(JSON.stringify(out, null, 2));"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_json_contains_core_tables_and_doc_kinds() {
        let dir = tempfile::tempdir().unwrap();
        let payload = build_guide(dir.path());
        assert_eq!(payload.storage_mode, "legacy");
        assert_eq!(payload.shard_count, DEFAULT_SHARD_COUNT);
        let json = serde_json::to_string(&payload).unwrap();
        for needle in [
            "catalog.db",
            "trace_spans",
            "root_session_id",
            "eval_round_deltas",
            "model_switches",
            "display_log",
            "snapshot_inflight",
            "pending_permission",
            "partial_archived",
            "rewind_txn",
            "precompact",
            "thinking_budget",
            "JEIKCODE-ZSTD-V1",
            "timeline_fts",
            "screenshot",
            "sample_matches",
            "multi_match_contract",
        ] {
            assert!(json.contains(needle), "missing {needle} in guide JSON");
        }
    }

    #[test]
    fn detect_storage_layout_reports_sqlite_and_shards() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let shards = data.join("shards");
        fs::create_dir_all(&shards).unwrap();
        fs::write(data.join("catalog.db"), b"").unwrap();
        fs::write(data.join("new_session_done"), br#"{"done":true}"#).unwrap();
        fs::write(shards.join("sessions-01.db"), b"").unwrap();
        fs::write(shards.join("sessions-00.db"), b"").unwrap();
        fs::write(shards.join("sessions-00.db-wal"), b"").unwrap();

        let snap = detect_storage_layout(dir.path());
        assert_eq!(snap.storage_mode, "sqlite");
        assert_eq!(snap.shard_count, 2);
        assert_eq!(snap.shard_files, vec!["sessions-00.db", "sessions-01.db"]);

        fs::write(data.join("new_session_done"), b"{}").unwrap();
        assert_eq!(
            detect_storage_layout(dir.path()).storage_mode,
            "sqlite_initializing"
        );
    }
}
