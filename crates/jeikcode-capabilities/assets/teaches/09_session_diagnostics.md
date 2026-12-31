# 09 - 会话数据查询指南

数据根目录：`${JEIKCODE_HOME:-~/.jeikcode}/data/`（Windows 可用 `$JEIKCODE_HOME_WIN/data/`）。

定位会话分片：`jeikcode storage inspect <session_id或关键词>`

---

## 数据库、表与用途

| 文件 | 表 | 用途 | 字段 |
| :--- | :--- | :--- | :--- |
| `data/catalog.db` | `sessions` | 全局会话列表与分片路由 | `id`, `shard_id`, `project_bucket`, `working_dir`, `name`, `origin`, `parent_id`, `preferred_model`, `turn_count`, `message_count`, `has_error`, `generation`, `created_at_ms`, `last_sent_at_ms`, `updated_at_ms`, `deleted_at_ms` |
| | `sessions_fts` | 标题与项目目录搜索索引 | `name`, `working_dir` |
| | `kv_state` | 全局键值状态 | `namespace`, `key`, `value_json`, `updated_at_ms` |
| `data/shards/sessions-XX.db` | `session_heads` | 会话头信息与序号游标 | `id`, `generation`, `next_seq`, `cache_epoch`, `turn_counter`, `request_counter`, `meta_json`, `updated_at_ms` |
| | `context_snapshots` | 实际发给模型的压缩上下文快照 | `session_id`, `cache_epoch`, `payload_blob`, `updated_at_ms` |
| | `session_docs` | 展示日志、原始记录与附属文档头 | `session_id`, `doc_kind`, `payload_blob`, `raw_len`, `updated_at_ms` |
| | `session_doc_chunks` | 追加式文档分块内容（当 `session_docs.payload_blob` 为空且 `raw_len > 0` 时按 `chunk_idx` 顺序拼接） | `session_id`, `doc_kind`, `chunk_idx`, `byte_offset`, `payload` |
| | `timeline_items` / `timeline_fts` | 时间线与正文全文检索索引 | `session_id`, `seq`, `turn_id`, `role`, `item_kind`, `audience`, `content_text`, `reasoning_text`, `tool_name`, `tool_args_idx`, `tool_output_idx`, `stop_reason`, `is_error`, `elapsed_ms`, `notice_kind`, `severity`, `created_at_ms` |
| | `timeline_parts` | 结构化消息分片与附件关联 | `part_id`, `session_id`, `item_id`, `part_kind`, `call_id`, `event_id`, `blob_sha256`, `payload_json` |
| `data/telemetry.db` | `trace_spans` / `trace_errors_fts` | 工具耗时、首字延迟、重试、错误、压缩、审批、steer、取消与 PTY 输入 | `root_session_id`, `agent_run_id`, `turn_id`, `round_index`, `call_id`, `kind`, `name`, `duration_ms`, `approval_wait_ms`, `status`, `error_kind`, `error_message`, `http_status`, `retry_attempt`, `backoff_ms`, `utilization`, `stop_reason`, `detail_json` |
| | `eval_round_deltas` | 每轮请求参数、窗口占用与增量消息 | `session_id`, `eval_seq`, `turn_id`, `round_index`, `provider`, `model`, `provider_model`, `context_bundle_sha256`, `options_json`, `used_tokens`, `ctx_window`, `utilization`, `ttft_ms`, `elapsed_ms`, `finish_reason`, `messages_delta_blob`, `response_msg_blob`, `rewound` |
| | `model_switches` | 模型切换记录与等待耗时 | `session_id`, `provider`, `model`, `reasoning_effort`, `status`, `requested_at`, `applied_at`, `wait_ms`, `context_window`, `max_tokens`, `thinking_budget` |
| | `session_telemetry_kv` | 会话累计遥测汇总 | `session_id`, `payload_json`, `rev`, `updated_at_ms` |
| | `provider_activity` | 账号与模型活跃时间及使用频次 | `entity_kind`, `entity_id`, `last_used_at`, `created_at`, `use_count` |
| `data/blobs/meta.db` | `blobs_meta` | 图片、产物与请求包元数据 | `sha256`, `kind`, `media_type`, `raw_bytes`, `stored_bytes`, `pinned`, `unpinned_at_ms` |
| | `blob_refs` | 资源引用归属 | `sha256`, `owner_kind`, `owner_id` |

- `session_docs.doc_kind`：`display_log`（前端展示记录、思考、工具与系统通知卡片）、`display_index`（展示偏移索引）、`display_meta`（展示元信息）、`transcript`（完整对话记录）、`presentation`（界面展示状态）、`images`（图片元信息）、`request`（请求来源与目录）、`snapshot_inflight`（进行中恢复快照）、`pending_permission`（待审批权限）、`pending_user_input`（待回答提问）、`goal`（目标模式状态）、`inputs`（输入队列记录）、`queue` / `queue_claimed`（消息队列与认领记录）、`partial`（流式半成品）、`partial_archived`（中断归档半成品）、`rewind` / `rewind_txn`（回退记录）、`todo`（待办看板）、`tasks`（后台任务与终端）、`precompact`（预压缩缓存）、`provider_compat`（会话协议兼容开关）。
- Blob 实体路径：`data/blobs/<sha256[0..2]>/<sha256>`

---

## 读取要点

- 只读打开 SQLite（`{ readOnly: true }` / `?mode=ro`）；勿递归扫描 `data/blobs/00..ff/`。
- `trace_spans.kind`：`tool_call`、`llm_request`、`compaction`、`compaction_event`、`system_notice`、`turn_complete`、`permission`、`steer`、`cancel`、`pty_input`、`pty_lifecycle`、`task_ctl`、`session_action`、`goal_eval`、`error`；旧版升级前的压缩时间线在 `logs/jeikcode-daemon.log` 中搜 `lifecycle=`。
- `trace_spans` 按 `root_session_id`（或 `agent_run_id`）过滤，不是 `session_id`。
- `eval_round_deltas` 默认保留 2 天且上限 64 MiB，超期或超限自动按最旧记录清理（`trace_spans`、`model_switches` 保留 14 天）；运维排查期间可设环境变量 `JEIKCODE_TELEMETRY_DISABLE_PRUNE=1` 临时关闭自动清理。
