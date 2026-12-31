# 09 - Session Data Lookup Guide

Data root: `${JEIKCODE_HOME:-~/.jeikcode}/data/` (Windows: `$JEIKCODE_HOME_WIN/data/`).

Shard lookup: `jeikcode storage inspect <session_id_or_keyword>`

---

## Databases, Tables, and Purpose

| File | Table | Purpose | Columns |
| :--- | :--- | :--- | :--- |
| `data/catalog.db` | `sessions` | Global session catalog and shard routing | `id`, `shard_id`, `project_bucket`, `working_dir`, `name`, `origin`, `parent_id`, `preferred_model`, `turn_count`, `message_count`, `has_error`, `generation`, `created_at_ms`, `last_sent_at_ms`, `updated_at_ms`, `deleted_at_ms` |
| | `sessions_fts` | Title and working directory search index | `name`, `working_dir` |
| | `kv_state` | Global key-value state | `namespace`, `key`, `value_json`, `updated_at_ms` |
| `data/shards/sessions-XX.db` | `session_heads` | Session header and sequence cursor | `id`, `generation`, `next_seq`, `cache_epoch`, `turn_counter`, `request_counter`, `meta_json`, `updated_at_ms` |
| | `context_snapshots` | Compacted context snapshot sent to the model | `session_id`, `cache_epoch`, `payload_blob`, `updated_at_ms` |
| | `session_docs` | Display log, transcript, and sidecar doc headers | `session_id`, `doc_kind`, `payload_blob`, `raw_len`, `updated_at_ms` |
| | `session_doc_chunks` | Append-only doc chunks (concatenate by `chunk_idx` when `session_docs.payload_blob` is empty and `raw_len > 0`) | `session_id`, `doc_kind`, `chunk_idx`, `byte_offset`, `payload` |
| | `timeline_items` / `timeline_fts` | Timeline index and message full-text search | `session_id`, `seq`, `turn_id`, `role`, `item_kind`, `audience`, `content_text`, `reasoning_text`, `tool_name`, `tool_args_idx`, `tool_output_idx`, `stop_reason`, `is_error`, `elapsed_ms`, `notice_kind`, `severity`, `created_at_ms` |
| | `timeline_parts` | Structured message parts and blob links | `part_id`, `session_id`, `item_id`, `part_kind`, `call_id`, `event_id`, `blob_sha256`, `payload_json` |
| `data/telemetry.db` | `trace_spans` / `trace_errors_fts` | Tool timings, TTFT, retries, errors, compaction, approvals, steer, cancel, and PTY input | `root_session_id`, `agent_run_id`, `turn_id`, `round_index`, `call_id`, `kind`, `name`, `duration_ms`, `approval_wait_ms`, `status`, `error_kind`, `error_message`, `http_status`, `retry_attempt`, `backoff_ms`, `utilization`, `stop_reason`, `detail_json` |
| | `eval_round_deltas` | Per-round API params, window usage, and deltas | `session_id`, `eval_seq`, `turn_id`, `round_index`, `provider`, `model`, `provider_model`, `context_bundle_sha256`, `options_json`, `used_tokens`, `ctx_window`, `utilization`, `ttft_ms`, `elapsed_ms`, `finish_reason`, `messages_delta_blob`, `response_msg_blob`, `rewound` |
| | `model_switches` | Model switch records and wait latency | `session_id`, `provider`, `model`, `reasoning_effort`, `status`, `requested_at`, `applied_at`, `wait_ms`, `context_window`, `max_tokens`, `thinking_budget` |
| | `session_telemetry_kv` | Cumulative session telemetry summary | `session_id`, `payload_json`, `rev`, `updated_at_ms` |
| | `provider_activity` | Account and model activity timestamps and usage counts | `entity_kind`, `entity_id`, `last_used_at`, `created_at`, `use_count` |
| `data/blobs/meta.db` | `blobs_meta` | Image, artifact, and bundle metadata | `sha256`, `kind`, `media_type`, `raw_bytes`, `stored_bytes`, `pinned`, `unpinned_at_ms` |
| | `blob_refs` | Blob ownership references | `sha256`, `owner_kind`, `owner_id` |

- `session_docs.doc_kind`: `display_log` (UI log with reasoning, tools, and notice cards), `display_index` (display offset index), `display_meta` (display metadata), `transcript` (full conversation log), `presentation` (UI presentation state), `images` (image metadata), `request` (request origin and working dir), `snapshot_inflight` (in-flight recovery snapshot), `pending_permission` (pending approval state), `pending_user_input` (pending question prompt), `goal` (goal mode state), `inputs` (input queue log), `queue` / `queue_claimed` (queued messages and claims), `partial` (active streaming partial), `partial_archived` (interrupted partial), `rewind` / `rewind_txn` (rewind ledger), `todo` (todo board), `tasks` (background tasks and PTYs), `precompact` (precompaction cache), `provider_compat` (session protocol compat flags).
- Blob file path: `data/blobs/<sha256[0..2]>/<sha256>`

---

## Read Notes

- Open SQLite read-only (`{ readOnly: true }` / `?mode=ro`); never recursively scan `data/blobs/00..ff/`.
- `trace_spans.kind`: `tool_call`, `llm_request`, `compaction`, `compaction_event`, `system_notice`, `turn_complete`, `permission`, `steer`, `cancel`, `pty_input`, `pty_lifecycle`, `task_ctl`, `session_action`, `goal_eval`, `error`; pre-upgrade compaction timelines remain in `logs/jeikcode-daemon.log` under `lifecycle=`.
- `trace_spans` filters by `root_session_id` (or `agent_run_id`), not `session_id`.
- `eval_round_deltas` auto-prunes after 2 days or when exceeding 64 MiB, oldest rows first (`trace_spans` and `model_switches` stay for 14 days); set `JEIKCODE_TELEMETRY_DISABLE_PRUNE=1` to temporarily disable automatic pruning during ops/diagnostics.
