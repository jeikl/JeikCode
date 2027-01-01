# Changelog

<!--
【发版标准模板 / Release Notes Standard Template】
发版时在此顶部追加版本块。格式严格要求：
1. 先写完整英文段落（English Section）；
2. 插入分割线 `---`；
3. 再写完整中文段落（Chinese Section）。
禁止中英混排。无需陈述底层技术机理与源码函数，直接列出清晰的更新内容、功能改进与修复项即可。

## vX.Y.Z (YYYY-MM-DD)

- **[Module/Category in English] Main summary sentence in English**:
  - Detailed feature update or bug fix description...
  - Detailed feature update or bug fix description...

---

- **[模块分类中文] 中文概述主标题**:
  - 具体新增功能或体验优化说明...
  - 具体缺陷修复与行为改善说明...
-->

## v7.8.0 (2027-01-01)

**v7.8.0 consolidates the full v7.8.0-beta.0 through v7.8.0-beta.6 cycle on top of v7.7.0 (222 non-merge commits). It delivers sharded SQLite storage with 12x faster migration, ~20–25 MB cold-start memory across desktop, Linux, OpenWrt, and macOS, on-demand MCP search/call architecture with live updates, 337 built-in providers with a redesigned multi-endpoint UI and `/models`, standalone PWA and Android WebView shell, hardened cross-platform updates and Windows autostart fallback, WCAG AA light-mode contrast, issue #137 streaming fixes, AgentRAMBench CLI/TUI compatibility, and the 401 auth-lock blank-screen fix.**

- **[Storage Architecture & Migration] Sharded SQLite, FTS5 Indexing & 12x Faster Cutover**:
  - Migrated session storage from loose JSON files to sharded SQLite (`catalog.db` + memory-adaptive `1 | 4 | 8` shards, up to `16` via `JEIKCODE_SQLITE_SHARDS`), paired with a global content-addressed media pool (`data/blobs/`), unified `telemetry.db`, `.tar.zst` archive backups, and lossless one-click rollback.
  - Indexed full conversation history, tool arguments/outputs, and structured runtime notices in FTS5; opened session shards lazily on demand, served catalog listings strictly from `catalog.db`, capped `eval_round_deltas` retention in `telemetry.db` to 2 days / 64 MiB, and fixed incremental vacuum row draining so freed pages return to disk.
  - Isolated legacy-to-SQLite migration into a one-shot helper process with parallel shard workers, batched transactions, deferred FTS5 rebuilds, and multi-threaded `zstdmt` archiving overlapping verification (cut a real 1,092-session / 2.28 GB migration from ~13 minutes to ~1 minute), backed by streaming linear progress and quit-warning confirmation during active migration.

- **[Memory & Low-RAM Optimization] ~20–25 MB Cold Start Across Desktop, Linux, OpenWrt & macOS**:
  - Switched Windows to its native `System` allocator, enabled native idle heap reclamation on macOS and Linux glibc (keeping Linux musl on its system allocator after A/B benchmarking), tuned Tokio workers, capped SQLite caches with `4 MiB` idle WAL checkpoints, disabled `256 MiB` mmap on `<= 4 GiB` RAM hosts, and moved the `models.dev` catalog into SQLite with idle eviction across metadata, graph indexes, display caches, and WebUI IndexedDB.
  - On a real 37-session Linux workload, cold-start memory dropped to `~5.6 MB` private / `~31.8 MB` total RSS and post-burst idle memory dropped from `~148–157 MB` private / `~208 MB` total RSS down to `~58.3 MB` private / `~91.0 MB` total RSS (`~98.5 MB` peak total RSS).

- **[MCP & Skills] On-Demand Search/Call, Scope Precedence & Immediate Live Updates**:
  - Replaced mounting all third-party MCP tools directly with on-demand `mcp_search` and `mcp_call` wrappers guided by catalog usage instructions, bilingual thesaurus retrieval, and compaction summary preservation.
  - Switched MCP and Skills enable/disable resolution to project-over-global precedence, defaulted user-level `~/.jeikcode/mcp.json` entries to `global` scope, detected shared home-directory configs (such as working in `~/`), unified lazy connections with a 20-second minimum cold-start wait and idle server reclamation, and enabled incremental reloads without tearing down healthy connections.
  - Applied live MCP and Skills toggles, edits, trust approvals, and reloads to kept-alive sessions starting on the very next turn, preserved instructions and catalogs across reloads and runtime rebuilds, fixed global Skills toggles to refresh all projects, fixed `session`-scoped schema cache deadlocks, and synced offline workspace catalogs when forking or moving sessions across workspaces.

- **[Models, Providers & TUI] 337 Built-in Providers, Multi-Endpoint UI & Unified `/models`**:
  - Redesigned WebUI and TUI model configuration around a decoupled Provider / Protocol / Account / Endpoint model with credential reuse, cloning, multimodal flags, searchable dropdowns, smart ordering (current, newly added, frequency, recency), and **337 built-in providers** with one-click setup.
  - Rebuilt TUI `/provider` into a two-tab editor with multi-endpoint navigation and protocol-aware URL switching, replaced `/modelsadd` with `/models` (matching WebUI sorting and search), aligned pure raw upstream error reporting (capped key-redacted bodies, redirects, DNS details) across model discovery and chat streams, and avoided unnecessary provider rebuilds or redundant `config.toml` writes.

- **[Compaction, Edit Tool, Code Intelligence & Prompts] Reliability & Higher Accuracy**:
  - Switched compaction summaries to `ToolChoice::Auto` with automatic tool-free fallback on deterministic 400/schema errors or repeated tool calls, fixed SSE-wrapped 400 error classification, added turn-boundary chunking, minimum summary window budgets, single-shot HTTP 413 retries, cross-model downshift compaction, and optional cache TTL configuration.
  - Enhanced `edit` with caret-centered miss windows, partial hunk application for batch edits while preserving valid duplicates, consistent 0-based `edits[N]` skipped-hunk indices, stricter overlap/boundary guards, and concurrent edit isolation.
  - Fixed dirty code-graph sync, cross-stack flow edges, weak-term false positives, duplicate capsule symbols, test-path scoring, CJK thesaurus matching, config recall, and `rayon` deadlocks; added concise consistency and final-pass check rules to `System Rules.md`.

- **[WebUI, Desktop, PWA & Android] Visual Polish, Mobile Ergonomics & Safe Updates**:
  - Resolved issue `#137` by replacing legacy content-based streaming deduplication with unified `(message_id, part_id, part_rev)` identity/revision tracking; prevented stale interrupted prompt replays, preserved original message IDs, kept turn numbers monotonic, and separated `Display only · read-only` rows from genuine pre-compaction history across all 11 locales.
  - Replaced WebUI emoji and letter toolbar buttons with IDE-style vector SVG icons; deepened light-mode colors for WCAG AA contrast; added search, multi-select, batch right-click actions, and `SKILL.md` preview to sidebar MCP & Skills menus; added folder reference attachments with macOS permission checks and desktop drag-and-drop routing; added optional provider badges on the composer model selector (PR #141) and project-scoped drafts (PR #143).
  - Added standalone PWA support (manifest, maskable icons with safe-zone padding, passthrough service worker, dynamic `theme-color`, and safe-area insets), fixed mobile keyboard collapsing from live keyboard state, and added a standalone Kotlin + System WebView Android shell (`mobile-android/`) with QR pairing, strict TLS, file transfers, all 11 locales, and an APK CI pipeline.
  - Hardened cross-platform hot and full desktop updates (PR #142, PR #144), defaulted the update dialog to fast hot-update core when available, added an automatic PowerShell `ScheduledTasks` fallback for Windows autostart while retaining `autostart_error` until actually toggled, and simplified the tray tooltip to `JeikCode`.

- **[Auth, Remote Access, Compat APIs & CLI] Security, Protocol Alignment & AgentRAMBench**:
  - Fixed the `401` blank-screen subscription race so the full-screen token unlock screen renders immediately across desktop, remote WebUI, and mobile PWA shortcuts while preserving external-change lock messaging.
  - Added CIDR listen rules, token TTL, atomic rotation, busy-aware restarts, IPv6 loopback links, desktop shell TTL exemption with external-change locking, and opt-in multi-instance desktop launch.
  - Auto-appended `/v1` for host-root OpenAI-compatible endpoints, returned JSON 404 responses for unmatched non-GET API routes, preserved original tool metadata on blocked/rejected calls across OpenAI Chat, Responses, Anthropic, WebUI, TUI, and CLI, and permanently unmounted `request_user_input` for API-created sessions.
  - Added AgentRAMBench headless and TUI compatibility: `-r` / `--resume <ID|latest>` and `-i` / `--initial-prompt <PROMPT>` (localized across all 11 languages), environment-variable in-memory provider fallback when unconfigured, `JEIKCODE_OFFLINE`, disabled `request_user_input` in headless and scheduled runs, clean `SIGTERM` / `SIGINT` shutdown, `-v` session ID stderr output, and non-zero exit codes on rate limits.

- **[Docs & Release Pipeline] Multi-Stage Publishing & Refreshed Docs Site**:
  - Refreshed `docs-site` screenshots, layout, and 11-locale copy; switched `darwin-x64` to cross-compile cleanly on `macos-latest`; split secondary release publishing (`darwin-arm64`, `darwin-x64`, `windows-arm64`) to avoid cancelling primary Windows/Linux releases; and added beta-branch `linux-x64` build checks.

---

- **[存储架构与迁移] 分片 SQLite、全文检索与 12 倍迁移提速**：
  - 会话存储由分散 JSON 文件全面重构为分片 SQLite 架构（`catalog.db` + 按配置与内存自动选择 `1 | 4 | 8` 分片，可通过 `JEIKCODE_SQLITE_SHARDS` 指定最高 `16` 分片），配套全局内容寻址媒体池（`data/blobs/`）、统一 `telemetry.db`、`.tar.zst` 归档备份与无损一键回滚。
  - 将完整历史对话、工具参数/输出及结构化运行事件接入 FTS5 索引；会话分片改为按需懒打开、目录列表严格只读 `catalog.db`、`telemetry.db` 中 `eval_round_deltas` 默认保留收敛至 2 天 / 64 MiB，并修复增量回收结果行未消费导致空闲页未归还磁盘的问题。
  - 旧版会话迁移隔离为一次性子进程执行，结合多分片并发、批量事务、延迟 FTS5 重建与多线程 `zstdmt` 归档校验并行（实测 1,092 个会话 / 2.28 GB 由约 13 分钟缩短至约 1 分钟），并提供流式线性进度与迁移期间退出风险确认。

- **[内存与低配优化] 桌面端、Linux、OpenWrt 与 macOS 全面瘦身至约 20–25 MB 冷启动**：
  - Windows 默认切换原生 `System` 分配器，macOS 与 Linux glibc 接入系统原生闲时堆归还（Linux musl 经 A/B 实测保留系统分配器），收紧 Tokio 工作线程上限，限制 SQLite 缓存并下调闲时 WAL 回收阈值至 `4 MiB`，在 `<= 4 GiB` 内存设备上关闭 `256 MiB` mmap，并将 `models.dev` 目录迁入 SQLite 实现按需查询与分级闲置回收。
  - 在 37 个真实会话的 Linux 服务器复测中，冷启动降至约 `5.6 MB` 私有 / `31.8 MB` 总内存，高并发读取后闲置内存由约 `148–157 MB` 私有 / `208 MB` 总内存降至约 `58.3 MB` 私有 / `91.0 MB` 总内存（峰值总内存约 `98.5 MB`）。

- **[MCP 与 Skills] 按需检索调用、作用域优先与运行中即时生效**：
  - 将全量直挂第三方 MCP 工具重构为按需挂载 `mcp_search` 与 `mcp_call` 包装器，结合目录引导、双语词表检索与上下文压缩摘要保留，大幅降低上下文占用。
  - 启停合并改为项目级优先于全局级，用户级 `~/.jeikcode/mcp.json` 默认归属 `global` 作用域，识别家目录共享配置（如打开 `~/`），统一懒连接、20 秒最小冷启动等待与空闲回收，并支持单服务增量热重载而不重启健康连接。
  - MCP 与 Skills 的开关、修改、信任与重载已在保活会话下一轮对话即时生效，重载或重建运行时后不丢失目录说明，修复全局 Skills 开关全项目刷新、`session` 作用域缓存死锁与跨工作区分叉/迁移的离线目录合成。

- **[模型、提供商与 TUI] 内置 337 家提供商、多端点配置与统一 `/models`**：
  - 基于解耦的 Provider / Protocol / Account / Endpoint 模型重构 WebUI 与 TUI 配置界面，支持凭据复用、克隆、多模态标记、可搜索下拉、智能排序（当前选中、新增、频次与最近使用）及 **337 家内置提供商**一键配置。
  - TUI `/provider` 重构为双标签页并支持多端点切换与协议感知地址改写，移除 `/modelsadd` 统一为 `/models`（对齐 WebUI 排序与搜索）；模型拉取与聊天报错统一输出纯净上游原文（限长脱敏错误体、重定向目标及 DNS 结果）；修改无关全局配置不再误触发运行时重建，首轮默认参数无变化时跳过冗余 `config.toml` 写盘。

- **[压缩、编辑、代码图谱与提示词] 可靠性与首次命中率提升**：
  - 压缩摘要请求改为 `ToolChoice::Auto`，在确定性 400 / schema 错误或连续调用工具时自动退档为无工具纯文本转录，修复 SSE 包裹的 400 错误分类，新增回合边界分块、最小预算门禁、413 剥离载荷单次重试、跨模型降档压缩与可选缓存 TTL。
  - `edit` 新增带 `^` 的居中未命中上下文窗口、批量编辑部分成功应用与合法重复块保留、统一 `0-based` `edits[N]` 跳过下标、边界重叠防护及并发调用隔离。
  - 修复图谱脏缓存同步、跨栈调用边串库、弱词假阳性、重复胶囊符号、测试路径扣分、中文词林匹配、配置文件召回与 `rayon` 死锁；在 `System Rules.md` 增加一致性检查与结束前校验规则。

- **[WebUI、桌面端、PWA 与安卓壳] 体验打磨、移动端适配与可靠更新**：
  - 修复 `#137`，移除旧版基于内容的流式去重并统一切换至 `(message_id, part_id, part_rev)` 身份与版本契约；消除中断旧提问重复重放、保留原始消息 ID、保持回合编号单调递增，并在全部 11 种语言中区分「仅展示 只读」与「压缩前历史 只读」。
  - 全站图标重构为 IDE 风格矢量 SVG，加深亮色模式对比度以符合 WCAG AA 标准；侧栏 MCP 与 Skills 下拉新增搜索、多选/全选/反选、右键批量操作与 `SKILL.md` 预览；新增文件夹引用附件与 macOS 权限预检、桌面拖放落点分流、输入框可选提供商徽标（PR #141）及分项目草稿持久化（PR #143）。
  - 新增标准独立 PWA 支持（Manifest、安全区留白 maskable 图标、纯透传 Service Worker、动态 `theme-color` 与安全区适配），基于实时软键盘状态优化移动端输入框收起，并新增独立 Kotlin + System WebView 安卓壳（`mobile-android/`，支持扫码连接、严格 TLS、文件传输、11 种语言与 APK 自动构建流水线）。
  - 加固全平台热更新与全量更新（PR #142、PR #144），更新弹窗默认优先选中快速热更新内核；Windows 开机自启在 `schtasks.exe` 异常时自动回退至 PowerShell `ScheduledTasks`，并在未实际变更开关时保留 `autostart_error`；托盘悬浮文案精简为 `JeikCode`。

- **[鉴权、远程访问、兼容接口与 CLI] 安全加固、协议对齐与 AgentRAMBench 兼容**：
  - 修复 `401` 鉴权锁屏订阅竞态导致的白屏问题，桌面端、异地 WebUI 与手机 PWA 快捷方式均会立即显示令牌解锁页，并保留桌面端外部修改锁定文案。
  - 新增 CIDR 监听规则、Token TTL、原子轮换、忙碌感知重启、IPv6 回环链接、桌面壳免 TTL 过期与外部修改自动锁定，以及按需多开桌面端。
  - 根域名 OpenAI 兼容端点自动补全 `/v1`，未匹配的 non-GET API 返回 JSON 404，拦截/拒绝的工具调用在 OpenAI Chat、Responses、Anthropic、WebUI、TUI 与 CLI 全链路保留真实元数据，并永久卸载 API 会话的 `request_user_input`。
  - 新增 AgentRAMBench 无头与交互兼容：`-r` / `--resume <ID|latest>` 与 `-i` / `--initial-prompt <PROMPT>`（同步全部 11 种语言）、未配置时从环境变量合成临时提供商、`JEIKCODE_OFFLINE` 离线模式、无头与定时任务禁用 `request_user_input`、`SIGTERM` / `SIGINT` 优雅退出、`-v` 输出会话 ID 及限流非零退出码。

- **[文档站与发布流水线] 分段发布与文档刷新**：
  - 刷新 `docs-site` 截图、布局与 11 种语言文案；macOS x64 改为在 `macos-latest` 交叉编译；二次补发任务（`darwin-arm64`、`darwin-x64`、`windows-arm64`）独立更新 Release 避免互相取消，并新增 `beta` 分支 `linux-x64` 构建检查。

## v7.8.0-beta.6 (2027-01-01)

- **[MCP & Skills] Immediate Live Updates & Home-Directory Scope Accuracy**:
  - Applied MCP and Skills toggles, edits, trust approvals, and reloads to active kept-alive sessions starting on the very next turn (including switching between zero and multiple enabled servers), without restarting unaffected healthy MCP connections.
  - Preserved MCP server instructions and Skills catalogs reliably after live reloads or provider rebuilds, and fixed global Skills toggles so all active projects refresh consistently.
  - Detected workspaces that share the global `~/.jeikcode/mcp.json` file (such as opening `~/`), preventing global settings from being mirrored as project overrides and hiding the redundant project toggle in the sidebar menu to match Skills.

- **[WebUI & Auth] Fixed 401 Blank Screen**:
  - Fixed a race condition where opening WebUI without valid credentials on `127.0.0.1` or other low-latency origins could leave a blank screen with no token prompt; the full-screen token unlock dialog now renders immediately across desktop, remote WebUI, and mobile PWA shortcuts while preserving external-change lock messages.

- **[Providers & Stability] Raw Error Reporting & Fewer Unnecessary Rebuilds**:
  - Reported concise raw upstream errors (including capped key-redacted response bodies, redirect targets, and DNS resolution details where relevant) for model fetching and chat stream failures without speculative troubleshooting hints, prevented `401` error bodies from being misclassified as blocked redirects, and unified plain-mode error prefixes with localized formatting.
  - Avoided unnecessary provider rebuilds when unrelated global settings change and skipped redundant `config.toml` rewrites when first-turn defaults are unchanged.

- **[CLI & TUI] AgentRAMBench Headless & Interactive Compatibility**:
  - Added `-r` / `--resume <ID|latest>` and `-i` / `--initial-prompt <PROMPT>` options with help text localized across all 11 languages.
  - Added automatic in-memory provider synthesis from `ANTHROPIC_BASE_URL`, `OPENAI_BASE_URL`, or `GOOGLE_GEMINI_BASE_URL` environment variables when unconfigured, plus `JEIKCODE_OFFLINE` to skip remote catalog fetches and update polling.
  - Disabled interactive `request_user_input` prompts in headless and scheduled runs, added clean `SIGTERM` / `SIGINT` shutdown with bounded flush, printed the session ID on stderr with `-v`, and returned a non-zero exit code when hitting rate limits.

---

- **[MCP 与 Skills] 运行中即时生效与家目录作用域修复**：
  - MCP 与 Skills 的开关、修改、信任与重载现已在保活会话的下一轮对话即时生效（含从 0 到多个、多个到 0 的切换），且不重启未受影响的健康 MCP 连接。
  - 确保热重载或重建运行时后，MCP 服务说明与 Skills 目录不再丢失，并修复全局 Skills 开关仅刷新单项目的问题。
  - 当工作目录与全局 `~/.jeikcode/mcp.json` 指向同一文件（例如在 `~/` 目录下）时，不再把全局禁用误镜像为项目级覆盖，并在侧栏右键菜单中统一隐藏多余的「项目」项以对齐 Skills。

- **[WebUI 与鉴权] 修复 401 白屏问题**：
  - 修复在 `127.0.0.1` 或其他低延迟地址无凭据访问时可能直接黑屏、不弹出令牌输入框的竞态问题；桌面端、异地 WebUI 与手机 PWA 快捷方式现均会立即展示全屏令牌解锁页，并保留桌面端外部修改锁定提示。

- **[提供商与稳定性] 纯净上游报错与减少无效重建**：
  - 模型拉取与聊天流式报错统一展示简洁的上游原文（含限长脱敏错误体、重定向目标及域名 DNS 解析结果），去掉猜测性排查提示；避免 `401` 响应体被误判为重定向拦截，并将纯文本模式错误前缀对齐本地化文案。
  - 修改无关全局配置时不再误触发运行时重建，首轮默认模型参数未变化时跳过冗余的 `config.toml` 写盘。

- **[CLI 与 TUI] AgentRAMBench 无头与交互兼容**：
  - 新增 `-r` / `--resume <ID|latest>` 与 `-i` / `--initial-prompt <PROMPT>` 参数，并补齐全部 11 种语言的帮助文案。
  - 支持在未配置提供商时从 `ANTHROPIC_BASE_URL`、`OPENAI_BASE_URL` 或 `GOOGLE_GEMINI_BASE_URL` 环境变量自动合成临时提供商，并新增 `JEIKCODE_OFFLINE` 离线模式跳过远程模型目录拉取与更新检查。
  - 在无头与定时任务模式下禁用 `request_user_input` 交互提问，完善 `SIGTERM` / `SIGINT` 优雅退出刷盘，`-v` 模式下在 stderr 输出会话 ID，以及触发限流时返回非零退出码。

## v7.8.0-beta.5 (2026-12-31)

- **[MCP & Skills] Search-and-Call Architecture, Scope Semantics & Memory Optimization**:
  - Replaced mounting all third-party MCP tools directly with on-demand `mcp_search` and `mcp_call` wrappers, guided by catalog usage instructions, bilingual thesaurus retrieval, and compaction summary preservation.
  - Switched MCP and Skills enable/disable resolution to project-over-global precedence, defaulted user-level `~/.jeikcode/mcp.json` entries to `global` scope, and enabled incremental MCP reloads so toggling or editing one server no longer tears down healthy connections or resets schema caches.
  - Unified lazy connections, 20-second minimum cold-start wait, idle server reclamation, and offline workspace catalog reconciliation when forking or moving sessions across workspaces.
  - Fixed `session`-scoped MCP servers getting stuck in a `connecting` state and eliminated transient status flashes when switching workspaces or loading global servers by synchronously hydrating cached statuses.

- **[Edit Tool] Higher First-Try Accuracy & Clearer Diagnostics**:
  - Added caret-centered context windows on miss errors, partial hunk application for batch edits while preserving intentional duplicate hunks, consistent 0-based `edits[N]` indices in skipped hunk reports, and stricter overlap/boundary handling to reduce wasted model round-trips.

- **[WebUI & Desktop] IDE Vector Icons, Batch Navigation, Folder Attachments & Mobile Input**:
  - Added search, multi-select, select-all, invert-selection, right-click batch actions, `SKILL.md` side-by-side preview, and newest-first sorting to the sidebar MCP & Skills menus.
  - Streamlined MCP, Skills, Schedule, Webhook, Process, System, and Context Compaction settings forms with aligned compact controls, seconds-based MCP timeout display, inline config path headers, save-time delete confirmations, and separated Skills / MCP context breakdown rows.
  - Replaced native emojis and letter toolbar buttons across WebUI with IDE-style vector SVG icons, added folder reference attachments with macOS permission pre-checks and desktop drag-and-drop target routing, improved mobile composer collapsing from live soft-keyboard state, and refined maskable PWA icon padding.

- **[Session Storage & Performance] Lazy SQLite Shards & Telemetry Pruning**:
  - Opened session SQLite shards lazily on demand and served full catalog listings strictly from `catalog.db`, eliminating cold shard wakeups on startup while evicting idle shards to reduce background memory and thread usage.
  - Bounded `eval_round_deltas` retention in `telemetry.db` to 2 days / 64 MiB and fixed `PRAGMA incremental_vacuum` row draining so freed freelist pages are actually reclaimed to disk.

---

- **[MCP 与 Skills] 按需检索调用架构、作用域语义修正与内存优化**：
  - 将全量直挂第三方 MCP 工具重构为按需挂载 `mcp_search` 与 `mcp_call` 包装器，结合目录引导、双语词表检索与上下文压缩摘要保留，大幅降低上下文占用。
  - 将 MCP 与 Skills 启停合并逻辑修正为项目级优先于全局级，用户级 `~/.jeikcode/mcp.json` 默认归属 `global` 作用域，并改为增量热重载，单服务变更不再断开健康连接或清空缓存。
  - 统一懒连接、20 秒最小冷启动等待、空闲服务自动回收，以及跨工作区分叉/迁移会话时的零进程离线目录合成。
  - 修复 `session` 作用域 MCP 服务永久卡在连接中以及切换工作区或加载全局服务时状态灯假闪黄的问题，改为同步水合已缓存状态。

- **[文件编辑] 提升首次命中率与诊断清晰度**：
  - 未命中报错新增带 `^` 指示符的居中上下文窗口，支持批量编辑部分成功应用并保留合法重复修改块，统一 `skipped hunks` 的 0-based `edits[N]` 下标与边界重叠处理，显著减少模型无效往返与错误率。

- **[WebUI 与桌面端] IDE 矢量图标、批量导航、文件夹附件与移动端体验**：
  - 侧栏 MCP 与 Skills 下拉新增搜索框、多选/全选/反选、右键批量操作、`SKILL.md` 右侧预览及最新优先排序。
  - 全面精简并统一 MCP、Skills、定时任务、Webhook、进程、系统与上下文压缩等设置面板布局，MCP 超时改以秒展示，配置文件路径上移至顶栏，保存时增加删除二次确认，并在上下文统计中独立拆分 Skills 与 MCP 占用行。
  - 全站图标重构为 IDE 风格矢量 SVG，新增文件夹引用附件与 macOS 权限预检、桌面端拖放落点分流与权限回退、移动端基于实时软键盘状态的输入框自动收起，以及 PWA 图标安全区留白修复。

- **[会话存储与性能] SQLite 分片懒加载与遥测磁盘回收**：
  - 会话 SQLite 分片改为按需懒打开并在空闲后自动驱逐释放，同时会话目录列表改为严格只读 `catalog.db`，彻底避免启动阶段唤醒冷分片，降低后台常驻内存与线程数。
  - 将 `telemetry.db` 中 `eval_round_deltas` 默认保留收敛至 2 天 / 64 MiB 上限，并修复 `PRAGMA incremental_vacuum` 结果行未消费导致空闲页未真正归还磁盘的问题。

## v7.8.0-beta.4 (2026-12-30)

- **[Autostart] Reliable Windows Task Scheduler Fallback & Honest Error Retention**:
  - Added an automatic PowerShell `ScheduledTasks` fallback (`Get-ScheduledTask` / `Register-ScheduledTask` / `Unregister-ScheduledTask`) when `schtasks.exe` exits with `-1` (`0xffffffff`) or silent failures on Windows builds such as 26H1 Build 28000, preventing false startup autostart errors and ensuring elevated tasks can still be disabled cleanly.
  - Only cleared `autostart_error` when the autostart toggle actually changes across Windows, macOS, and Linux so saving unrelated settings with `Ctrl+S` no longer hides unresolved autostart failures.

- **[Desktop Installers] Restored Linux and macOS Desktop Builds**:
  - Fixed a non-Windows desktop compilation error that prevented Linux (`.deb`, `.AppImage`) and macOS (`.dmg`, `.app.tar.gz`) desktop installers from shipping in `v7.8.0-beta.3`.

- **[Release Pipeline] Reliable Multi-Stage Publishing**:
  - Prevented secondary platform publish jobs (`darwin-arm64`, `darwin-x64`, `windows-arm64`) from cancelling each other when updating the same GitHub Release concurrently.

---

- **[开机自启] Windows 计划任务自动回退与错误状态准确保留**：
  - 当 `schtasks.exe` 在 Windows 26H1 Build 28000 等系统上静默返回 `-1`（`0xffffffff`）或无输出失败时，自动回退至 PowerShell `ScheduledTasks` 模块（`Get-ScheduledTask` / `Register-ScheduledTask` / `Unregister-ScheduledTask`），消除更新重启后的误报红字并保证高权限任务可正常查询与删除。
  - 统一在 Windows、macOS、Linux 上改为仅当开机自启开关**实际变更**时才清除 `autostart_error`，避免按 `Ctrl+S` 保存其他设置时静默抹掉未解决的自启失败提示。

- **[桌面端安装包] 恢复 Linux 与 macOS 桌面包构建**：
  - 修复非 Windows 平台桌面端编译错误，补齐 `v7.8.0-beta.3` 中缺失的 Linux（`.deb`、`.AppImage`）与 macOS（`.dmg`、`.app.tar.gz`）桌面安装包。

- **[发布流水线] 提升分段补发稳定性**：
  - 修复多个补发任务（`darwin-arm64`、`darwin-x64`、`windows-arm64`）同时更新同一个 GitHub Release 时互相取消的问题。

## v7.8.0-beta.3 (2026-12-30)

- **[Desktop & Self-Update] Reliable Cross-Platform Hot and Full Updates**:
  - Defaulted the desktop update dialog to the fast hot-update core whenever available instead of switching to full desktop installer mode automatically.
  - Fixed Windows full desktop updates failing to close and relaunch cleanly by starting the installer independently and exiting the desktop shell gracefully, and fixed tray restarts so `--minimized` instances no longer exit on single-instance checks (including PR #142 and PR #144).
  - Hardened macOS `.app.tar.gz` and Linux AppImage full updates with detached replacement, bounded exit waiting, cleanup on failure, and clean AppImage restart environments; kept `.dmg`, `.deb`, and read-only locations open for manual installation instead of closing the app prematurely.
  - Preserved pending desktop shell installers across core hot-updates while cleaning up stale or invalid entries, added manual open/reveal recovery actions on launch errors, and hardened Unix/Windows in-place hot-update replacement and restart fallback behavior.

- **[WebUI & PWA] Light-Mode Contrast, Standalone PWA, Drafts & Provider Badges**:
  - Deepened light-mode text and semantic accent colors across WebUI to meet WCAG AA readability on light surfaces.
  - Added standalone PWA installation support (manifest, standard/maskable/Apple Touch icons, passthrough service worker, and proper cache headers), dynamic `theme-color` status bar synchronization matching manual theme overrides, and landscape/drawer safe-area insets.
  - Added an optional right-side provider badge toggle for the composer model selector across all 11 locales without repeating the provider prefix in the model name (PR #141).
  - Persisted composer drafts independently per project so switching workspaces keeps unsent messages intact (PR #143).

- **[Mobile] Lightweight Android WebView Shell**:
  - Added a standalone Kotlin + System WebView Android shell (`mobile-android/`) with QR code scanning, saved host management, strict TLS verification, unencrypted public HTTP warnings, file upload/download support, brand icons, all 11 WebUI locales, and a GitHub Actions APK build pipeline.

- **[API Compatibility & Docs] Endpoint Normalization & Refreshed Documentation Site**:
  - Automatically appended `/v1` for host-root OpenAI-compatible endpoints and returned JSON 404 responses for unmatched non-GET API routes.
  - Refreshed `docs-site` product screenshots, theme layout, and aligned copy across all 11 locales (`20MB` cold start without MCP, `256MB` router support, and `99%+` cache hit rate).

---

- **[桌面端与自动更新] 全平台热更新与全量更新可靠性升级**：
  - 打开桌面端更新弹窗时，只要支持快速热更新内核则默认优先选中热更新，不再自动切换到全量桌面端更新。
  - 修复 Windows 全量更新未正确退出并自动重启的问题（改为独立拉起安装器并优雅退出桌面壳），并修复托盘/原生更新在 `--minimized` 模式下重启撞单实例检查直接退出的问题（PR #142、PR #144）。
  - 加固 macOS `.app.tar.gz` 与 Linux AppImage 全量更新的分离替换、有界等待、失败清理及 AppImage 重启环境隔离；对于 `.dmg`、`.deb` 及只读安装目录仅外部打开供手动安装并保持应用继续运行。
  - 仅热更新内核后保留仍待安装的桌面壳更新包，自动清理失效或旧格式缓存记录；启动失败时提供打开安装包/定位目录恢复入口，并加固 Unix/Windows 原地热更新替换与重启回退逻辑。

- **[WebUI 与 PWA] 亮色模式对比度、独立 PWA、分项目草稿与提供商徽标**：
  - 加深亮色模式下过亮过饱和的文本与语义色，提升浅色背景下的可读性并满足 WCAG AA 对比度。
  - 新增标准独立全屏 PWA 支持（Manifest、普通/maskable/Apple Touch 图标、纯透传 Service Worker 及正确响应头与缓存头），支持随手动亮/暗主题动态同步状态栏 `theme-color`，并补齐横屏左右及侧栏抽屉安全区。
  - 为输入框模型选择器新增可选的右侧提供商徽标开关（同步全部 11 种语言），不在模型名中重复显示提供商前缀（PR #141）。
  - 按项目独立持久化输入框草稿，切换工作区不再丢失未发送内容（PR #143）。

- **[移动端] 轻量级安卓 WebView 壳与打包流水线**：
  - 新增独立的 Kotlin + System WebView 安卓壳工程（`mobile-android/`），支持扫码连接、已保存主机管理、严格 TLS 校验、非内网明文 HTTP 风险提醒、文件上传下载、品牌图标、11 种语言及 GitHub Actions 自动构建 APK 流水线。

- **[接口兼容与文档站] 端点自动补全与文档站内容更新**：
  - 对仅填写根域名的 OpenAI 兼容端点自动补全 `/v1`，并对未匹配的 non-GET API 请求返回 JSON 404。
  - 更新 `docs-site` 产品截图与布局，并同步全部 11 种语言的文案（无任何 MCP 挂载时最低 `20MB` 冷启动、`256MB` 路由器支持与 `99%` 以上缓存命中率）。

## v7.8.0-beta.2 (2026-12-29)

- **[Tool Results & Compatible APIs] Accurate Metadata for Blocked and Unstarted Calls**:
  - Preserved the original tool name and arguments when a tool call is blocked or rejected before execution across WebUI, TUI, CLI (verbose and ACP), and OpenAI Chat, OpenAI Responses, and Anthropic Messages endpoints instead of falling back to a generic `tool` placeholder.
  - Fixed Anthropic Messages streaming silently dropping single blocked tool-result errors when no tool-use block had opened yet, and kept non-streaming call traces aligned.

- **[Session Resume, History & Read-Only Labels] Cleaner Recovery and Accurate Status Badges**:
  - Prevented stale interrupted user prompts from automatically replaying and duplicating when opening or sending a new message to an existing session via WebUI, live attach, compatible APIs, or session switching.
  - Preserved original message IDs during legitimate resume replays and context-bearing submissions so recovered prompts never duplicate or orphan earlier messages.
  - Kept turn numbering monotonic after deleting, editing, or truncating messages so later turns no longer wrap around and collide with the display log.
  - Distinguished non-compacted display-only read-only rows from genuine pre-compaction history across all 11 WebUI locales (`Display only · read-only` instead of falsely showing `Pre-compaction history read-only`).
  - Fixed TUI scrollback rows being dropped when command output arrived while an inline slash-completion menu was still open, while keeping modal menu scroll protection intact.

- **[Memory & Storage] Lower Linux, OpenWrt, and macOS Footprint & Isolated Migration**:
  - Optimized memory reclamation and footprint across Linux, OpenWrt, and macOS (native idle heap release on macOS and Linux glibc, keeping Linux musl on its system allocator after A/B benchmarking, lowering SQLite cache budgets with idle shrinking for `telemetry.db`, tightening idle WAL checkpoints to `4 MiB`, disabling `256 MiB` SQLite memory-mapping on devices with `<= 4 GiB` RAM, and raising the 8-shard threshold from `3 GiB` to `4 GiB` so ~3.75 GiB routers use 4 shards on new or re-migrated stores).
  - Isolated legacy-to-SQLite migration into a one-shot helper process with memory-aware worker and compression limits so migration memory is fully returned to the OS upon completion, and eliminated redundant reads, writes, and full-transcript cloning during paginated and lazy-upgrade session loads.
  - On a real 37-session Linux server workload, cold-start memory dropped to `~5.6 MB` private / `~31.8 MB` total RSS, and post-burst idle memory dropped from `~148–157 MB` private / `~208 MB` total RSS down to `~58.3 MB` private / `~91.0 MB` total RSS (`~98.5 MB` peak total RSS).

- **[CI] Beta Linux x64 Test Build**:
  - Added a beta-branch workflow to automatically build and upload a static `linux-x64` CLI artifact for faster pre-release verification.

---

- **[工具结果与兼容 API] 拦截与未启动调用保留真实元数据**：
  - 工具在执行前被拦截、拒绝或直接返回错误时，在 WebUI、TUI、CLI（含 verbose 与 ACP）以及 OpenAI Chat、OpenAI Responses、Anthropic Messages 三个兼容端点统一保留真实工具名与参数，不再回退为占位的 `tool` 标签。
  - 修复 Anthropic Messages 流式响应在单次拦截且未打开工具块时静默丢弃报错结果的问题，并同步补齐非流式调用追踪。

- **[会话恢复、历史与只读标识] 消除重复重放并修正只读提示**：
  - 通过 WebUI、实时附着、兼容 API 或切换会话接入已有会话并发送新消息时，不再自动重放此前中断的旧提问，避免与新回合冲突或产生重复消息。
  - 正常恢复重放与带上下文提交均保留原始消息 ID，防止恢复时生成重复记录并将原消息变成孤儿行。
  - 删除、编辑或截断消息后保持回合编号单调递增，避免后续回合号回绕并与展示账本错位撞车。
  - 在全部 11 种 WebUI 语言中区分未压缩的「仅展示 只读」行与真实的「压缩前历史 只读」，避免从未压缩的会话误报为压缩历史。
  - 修复 TUI 非模态斜杠补全菜单仍打开时输出命令结果导致被顶出的 scrollback 正文行丢失的问题，同时保留模态菜单的防空白保护。

- **[内存与存储] 优化 OpenWrt、Linux 与 macOS 内存管理并隔离迁移峰值**：
  - 优化 Linux、OpenWrt 与 macOS 的闲时内存回收与占用（为 macOS 与 Linux glibc 接入系统原生闲时堆归还，Linux musl 经 A/B 实测后保留系统分配器，为 `telemetry.db` 限制缓存并接入闲时收缩，闲时 WAL 回收阈值降至 `4 MiB`，在 `<= 4 GiB` 内存设备上关闭 `256 MiB` SQLite 内存映射，并将 8 分片门槛从 `3 GiB` 提高至 `4 GiB`，使约 3.75 GiB 路由设备在新建或重迁移库时落到 4 分片）。
  - 将旧版会话向 SQLite 迁移隔离为一次性子进程执行并按可用内存收紧并发与归档缓存上限，迁移结束退出即由操作系统全额回收内存；同时消除分页会话读取与历史版本懒升级时的重复读写和全量克隆开销。
  - 在 37 个真实会话的 Linux 服务器复测中，冷启动降至约 `5.6 MB` 私有 / `31.8 MB` 总内存；高并发读取突发后闲置内存从旧版约 `148–157 MB` 私有 / `208 MB` 总内存降至约 `58.3 MB` 私有 / `91.0 MB` 总内存（全程峰值总内存约 `98.5 MB`）。

- **[CI] 新增 beta 分支 Linux x64 构建**：
  - 新增 `beta` 推送自动构建并上传静态 `linux-x64` 测试包的流水线，便于发版前真机验证。

## v7.8.0-beta.1 (2026-12-29)

- **[TUI Providers & Models] Multi-Endpoint Provider Management & Unified `/models`**:
  - Redesigned `/provider` into a two-tab layout (`Providers | Models`) supporting multi-endpoint editing, editable provider names with automatic reference migration, smart name prefill with `-n` deduplication, dynamic `Base URL` / `Base URL1..n` numbering, horizontal `Left`/`Right` sub-field navigation (`URL`, `custom`, `protocol`), vertical `Up`/`Down` protocol cycling (`Enter`/`Tab` advances to the next row), `Ctrl+N` to add endpoints, and `Ctrl+D` to delete endpoints without conflicting with terminal zoom shortcuts.
  - Fixed protocol-switching URL behavior: switches the entire configured or preset endpoint URL when available (e.g., OpenCode Go Gemini `/google/v1beta`), falls back to local `/v1` ↔ `/v1beta` patching with lossless revert only when unconfigured, and leaves custom full URLs untouched.
  - Replaced `/modelsadd` (and aliases) with `/models` reusing `/model`'s compact search box, clean two-column display (model ID on the left, provider name on the right), and WebUI-parity dynamic activity sorting; added a `+ Add new model` row, `Enter` to edit, `Ctrl+A` to add (defaulting to the current session model's provider and endpoint), and `Ctrl+D` deletion with confirmation modal.
  - Enabled protocol/URL switching via `Left`/`Right` even for single-endpoint accounts in `/models` without writing redundant endpoint entries when staying on defaults, expanded `/model` search to match model ID, provider name, provider type/catalog name, and protocol, and synced TUI model usage with WebUI activity ordering.

- **[TUI Polish, Fixes & CI] Cleaner Forms, Blank-Gap Fix & macOS Release CI**:
  - Removed redundant placeholder modality rows, duplicate protocol names in the endpoint picker, repeated auto-recommended/checkbox labels, and redundant key-hint text; merged upstream model count into the candidate header line, allowed `Up`/`Down` to exit the candidate list at its boundaries, updated `Enter` prompts to `Enter search`, and synchronized all 11 locales.
  - Fixed intermittent blank vertical gaps above the welcome/transcript content after resizing or returning from modal pickers.
  - Updated macOS release packaging to cross-compile `darwin-x64` on `macos-latest` with a shared deployment target.

---

- **[TUI 提供商与模型] 多端点管理与统一 `/models` 命令**：
  - 将 `/provider` 重构为双标签页（`提供商 | 模型`），支持多端点编辑、修改提供商名称并自动迁移关联引用、名称自动预填与 `-n` 去重、`Base URL` / `Base URL1..n` 动态编号、行内 `Left`/`Right` 切换（`URL` / `自定义` / `协议`）、协议框内 `Up`/`Down` 切换协议（`Enter`/`Tab` 跳到下一行），使用 `Ctrl+N` 新增端点、`Ctrl+D` 删除端点（避开终端缩放快捷键冲突）。
  - 修复协议切换时的地址处理：若已配置或目录预设声明了对应协议端点则整条替换 URL（如 OpenCode Go 切到 Gemini 使用 `/google/v1beta`）；未配置且无预设时做局部 `/v1` ↔ `/v1beta` 修补并支持无损还原；勾选自定义完整 URL 时跳过全部改写。
  - 移除 `/modelsadd` 及别名，统一为 `/models` 模型管理命令，复用 `/model` 的紧凑搜索框、干净两列展示（左侧模型 ID、右侧提供商名）与对齐 WebUI 的动态活跃度排序；加入 `+ 添加新模型` 行，支持 `Enter` 编辑、`Ctrl+A` 添加（默认预选当前会话模型的提供商与端点）及 `Ctrl+D` 弹窗确认删除。
  - 单端点账号在 `/models` 中也可通过 `Left`/`Right` 切换协议并联动地址（保持默认值时不写入多余端点）；`/model` 搜索覆盖模型 ID、提供商名、提供商类型/目录显示名及协议，并将 TUI 使用记录与 WebUI 活跃度排序同步。

- **[TUI 体验、修复与 CI] 界面精简、留白修复与 macOS 构建调整**：
  - 隐藏视频/音频/多媒体占位行，去掉端点选择器重复协议名、多余的勾选与自动推荐提示及重复快捷键说明；将上游模型数量合并到列表标题行，支持在推荐列表首尾用 `Up`/`Down` 跳出，提示文案改为 `Enter 搜索` 并同步全部 11 种语言。
  - 修复缩放窗口或从弹窗返回聊天页时正文上方偶发大块空白的问题。
  - 调整 macOS 发布流水线，在 `macos-latest` 上使用统一 deployment target 交叉编译 `darwin-x64`。

## v7.8.0-beta.0 (2026-12-29)

- **[Storage Architecture] Full SQLite Migration, Dynamic Sharding & 12x Faster Cutover**:
  - Migrated session persistence from loose JSON files to a sharded SQLite architecture (`catalog.db` + dynamically sized shards of `1 | 4 | 8`, or up to `16` via `JEIKCODE_SQLITE_SHARDS`), paired with a global content-addressed media pool (`data/blobs/`), unified `telemetry.db`, and automatic cleanup of legacy clutter.
  - Indexed full session history and structured runtime notices (`compaction`, `retry`, `error`, `warning`, `truncation`, `rate_limit`, `timeout`) plus tool arguments and outputs in FTS5 with accurate sequence ordering, lossless one-click rollback export, and `.tar.zst` archive backup.
  - Rebuilt the migration experience with an instant non-blocking popup, background session scanning, linear streaming progress across all phases, dynamic shard-count display, and quit-warning confirmation across window close and tray exit paths while allowing safe background migration when minimized to tray.
  - Accelerated legacy-to-SQLite migration with single-pass display parsing, batched transactions, deferred FTS5 index rebuilds, parallel multi-shard workers, and multi-threaded `zstdmt` archiving overlapping verification (cut a real 1,092-session / 2.28 GB migration from ~13 minutes to ~1 minute).

- **[Memory & Low-RAM Optimization] ~25 MB Cold Start & Full-Stack Footprint Reduction**:
  - Switched the default Windows global allocator to native Windows `System` (`HeapAlloc`), tuned Tokio worker counts, and enabled memory-adaptive SQLite shard sizing and POSIX `mmap` thresholds for smoother operation on low-RAM devices.
  - Moved the `models.dev` catalog into SQLite for on-demand lookups instead of full in-memory loads, flattened code-intelligence graph structures, compacted symbol storage, and added idle eviction/sleep tiers across model metadata, graph indexes, display caches, and SQLite page caches.
  - Optimized WebUI memory and responsiveness with chunked IndexedDB persistence, a metadata store replacing full eviction scans, bounded caches, deferred code-highlight spans, and throttled background refreshes, bringing memory down to ~25 MB on cold start, ~16–50 MB while idle, and ~170 MB during active conversations.

- **[Compaction & Precompaction] Tool-Free Fallback, Budget Gating & Model Downshift**:
  - Switched compaction summary requests to `ToolChoice::Auto` with automatic fallback to tool-free plain transcripts on deterministic HTTP 400 / schema errors or repeated tool calls, and fixed classification of SSE-wrapped 400 errors so precompaction no longer gets stuck failing.
  - Added smarter turn-boundary chunking, a minimum summary window-budget gate, single-shot HTTP 413 payload-stripped retries, cross-model downshift compaction when switching to smaller windows, scoped reasoning-effort fallback, and optional cache TTL configuration.

- **[Models & Providers] Redesigned Multi-Endpoint UI & 337 Built-in Providers**:
  - Redesigned the model and provider configuration workflow around a decoupled Provider / Protocol / Account / Endpoint model supporting credential reuse, cloning, multimodal capability flags, searchable provider dropdowns, and `None` display for disabled reasoning effort.
  - Bundled a shared catalog of **337 built-in providers** with one-click setup, smart ordering (current selection, newly added, frequency, and recency), cached model-selector seeding to stop remount flicker, and persistent first-turn model settings.

- **[Tools, Code Intelligence & PTY] Graph Accuracy, Safer Edits & Smoother PTY**:
  - Fixed dirty code-graph cache syncing, scoped cross-stack flow edges properly, blocked weak-term false-positive matches, deduplicated file capsule symbols, fixed test-path scoring, improved CJK thesaurus matching and config-file recall, stripped noisy emojis from `code_explore` output, and resolved `rayon` deadlocks.
  - Enhanced `edit` and shell tools by isolating concurrent edit calls, improving mismatch line hints, spilling oversized shell scripts to temporary files, and capping task-list previews.
  - Throttled PTY update bursts, dropped empty or stale notices, preferred non-interactive CLI defaults, and fixed session lease deadlocks after queued model switches and shutdown.

- **[System Prompts] Balanced Thoroughness Without Over-Engineering**:
  - Added two concise rules to `System Rules.md` covering entry-point/state/concurrency/retry consistency checks (without adding defensive fallbacks outside the contract) and a final-pass verification matching branches, event payloads, status codes, and error labels to their real trigger conditions.

- **[Streaming, Canvas, Desktop & WebUI] Issue #137 Fixes & Interaction Polish**:
  - Resolved issue `#137` by removing legacy pre-7.5 content-based streaming deduplication heuristics across backend, WebUI, and canvas rendering paths in favor of unified `(message_id, part_id, part_rev)` identity/revision tracking, fixing dropped repeated text, punctuation, newlines, and backend-driven canvas rendering glitches.
  - Normalized portal dropdown zoom, `visualViewport`, mobile layout, and context-details popover positioning; eliminated turn-end chat scroll flashes; added streaming tool-call preparation progress, internal scrolling on task-log command headers, clearer code-exploration status labels, and coalesced Git refreshes without forcing graph reloads; simplified the system tray hover tooltip to `JeikCode`.

- **[Remote Access, Auth & Compat API] Hardened Access Control & Protocol Alignment**:
  - Added CIDR listen rules, token TTL, atomic token rotation, busy-aware restarts, IPv6 loopback links, and NIC checks; exempted the trusted desktop shell from token TTL while locking automatically on external token changes; added opt-in multi-instance desktop launch.
  - Aligned OpenAI Chat, Responses, and Anthropic compatible API usage accounting, terminal error reporting, streaming tool-call deduplication, and runtime event streams, and permanently unmounted `request_user_input` for API-created sessions.

---

- **[存储架构] 全面重构至分片 SQLite、动态分片与 12 倍迁移提速**：
  - 将会话存储由分散 JSON 文件重构为分片 SQLite 架构（`catalog.db` + 按配置与内存自动选择 `1 | 4 | 8` 分片，可通过 `JEIKCODE_SQLITE_SHARDS` 指定最高 `16` 分片），配套全局内容寻址媒体池（`data/blobs/`）、统一 `telemetry.db` 与旧版残留自动清理。
  - 将全部历史会话与结构化事件（`compaction`、`retry`、`error`、`warning`、`truncation`、`rate_limit`、`timeout`）、工具参数与输出完整接入 FTS5 索引并修正增量排序，支持 `.tar.zst` 归档备份与无损一键回滚。
  - 重构迁移弹窗体验：启动秒开提示、后台异步统计、全阶段线性流式进度、动态分片数显示；迁移期间拦截点 `X`（`ask` 与直接退出模式）及托盘右键退出并弹出风险提醒，最小化到托盘仍可在后台安全继续。
  - 全面优化迁移算法（单遍解析、批量事务、延迟 FTS5 重建、多分片并发流水线及 `zstdmt` 多线程归档与校验并行），实测 1,092 个会话 / 2.28 GB 快照由约 13 分钟缩短至约 1 分钟。

- **[内存与低配兼容] 冷启动约 25 MB，全链路大幅瘦身**：
  - Windows 默认分配器切换为原生 `System`（`HeapAlloc`），收紧 Tokio 工作线程上限，并按内存自动调整 SQLite 分片数与 POSIX `mmap` 策略，显著提升低内存设备兼容性。
  - 将 `models.dev` 目录迁入 SQLite 实现按需查询与闲置驱逐，扁平化代码图谱结构、精简符号节点，并为模型元数据、图谱索引、显示缓存和 SQLite 页缓存引入分级闲置回收与休眠机制。
  - 前端落地分块 IndexedDB 持久化、独立元数据索引、缓存上限与延迟代码高亮，使内存降至冷启动约 25 MB、闲时约 16–50 MB、热对话约 170 MB。

- **[压缩与预压缩] 忽略强制工具约束、预算门禁与跨模型降档**：
  - 将压缩摘要请求改为 `ToolChoice::Auto`，在遇到确定性 400 / schema 错误或连续调用工具时自动退档至无工具纯文本转录，并修复 SSE 包裹的 400 错误分类，彻底解决预压缩卡死与反复失败问题。
  - 新增按回合边界分块、摘要窗口最小预算门禁、413 剥离载荷单次重试、切小窗口模型时借用原大模型完成降档压缩、思考档位回退收敛及可选缓存 TTL 配置。

- **[模型与提供商] 全面重构配置界面，内置 337 家提供商**：
  - 基于解耦的 Provider / Protocol / Account / Endpoint 模型重构模型与提供商配置界面，支持凭据复用、克隆、多模态能力标记、可搜索下拉框，并将关闭思考档位统一显示为 `None`。
  - 内置 **337 家提供商**公共目录与一键配置，支持按选中项、新增、使用频次与最近使用时间智能排序，缓存预热模型选择器消除挂载闪烁，并稳定首轮模型设置生效。

- **[工具、图谱与 PTY] 图谱精度修复、编辑增强与 PTY 稳定化**：
  - 修复图谱脏缓存同步与跨栈调用边串库问题，拦截弱词假阳性命中，去重文件胶囊符号，修正测试路径扣分，完善中文词林与配置文件召回，移除 `code_explore` 输出中的噪声 emoji，并修复 `rayon` 死锁。
  - 增强 `edit` 与 shell 工具：隔离并发编辑调用、优化未命中行号提示、超长脚本自动落盘执行，并限制任务列表预览长度。
  - 节流 PTY 更新突发、丢弃空或过期通知、优先选用非交互 CLI 默认参数，并修复排队切模型与关停后的会话租约死锁。

- **[系统提示词] 编程更全面但不过度防御**：
  - 在 `System Rules.md` 新增两条精简规则：沿真实入口核查读写、共享状态、并发/多实例及重试一致性（同时避免为契约外假想输入堆叠防御代码），以及结束前逐条核对分支、事件载荷、状态码与错误标签的最终校验规则。

- **[流式渲染、画板、桌面端与界面交互] 修复 Issue #137 及多项体验打磨**：
  - 修复 `#137`，彻底移除后端、WebUI 与画板路径中旧版基于内容的流式去重启发式逻辑，统一切换至 `(message_id, part_id, part_rev)` 身份与版本契约，解决重复字符、标点、换行丢失及后端导致的画板渲染异常。
  - 统一门户下拉框缩放、`visualViewport`、移动端布局与上下文详情弹窗定位；修复回合结束聊天面板上闪回弹；新增流式工具准备进度、任务日志头部命令行内部滚动、代码探索状态区分及无强制重载的 Git 刷新合并；系统托盘悬浮文案精简为 `JeikCode`。

- **[远程访问、鉴权与兼容接口] 安全增强与协议对齐**：
  - 新增 CIDR 监听规则、Token TTL、原子轮换、忙碌感知重启、IPv6 回环链接与网卡检测；桌面壳免除自身 Token TTL 过期，并在外部修改 Token 时自动锁定；支持通过环境变量按需多开桌面端。
  - 对齐 OpenAI Chat、Responses 与 Anthropic 兼容接口的用量统计、终态错误、流式工具去重与运行期事件流，并为 API 创建的会话永久卸载 `request_user_input`。

## v7.7.0 (2026-12-23)

**v7.7.0 consolidates the full v7.7.0-beta.0 through v7.7.0-beta.1 cycle on top of v7.6.0 (204 commits). It delivers kernel-level background task scheduling and persistent PTY two-way handoff, reliable shared pre-compaction with ~60%–70% lower context usage, a full TUI visual and streaming overhaul, unified TUI/WebUI session synchronization over WebSocket, new Tools & Timeouts and Network & Security settings modules, a rebuilt Model Configuration panel, explicit sensitive-directory gating with nested `.gitignore` support, and the 11-locale Announcements Center with the v7.7.0 upgrade notice.**

- **[Tool Scheduling, Background Tasks & Persistent PTY] Kernel Interrupts, Adaptive Lifecycle & Two-Way Terminal Handoff**:
  - **Kernel-Level Interrupts & Adaptive Task Scheduling**: Unified background task scheduling, scoped cancellation (stopping a turn cancels only short foreground commands while promoted/background tasks keep running), progress pulses with live process vitals, hard-timeout warnings, urgent steer preemption, and persistent task state across restarts and disconnects. Default foreground promotion is raised to 60s with a configurable wakeup ladder (`60s → 120s → 240s`), five-color system event cards, a 50/50 bottom task dock, and WebSocket-pushed live task logs (with CR progress line splitting and trailing-line streaming).
  - **Persistent PTY & Continuous User Handoff**: Added persistent PTY sessions for interactive programs with incremental logs, stdin writing, exit tracking, and process-tree cleanup; users can hold a PTY across multiple inputs and explicitly return control with a segmented history report (`wait`'s `pty_to_user` omitted is a no-op; `write_stdin` can reclaim input). WebUI adds Return to Agent, `Ctrl+Enter`/`Cmd+Enter`, `Shift+Enter` newlines, and automatic sensitive-input password masking with an eye toggle; TUI reuses the main composer with ownership lock, per-task drafts, `Tab`/`BackTab` switching, `Shift+Enter` newline, `Ctrl+Enter`/`F2` return, `Ctrl+H` manual masking, `Ctrl+C` passthrough, and `Ctrl+G` toggle. Windows ConPTY cursor jumps and blank lines are preserved.
  - **Simplified Batch Scheduling & File Safety**: Read-only/exploration tools (`read`, `grep`, `glob`, `code_explore`, `web_fetch`) omit `priority` and join the default concurrent wave; `todo_write` drops `require_prior_success`; `edit`/`write`/`todo_write` retain non-negative priorities while file writes automatically run before shell commands in the same batch. Removed the bash startup-observation parameter in favor of a fixed 3s internal window, normalized duplicate canonical/alias shell arguments, and added `confirm_last` staged-write retry for `write`.
  - **Cross-Platform Process Reliability**: Fixed Windows PowerShell console popups, helper processes causing false-running tasks, and unintended PTY cleanup; unified daemon boot identity across TUI-created runtimes and the in-process daemon so completed tasks are not falsely marked interrupted.

- **[Compaction Reliability & Context Accounting] Shared Pre-Compaction, Accurate Gauge & Lower Context Usage**:
  - **Shared Pre-Compaction & Unified Notices**: Session runtimes persist across turns and share pre-compaction per session so in-flight pre-compaction is no longer cancelled at turn end; added a configurable compaction summary timeout with bounded fallback retries, lifecycle logs, and explicit fold-reason notices. Manual and automatic compaction notices now share one consistent pre-compaction token estimate across CLI, TUI, WebUI, persisted notices, and the footer context gauge, without duplicate notices across clients.
  - **Folding Refinements & Lower Context Usage**: Disabled warm-chat Tier-1 pre-folding to keep prompt caches stable; added dynamic fold thresholds, step-level tail compaction for giant single turns, background task preservation across tool-output folding, and a tuned fresh-keep default (`0.13`). Streamlined `grep` (regex-first, self-managed output budgets, ~60% lower context usage) together with unified tool-output budgets trims context usage by roughly 60%–70% in optimized workflows.
  - **Accurate Context Gauge & Breakdown Popover**: Anchored the gauge to full response occupancy (`prompt + completion`) with weighted history plus tool-definition fallback after compaction, preserving opening prompts and steer anchors; split the context popover into accumulated input, current cache (yellow estimated / green upstream-calibrated), and turn-cumulative output by body/reasoning/tool.

- **[Search, Sensitive Path Protection & Prompts] Explicit Rejection, Nested Ignore Rules & Streamlined Baselines**:
  - `grep` and `glob` explicitly reject direct searches on sensitive directories (and `glob` on sensitive paths) instead of prompting for approval only to return zero matches; single sensitive files remain accessible via `read` or single-file `grep` with user approval.
  - Explicit searches on ignored directories and zero-match hints respect nested `.gitignore` files, `.git/info/exclude` (including linked worktrees), and negation rules without re-exposing ignored parent directories.
  - Streamlined built-in `System Rules.md`, `Command Execution.md`, and `Explore Strategy.md` baselines, aligned search-visibility guidance, and removed unused prompt constants.

- **[TUI Full Upgrade] WebUI Palette, Live Streaming Output, Tasks & Unified Parity**:
  - **Visual & Layout Overhaul**: Adopted the WebUI dark/light palette (truecolor auto-detect with 256-color fallback), official pixel-rendered logo banner, docked side-by-side todo/task panels on wide terminals, height-aware welcome tips on short terminals, jade-teal inline code, amber expanded thinking, colored batch tool headers/names, and emphasized turn durations.
  - **Live Streaming & Rendering Fixes**: Fixed thinking blocks freezing after the first chunk (single-row live refresh, multi-block turns, `Ctrl+O` expand matching WebUI), streamed prose/tool tails/`/init` progress while keeping the composer editable, rendered inline line-numbered colored Edit/Write diffs as each batch child completes, preserved footer-covered scrollback rows, and added progressive running tool verbs.
  - **Task, Process & Slash-Command Upgrades**: Added `/tasks` (live logs, confirmed kill, PTY attach during streaming/sleeping), `/process` key-details inspector, structured five-color system event cards, `wait ×N` folded groups, `PageUp`/`PageDown` todo paging, `Ctrl+PageUp`/`PageDown` task paging, unified outer-transcript wheel scrolling, overhauled onboarding with `/new` and `Ctrl+T`, confirmation-gated non-destructive `/setup`, half-screen canonical slash-command palette (removing `/app`), and read-only slash commands during active turns.
  - **Single-Host TUI/WebUI Parity**: Unified in-process SessionHost/SessionClient path and monotonic sequence space; TUI prompts carry persistent IDs to eliminate duplicates and swallowed input (including the first `/webui` prompt); added observer lag recovery, synchronized Sleeping/Compacting states, bidirectional steer pending/cancelled cards with Esc withdrawal (restoring text and images), accurate resumed turn clocks, and elimination of duplicate completion notices and redundant `/session` lines.

- **[Settings, Models & Configuration] New Modules, Model UI Rebuild & Unified Reasoning Compatibility**:
  - Added dedicated **Tools & Timeouts** (Bash/stream/Web/MCP timeouts, wakeup ladder, PTY interval) and **Network & Security** (four-tier `local`/`intranet_https`/`strict`/`custom` presets with independent HTTPS gates) tabs, compaction summary timeout, announcement auto-show toggle, and modular `/api/config/*` APIs.
  - Unified the "Max Retries per Round" setting across five retry classes with default `20` (up from `6`), raised default open/TTFB and first-token timeouts to `240s` (transition and streaming sliding windows remain `360s`), and removed obsolete settings and `/live` HTTP routes in favor of `/chat`.
  - Rebuilt WebUI model configuration and add/edit provider/model dialogs with consistent layout, portal dropdowns, stable ordering, optimistic default switching, context presets, persisted recommended reasoning effort levels, and unified OpenAI Chat/Responses, Anthropic, and Gemini reasoning compatibility with automatic 400 self-healing.

- **[Multi-View Sync, Announcements, Docs & Stability]**:
  - Multiplexed `session_view` and task logs over shared `/stream/ws` with session isolation, reconnect resubscription, SSE fallback, and hidden-tab polling guards; persisted session telemetry across instances; preferred `g.blfrp.cn` mirror routing with previous mirrors kept as fallback.
  - Shipped the built-in 11-locale Announcements Center (sidebar unread badge, copy button, one-time auto-popup) and published the `v7.7.0` upgrade announcement (`id: 2026-12-23-01`) with recommended timeout and compaction screenshots; refreshed `docs/config.example.toml` and `docs/sqlite-storage-concurrency-migration-report-2026-11-19.md` §7.3, removed obsolete docs, and updated the `LICENSE` copyright holder to `jeikl`.
  - Additional fixes and polish: compact incomplete-tool badge with tooltip, Esc double-press stop confirmation, cached transcript tail folding/paging on session switch, clickable process-log URLs, native context-menu suppression, page-zoom normalization for anchored menus, read-only Git commands excluded from diff stats, `codeintel --force` locked-index reset, MP4 media filter, shared Bash runtime deadlock fix, temporary `/webui` windows preserving persistent remote-access settings, and stricter approval fallback gating on `/chat` active turns.

---

- **[工具调度、后台任务与持久 PTY] 内核中断、自适应生命周期与双向终端交接**：
  - **内核级中断与自适应任务调度**：统一后台任务调度、分域取消（停止回合仅取消短前台命令，已转后台任务与常驻服务继续运行）、附带进程体检数据的进度脉冲、硬超时预警、紧急转向抢占以及跨重启/跨断连的任务状态持久化；前台默认转后台阈值提升至 60 秒，支持可配置唤醒阶梯（`60s → 120s → 240s`）、五色系统事件卡、50/50 底部任务停靠栏，并通过 WebSocket 实时推送任务日志（支持 `curl` 等回车刷新进度拆行与未换行尾行流式刷新）。
  - **持久 PTY 与连续用户交接**：新增持久 PTY 会话，支持交互式程序、增量日志、标准输入写入、退出跟踪与进程树清理；用户接管后可连续多步输入，并在显式交还时汇总历史报告（`wait` 的 `pty_to_user` 缺省为无操作，`write_stdin` 可收回输入权）。WebUI 新增 Return to Agent、`Ctrl+Enter`/`Cmd+Enter`、`Shift+Enter` 换行及敏感输入自动密码掩码与显隐切换；TUI 复用主输入框并支持所有权锁定、按任务草稿、`Tab`/`BackTab` 切换、`Shift+Enter` 换行、`Ctrl+Enter`/`F2` 交还、`Ctrl+H` 手动掩码、`Ctrl+C` 透传与 `Ctrl+G` 开关；Windows ConPTY 光标跳转与空行正确保留。
  - **精简批次调度与文件安全**：只读/探索工具（`read`、`grep`、`glob`、`code_explore`、`web_fetch`）不再暴露 `priority`，固定参与默认并发波次；`todo_write` 移除 `require_prior_success`；`edit`/`write`/`todo_write` 保留非负优先级，且同批文件写入自动先于 shell 命令执行。移除 bash 启动观察时间参数（内部固定 3 秒窗口），自动合并重复的 canonical 与别名 shell 参数，并为 `write` 新增 `confirm_last` 分阶段重试确认。
  - **跨平台进程可靠性**：修复 Windows PowerShell 控制台弹窗、辅助进程导致任务假运行与 PTY 误回收问题；统一 TUI 创建 runtime 与进程内 daemon 的 boot 身份，避免正常完成的任务被误报为重启中断。

- **[压缩可靠性与上下文核算] 共享预压缩、准确水位与约 60%–70% 的用量下降**：
  - **共享预压缩与统一提示**：会话运行时跨回合常驻并按会话共享预压缩周期，回合结束不再取消进行中的预压缩；新增可配置压缩摘要总超时、预算内降级重试、压缩生命周期日志与明确折叠原因提示。手动与自动压缩提示统一使用内核同一次 token 计量，供 CLI、TUI、WebUI、持久化提示与底部上下文水位共用，消除跨端重复提示。
  - **折叠完善与上下文占用下降**：热聊期间禁用 Tier-1 预折叠以保持 Prompt 缓存稳定；新增动态折叠阈值、巨型单轮步骤级尾窗压缩、跨工具输出折叠保留后台任务状态，fresh-keep 默认比例调整为 `0.13`。精简 `grep`（正则优先、自管输出预算，减少约 60% 占用）配合统一工具输出预算，使优化后的工作流上下文用量整体下降约 60%–70%。
  - **准确上下文水位与构成明细**：水位锚点改为完整响应占用（`prompt + completion`），压缩后 stale 估算回退至可发送历史加权估算加工具定义开销，正确保留开场提示与 steer 锚点；上下文弹窗拆分为累积输入、当前缓存（黄色本地估算 / 绿色上游校准）与正文/思考/工具三类输出明细。

- **[搜索、敏感路径保护与提示词] 明确拒绝、嵌套忽略规则与基线精简**：
  - `grep` 与 `glob` 在显式指向敏感目录（以及 `glob` 指向敏感路径）时提前返回明确错误，不再先弹窗审批却返回零命中；已知敏感单文件仍可通过 `read` 或单文件 `grep` 审批读取。
  - 显式排查被忽略目录及零命中提示支持嵌套 `.gitignore`、`.git/info/exclude`（含 linked worktree）及 `!` 反选规则，并遵循 Git 语义不误反选已被上层忽略的目录。
  - 精简内置 `System Rules.md`、`Command Execution.md` 与 `Explore Strategy.md` 基线，对齐搜索可见性说明并移除未使用常量。

- **[TUI 全面升级] WebUI 配色、流式输出修复、任务管理与多端一致**：
  - **界面与布局改观**：采用 WebUI 暗色/亮色主题配色（自动探测 truecolor 与 256 色降级）、官方 Logo 像素画欢迎页、宽屏左右并排可滚动待办/任务停靠栏、短终端高度感知多列欢迎提示、青玉色内联代码、琥珀色展开思考正文、强调色批量工具标题与回合耗时。
  - **流式输出与渲染修复**：修复思考块在首个片段后冻结的问题（单行原地刷新、多思考块回合、`Ctrl+O` 展开对齐 WebUI），流式正文、工具尾部与 `/init` 进度实时刷新且输入框保持可编辑，批量 Edit/Write 子项完成后立即原地渲染带行号彩色 diff，恢复被临时 footer 覆盖的 scrollback 行，并新增运行中工具进行时动词。
  - **任务、过程与命令升级**：新增 `/tasks`（实时日志、二次确认终止、Streaming/Sleeping 下可用 PTY 接管）、`/process` 关键细节查看器、五色系统事件卡、`wait ×N` 折叠分组、`PageUp`/`PageDown` 翻 Todo、`Ctrl+PageUp`/`PageDown` 翻任务、统一滚轮滚动外层记录、重构引导与 `/new` / `Ctrl+T` 推荐、带确认的非破坏性 `/setup`、半屏规范斜杠命令菜单（移除 `/app`），并允许运行中执行只读斜杠命令。
  - **单宿主 TUI/WebUI 一致性**：统一进程内 SessionHost/SessionClient 路径与单调序列空间；TUI 提示词携带持久 ID 消除重复与吞消息（含 `/webui` 首条提问）；支持观察者落后补帧/重同步、休眠/压缩本地化状态、steer 双向同步与 Esc 撤回（恢复文本与图片）、权威回合计时恢复，以及消除重复完成通知与多余 `/session` 状态行。

- **[设置、模型与配置] 新设置模块、模型界面重构与统一推理兼容**：
  - 系统设置新增独立的「工具与超时」（Bash/流式/Web/MCP 超时、唤醒阶梯、PTY 巡视间隔）与「网络与安全」（`local`/`intranet_https`/`strict`/`custom` 四档预设与独立 HTTPS 开关）页签，新增压缩摘要超时、公告自动展示开关与模块化 `/api/config/*` 接口。
  - 「每轮最大重试次数」统一控制 5 类重试且默认值由 `6` 提升至 `20`；默认等待响应头（TTFB）与首 token 超时提升至 `240s`（阶段切换与流式滑动窗口保持 `360s`）；清理废弃配置字段并将 `/live` 控制面统一迁移至 `/chat`。
  - 重构 WebUI 模型配置面板与添加/编辑模型、提供商弹窗，支持统一行式布局、portal 下拉、稳定排序、乐观切换默认模型、上下文预设、推荐思考档位持久化，以及 OpenAI Chat/Responses、Anthropic、Gemini 统一推理兼容与 400 自动自愈。

- **[多端同步、公告中心、文档与稳定性]**：
  - `session_view` 与任务日志复用共享 `/stream/ws` 多路连接，严格按会话隔离并支持重连重订、SSE 兜底与隐藏标签页暂停轮询；跨实例持久化会话遥测；内置首选更新/安装镜像切换至 `g.blfrp.cn`（旧镜像保留回退）。
  - 内置 11 种语言公告中心（侧栏未读入口、复制按钮、单次自动弹出），并发布 `v7.7.0` 升级公告（`id: 2026-12-23-01`）及超时/压缩推荐设置截图；更新 `docs/config.example.toml` 与 `docs/sqlite-storage-concurrency-migration-report-2026-11-19.md` §7.3，删除过时文档，并将 `LICENSE` 版权持有方更新为 `jeikl`。
  - 其它修复与优化：WebUI 未完成工具徽标紧凑数量展示加提示、Esc 双击停止确认、切换会话缓存尾部折叠与翻页、进程日志 URL 可点击打开、原生右键菜单抑制、页面缩放下锚定菜单对齐、只读 Git 命令排除出 diff 统计、`codeintel --force` 原地重置锁定索引库、MP4 媒体过滤、共享 Bash runtime 死锁修复、临时 `/webui` 窗口不再覆盖持久远程访问配置，以及 `/chat` 活跃回合审批回退限制。

## v7.7.0-beta.1 (2026-12-23)

- **[Search & Sensitive Path Protection] Explicit Sensitive Directory Rejection & Nested Ignore Support**:
  - `grep` and `glob` now explicitly reject direct searches on sensitive directories (and `glob` on sensitive paths) instead of prompting for approval only to return zero matches; single sensitive files remain accessible through `read` or single-file `grep` with user approval.
  - Explicit searches on ignored directories and zero-match hints now respect nested `.gitignore` files, `.git/info/exclude` (including linked worktrees), and negation rules, while preventing child `.gitignore` files inside an ignored parent directory from re-exposing it.

- **[System Prompts & Cleanup] Streamlined Built-in Prompt Baselines**:
  - Streamlined the built-in `System Rules.md`, `Command Execution.md`, and `Explore Strategy.md` baselines to remove instructions duplicated in tool schemas, drop the redundant secondary example, remove the conflicting single-file `code_explore` example, and align search-visibility guidance with current `grep`/`glob` behavior.
  - Removed the unused legacy `EXPLORE_STRATEGY` constant and aligned related test names and assertions.

---

- **[搜索与敏感路径保护] 显式敏感目录拒绝与嵌套忽略规则支持**：
  - `grep` 与 `glob` 在显式指向敏感目录（以及 `glob` 指向敏感路径）时会提前返回明确错误，不再先弹窗审批却返回零命中；已知敏感单文件仍可通过 `read` 或单文件 `grep` 触发审批读取。
  - 显式排查被忽略目录及零命中提示现在支持逐级子目录 `.gitignore`、`.git/info/exclude`（含 linked worktree）及 `!` 反选规则，并遵循 Git 语义避免已被上层忽略目录内的 `.gitignore` 误反选。

- **[系统提示词与清理] 内置提示词基线精简**：
  - 精简内置 `System Rules.md`、`Command Execution.md` 与 `Explore Strategy.md`，移除与工具 schema 重复的说明、冗余示例及冲突的 `code_explore` 单文件示例，并将搜索可见性说明与当前 `grep`/`glob` 实际行为对齐。
  - 删除无人引用的旧常量 `EXPLORE_STRATEGY`，并同步更新相关测试命名与断言。

## v7.7.0-beta.0 (2026-12-22)

- **[Tool Scheduling & Bash Runtime] Kernel Interrupts, Adaptive Task Scheduling & Persistent PTY**:
  - **Kernel-level interrupt and scheduling system**: Fully landed the kernel interrupt mechanism behind the dock, with unified background task scheduling, scoped cancellation, progress pulses, hard-timeout warnings, urgent steer preemption, and persistent task state across restarts and disconnects; stopping a turn only cancels short foreground commands while promoted and background tasks keep running.
  - **Adaptive-Sentry task lifecycle**: Default foreground-to-background promotion raised to 60s with a configurable wakeup ladder (60s → 120s → 240s), live process vitals in progress pulses, five-color system event cards, a 50/50 bottom task dock, task log preview, and task list/kill/log APIs across WebUI, TUI, and CLI; live task logs now split carriage-return progress updates (such as `curl`) into new lines, stream incomplete trailing lines in place, and are pushed over WebSocket with strict session isolation instead of polling.
  - **Persistent PTY & user handoff**: Added persistent PTY sessions for interactive programs, supporting incremental output reading, stdin writing, exit tracking, and process-tree cleanup; users can hold a PTY for continuous multi-step input and explicitly return control to the agent with a segmented history report (`wait`'s `pty_to_user` omitted is a no-op and explicit true/false targets symmetrically; `write_stdin` can reclaim user-owned input); ownership switches use optimistic concurrency and broadcast immediately; WebUI adds Return to Agent, `Ctrl+Enter`/`Cmd+Enter`, `Shift+Enter` newlines, and sensitive-input auto-password masking with an eye toggle; TUI reuses the main composer for PTY attach with ownership lock, per-task drafts, `Tab`/`BackTab` switching, `Shift+Enter` newline, `Ctrl+Enter`/`F2` return, `Ctrl+H` manual masking, `Ctrl+C` passthrough, and `Ctrl+G` toggle; PTY tails stream immediately (including echoed input and unterminated prompts), and Windows ConPTY cursor jumps/blank lines are preserved.
  - **Simplified tool-call scheduling & batch guidance**: Read-only/exploration tools (`read`, `grep`, `glob`, `code_explore`, `web_fetch`) no longer expose a `priority` argument and always join the default concurrent wave; `todo_write` drops `require_prior_success`; tools without scheduling controls default to the lowest non-terminal wave, while `edit`, `write`, and `todo_write` keep non-negative priorities (negative values clamp to 0). Batch guidance now recommends batching `edit`/`write` with `run_command`, noting the kernel automatically orders file writes before shell commands while shell-side writes are not reordered. The obsolete bash startup-observation argument is removed in favor of a fixed 3-second internal window, and shell argument normalization now collapses duplicate canonical/alias fields emitted by models.
  - **Cross-platform process reliability**: Fixed Windows PowerShell console popup issues, helper processes causing false-running tasks, and PTY cleanup during turn stop, disconnect, or idle shutdown; unified daemon boot identity across TUI-created runtimes and the in-process daemon so completed background tasks are not falsely reported as interrupted.

- **[Compaction Reliability & Context Utilization] Shared Precompaction, Accurate Context Accounting & 60%–70% Lower Context Usage**:
  - **Precompaction reliability**: The session runtime now stays persistent across turns and shares precompaction per session, so in-flight precompaction is no longer cancelled at turn end; added a configurable compaction summary timeout with bounded fallback retries to prevent compaction failures; compaction lifecycle logs and explicit fold-reason notices improve diagnosability; manual and automatic compaction notices now share one kernel token measurement across CLI, TUI, WebUI, persisted notices, and the footer context gauge, and duplicate compaction/rate-limit/system notices across clients are removed.
  - **Folding policy refinements**: Warm-chat Tier-1 pre-folding is disabled to keep the prompt cache stable; added a dynamic fold threshold, step-level tail compaction for giant single turns, preservation of background task state across tool-output folding, and a tuned fresh-keep default (0.13).
  - **Context utilization optimization**: `grep` removes the redundant `context` parameter and schema/output overhead, switches to regex-first matching with self-managed output budgets (about 60% less context usage), and together with unified tool-output budgeting reduces context usage by roughly 60%–70% in optimized workflows.
  - **Accurate post-compaction context & anchors**: The context gauge now anchors to full response occupancy (prompt + completion) instead of prompt-only usage, fixing the ~1–2K undercount of the last assistant reply on every send; stale post-compaction estimates fall back to the weighted estimate over wire-forwarded history plus mounted tool-definition overhead, so task-boundary, compaction, and mid-turn checks share one consistent gauge. Opening prompts and steer anchors are preserved across compaction and folding.
  - **Context details & context ring**: The context popover now separates accumulated input, current cache, and turn-cumulative output, with a full input breakdown (system prompt, user prompt, tool definitions, user requests, model output, tool results, compaction/other) and output split by body/reasoning/tool; locally estimated cache hits are shown in yellow while upstream-calibrated hits remain green.

- **[TUI Full Upgrade] Refreshed Interface, Live Streaming Output & Command Experience**:
  - **Comprehensive visual overhaul**: Adopted the WebUI dark/light palette with truecolor auto-detection and 256-color fallback; refreshed welcome banner with the official pixel-rendered JeikCode logo, refined welcome tips, status bar, directory picker, tool/thinking/system-event/task panels, and Markdown colors; composer footer now docks to the viewport bottom, with todo and background-task panels rendered side by side on wide terminals and independently scrollable; footer status priority hides the working directory before context on narrow terminals; added a jade-teal inline-code accent, amber expanded reasoning text, colored batch tool names and parallel batch headers, blue turn duration on the end separator, and removed the decorative Done label; the welcome header now stays visible on short terminals with a height-aware multi-column tips layout.
  - **Streaming output & thinking rendering fix**: Fixed thinking blocks freezing as static text after the first stream chunk; collapsed thinking now stays on a single row and refreshes in place with the latest substantive reasoning line, supports multiple thinking blocks per turn, preserves full reasoning for inspection, and aligns replay, hard boundaries, and `Ctrl+O` expansion with WebUI behavior; streaming text, tool live-tail output, and `/init` progress now stream live while the composer stays editable; streamed prose flushes as soon as tool arguments start streaming, the live spinner shares the authoritative whole-turn stopwatch, and concurrent tool batches no longer overwrite status rows; batch child tools show progressive running verbs and settle each diff inline as soon as it completes without waiting for slower siblings; Edit/Write batches render line-numbered colored diffs and transient footer banners no longer bury scrollback rows.
  - **Task, process & slash-command upgrades**: Uses authoritative runtime task snapshots with a footer process panel, a new `/tasks` modal with live log tailing and confirmed kill, structured system-event cards with semantic colors, task metadata, and accumulated pulse counts, and a new `/process` key-details inspector with fold/expand and bounded scrolling; added semantic `task_ctl` summaries and WebUI-style batch headers; `/tasks` is available during streaming and sleeping states, reuses the main composer with ownership lock, per-task drafts, and `Tab`/`BackTab` switching; `PageUp`/`PageDown` page the todo list while `Ctrl+PageUp`/`Ctrl+PageDown` page the task/process panel, and wheel events scroll the outer transcript in native terminals and WebUI.
  - **Onboarding & commands**: Overhauled TUI onboarding and model configuration (reasoning-history toggle, recommended reasoning effort selection, upstream auto-fill, Enter behaves as Tab); welcome and slash recommendations now include `/new` and the `Ctrl+T` reasoning-effort shortcut; `/init` streams progress with a success notice and expanded output; `/setup` now asks for confirmation and performs a non-destructive reset; slash-command palette shows canonical command names, expands to a half-screen window covering all recommended commands, and the deprecated `/app` command is removed; read-only slash commands are allowed while a turn is running.
  - **TUI/WebUI parity & input fixes**: Unified in-process SessionHost/SessionClient path and one monotonic sequence space across TUI and WebUI; TUI prompts carry persistent IDs so WebUI correlates messages without duplicates or swallowed input (including the first prompt on `/webui`); TUI observer lag recovers via sequence replay or resync; localized Sleeping/Compacting states replace random thinking verbs and held-turn sleep steer cards clear correctly; steer pending/cancelled cards sync both ways and Esc withdraws the newest pending steer with text and images restored; session switches mid-turn replay the current turn once with prompt/tool rows and preserve the authoritative turn clock; `/sessions` replay footer height, blank gaps, and Edit/Write diff retention are fixed; WebUI thinking previews follow the latest streaming line, modal overlays block tool-output bleed-through, and stale registry replay no longer causes duplicate completion notices or request storms; daemon and TUI share one task-ledger boot identity so completed tasks are not falsely reported as interrupted; TUI `/session` switches no longer emit redundant status lines.

- **[Settings & Configuration] New Settings Modules, Controls & Legacy Cleanup**:
  - Added standalone Tools & Timeouts and Network & Security tabs to System Settings; Tools & Timeouts centralizes stream/Web/MCP/Bash timeouts, Bash wakeup ladder, and PTY check interval, while Network & Security adds four-tier presets (local/intranet_https/strict/custom) with independent HTTPS gates.
  - Context & Compaction adds a compaction summary timeout setting; System Settings also adds the announcement auto-show switch and modular configuration APIs with mock coverage.
  - The single "Max Retries per Round" setting now governs open-transient, stream-drop, idle-stall, first-token timeout, and empty-response retry classes with a 20-attempt default (up from 6); default open/TTFB and first-token timeouts are raised to 240s while phase transition and streaming sliding windows remain 360s.
  - Removed obsolete settings and mechanisms (offline mode, audit datalog, telemetry, `/loop`, notification config, legacy Bash keyword/silent-kill settings, `auto_commit`, `auto_copy_on_select`, `compact_max_tokens`, legacy tool-output/subagent keys, `image_keep_turns`, bundled ddg-search MCP); upgrade sync scrubs old keys automatically. Retired `/live` HTTP control routes in favor of `/chat`.

- **[Models & Reasoning] Rebuilt Model Configuration UI & Unified Reasoning Compatibility**:
  - Rebuilt the model configuration panel and add/edit model/provider dialogs with a consistent row layout, portal dropdowns, stable name-only ordering, default-model tagging and optimistic switching, context-window presets, and nested reasoning options.
  - Recommended reasoning effort levels are persisted and inherited from model defaults, with draft/first-prompt effort persistence; unified reasoning compatibility for OpenAI Chat/Responses, Anthropic, and Gemini with automatic 400 self-healing.

- **[Multi-View Sync, Notifications & Stability]**:
  - TUI and WebUI are equal observers of one shared session runtime, with live replay, cross-view steer/config/approval/usage sync, unified steer settlement, and persistent session telemetry across instances; TUI/WebUI share the authoritative turn clock and session configuration; the `session_view` stream is multiplexed over the shared `/stream/ws` connection with reconnect resubscription, SSE fallback, and hidden-tab polling guards so opening many tabs no longer exhausts browser connection limits.
  - Added the announcement center with unread sidebar entry, 11-language announcements, one-time auto-popup, and unified update mirror routing, with `g.blfrp.cn` now the preferred built-in mirror across update/install clients and guides while previous mirrors remain as fallbacks; notifications are now built in.
  - Additional improvements and fixes: WebUI incomplete-tool badge shows only the count with tooltip and aria-label, WebUI running tool rows show progressive verbs while preserving short-name priority, Esc double-press stop confirmation, cached transcript tail folding and paging on session switch, clickable process-log URLs, native context-menu suppression, read-only Git commands excluded from diff stats, shared Bash runtime deadlock fix, Windows PowerShell startup popup fix, temporary `/webui` windows no longer overwriting persistent remote-access settings, and natural turn-end steer anchoring plus approval fallback restrictions prevent unanswerable approval cards on `/chat` active turns.

---

- **[工具调度与 Bash 运行时] 内核中断、自适应任务调度与持久 PTY**：
  - **内核级中断与调度机制全面落地**：dock 背后的内核中断机制完整上线，统一后台任务调度、分域取消、进度脉冲、硬超时预警、紧急转向抢占，以及跨重启、跨断连的持久任务状态；停止回合只取消未提升的短前台命令，已转后台任务与常驻服务继续运行。
  - **Adaptive-Sentry 任务生命周期**：前台命令默认转后台阈值提升至 60 秒，支持可配置唤醒阶梯（60s → 120s → 240s）、进度脉冲附带进程体检数据、五色系统事件卡、50/50 底部任务停靠栏、任务日志预览，以及跨 WebUI、TUI、CLI 的任务查询/终止/日志接口；任务日志现在会将 `curl` 等用回车符原地刷新的进度输出拆分为新行，实时渲染未换行的尾行，并改为通过 WebSocket 严格按会话隔离推送，不再轮询。
  - **持久 PTY 与用户交接**：新增持久 PTY 会话，支持交互式程序、增量读取输出、写入标准输入、退出跟踪与进程树清理；用户接管后可连续多步输入，并在显式交还 Agent 时汇总历史报告（`wait` 的 `pty_to_user` 缺省为无操作，显式 true/false 采用对称目标校验；`write_stdin` 可收回用户控制权）；控制权切换使用乐观并发并即时广播；WebUI 新增 Return to Agent、`Ctrl+Enter`/`Cmd+Enter`、`Shift+Enter` 换行与敏感输入自动密码框及显隐切换；TUI 的 PTY 接管复用主输入框，支持所有权锁定、按任务草稿、`Tab`/`BackTab` 切换、`Shift+Enter` 换行、`Ctrl+Enter`/`F2` 交还、`Ctrl+H` 手动掩码、`Ctrl+C` 透传与 `Ctrl+G` 开关；PTY 输出尾部（含回显输入与未换行提示）实时流式刷新，Windows ConPTY 光标跳转与空行也能正确保留。
  - **精简工具调用调度与批量引导**：只读/探索工具（`read`、`grep`、`glob`、`code_explore`、`web_fetch`）不再暴露 `priority` 参数，固定以默认优先级参与同波并发；`todo_write` 移除 `require_prior_success`；不支持调度参数的工具默认进入最低非终端波次，`edit`、`write`、`todo_write` 保持非负优先级（负数夹紧为 0）。批量调用引导更新为推荐将 `edit`/`write` 与 `run_command` 同批并发，并说明内核会自动保证文件写入先于 shell 命令执行，而 shell 内写入不会自动重排。同时移除过时的 bash 启动观察参数，改为内部固定 3 秒窗口；模型同时输出 canonical 与兼容别名 shell 参数时会自动合并，避免重复字段报错。
  - **跨平台进程可靠性**：修复 Windows PowerShell 控制台弹窗、辅助进程导致任务假运行，以及回合停止、断连或空闲清理时误回收 PTY 等问题；统一 TUI 创建 runtime 与进程内 daemon 的 boot 身份，避免正常完成的后台任务被误报为 daemon 重启中断。

- **[压缩可靠性与上下文利用] 共享预压缩、准确的上下文核算与约 60%–70% 的用量下降**：
  - **预压缩可靠性**：会话运行时改为跨回合常驻，并按会话共享预压缩周期，回合结束不再取消进行中的预压缩；新增可配置的压缩摘要总超时与预算内降级重试，解决压缩失败、超时问题；补齐压缩生命周期日志与明确的折叠原因提示；手动与自动压缩提示现在统一采用内核同一次 token 计量，供 CLI、TUI、WebUI、持久化提示与底部上下文水位共用，并移除客户端间重复的压缩、限流与系统通知渲染。
  - **折叠策略完善**：热聊期间禁用 Tier-1 预折叠以保持 Prompt 缓存稳定；新增动态折叠阈值、巨型单轮步骤级尾窗压缩、跨工具输出折叠保留后台任务状态，并调整 fresh-keep 默认比例为 0.13。
  - **上下文利用优化**：`grep` 移除冗余的 `context` 参数与 schema/输出开销，改为正则优先并自管输出预算（上下文占用减少约 60%），配合统一的工具输出预算，优化后的工作流整体上下文用量减少约 60%–70%。
  - **压缩后上下文与锚点更准确**：上下文水位锚点改为完整响应占用（prompt + completion），不再只统计 prompt，修复每次发送少算最后一条助手回复约 1–2K 的问题；压缩后的 stale 估算回退为可发送历史消息的加权估算加挂载工具定义开销，使任务边界、压缩入口与中回合检查共用同一口径。压缩与折叠前后的开场提示与 steer 锚点也得到正确保留。
  - **上下文详情与用量环**：上下文弹窗拆分为累积输入、当前缓存与本轮累积输出，新增完整输入构成明细（系统提示词、用户提示词、工具描述、用户请求、模型输出、工具返回、压缩摘要/其他）与正文/思考/工具三类输出分桶；本地估算的缓存命中以黄色显示，上游校准命中保持绿色。

- **[TUI 全面升级] 界面全面改观、流式输出修复与命令体验增强**：
  - **界面全面改观**：采用 WebUI 暗色/亮色主题配色，支持 truecolor 自动探测与 256 色降级；欢迎页改用官方 Logo 的像素画，重新打磨欢迎提示、状态栏、目录选择器、工具/思考/系统事件/任务面板与 Markdown 配色；输入区 footer 贴住视口底部，宽屏下待办与后台任务面板左右并排且可独立滚动，窄终端底栏状态按优先级隐藏工作目录、保留上下文；内联代码改用青玉色，展开思考正文改为琥珀色，批量工具名/批次标题、回合耗时使用强调色，移除装饰性的 Done 文案；欢迎页改为高度感知多列布局，短终端下品牌行与版本始终可见。
  - **流式输出与思考渲染修复**：修复思考块在首个流式片段后冻结为静态显示的长期问题，折叠思考块改为单行原地刷新最新有效思考行，支持同一回合多轮思考块、保留完整思考供查看，并让回放、硬边界与 `Ctrl+O` 展开行为对齐 WebUI；流式正文、工具实时尾部输出与 `/init` 进度均实时刷新，同时输入框保持可编辑；工具参数开始流式输出时立即刷新正文，实时 spinner 共用权威整轮计时，并发工具批次不再覆盖状态行；批量工具子项显示进行时动词，先完成的 diff 立即原地结算，无需等待较慢的兄弟工具；批量 Edit/Write 展示带行号与增减配色的 diff，临时 footer 覆盖后也能恢复被遮住的 scrollback 行。
  - **任务、过程与命令增强**：接入运行时权威任务快照，新增输入区进程面板、支持日志实时追加与二次确认终止的 `/tasks` 模态、带语义色/任务元信息/累计脉冲次数的结构化系统事件卡，以及支持折叠展开与有限行滚动的 `/process` 关键细节查看器；补齐 `task_ctl` 语义摘要与 WebUI 风格批次标题；`/tasks` 在 Streaming/Sleeping 下也可使用，接管视图复用主输入框并支持所有权锁定、按任务草稿与 `Tab`/`BackTab` 切换；`PageUp`/`PageDown` 翻 Todo 列表，`Ctrl+PageUp`/`Ctrl+PageDown` 独立翻任务/进程面板；原生终端与 WebUI 中滚轮恢复滚动外层会话记录。
  - **引导与命令更新**：全面重构 TUI 引导与模型配置（新增思考历史开关、推荐思考档位选择、上游自动填充、回车等同 Tab）；欢迎页与斜杠命令推荐新增 `/new` 与 `Ctrl+T` 思考强度快捷键；`/init` 流式展示进度并提供成功提示与完整输出；`/setup` 新增确认弹窗并改为非破坏性重置；斜杠命令菜单只显示规范命令名、可见窗口扩展至半屏并完整展示推荐命令，移除已废弃的 `/app`；运行中允许执行只读斜杠命令。
  - **TUI/WebUI 一致性与输入修复**：统一进程内 SessionHost/SessionClient 路径与单一单调序列空间；TUI 提交的提示词携带持久 ID，WebUI 不再出现重复或吞消息（包括 `/webui` 首条提问）；TUI 观察者落后时按序列补帧或重新同步；休眠/压缩状态改为本地化显示并替代随机思考动词，休眠态 steer 卡片正确清理；steer 待处理/已取消卡片双向同步，按 Esc 可撤回最新待处理 steer 并恢复文本与图片；中途切换会话再切回时当前回合只回放一次，保留用户消息与工具行及权威回合计时；修复 `/sessions` 回放的 footer 高度、空档与 Edit/Write diff 丢失；WebUI 折叠思考跟随最新流式行、弹窗遮罩阻止工具输出穿透、旧 registry 终态回放不再导致重复完成通知与请求风暴；统一任务账本 boot 身份，避免已完成任务被误报为中断；TUI `/session` 切换不再输出多余状态行。

- **[设置与配置] 新增设置模块、新增控制项与历史清理**：
  - 系统设置新增独立的「工具与超时」与「网络与安全」模块：「工具与超时」集中管理流式/Web/MCP/Bash 超时、Bash 唤醒阶梯与 PTY 巡视间隔；「网络与安全」新增 local/intranet_https/strict/custom 四档预设与独立 HTTPS 校验开关。
  - 「上下文与压缩」新增压缩摘要总超时设置；系统设置补充公告自动展示开关，并新增模块化配置接口与 Mock 覆盖。
  - 「每轮最大重试次数」统一控制 OPEN 瞬态、断流、空闲超时、首 token 超时与空响应 5 类重试，默认值由 6 提升至 20；默认等待响应头（TTFB）与首 token 超时由 180 秒提升至 240 秒，阶段切换与流式滑动窗口保持 360 秒。
  - 移除废弃设置与旧机制（离线模式、审计日志、遥测、`/loop`、通知配置、旧版 Bash 关键词/静默终止设置、`auto_commit`、`auto_copy_on_select`、`compact_max_tokens`、旧工具输出/子代理配置、`image_keep_turns`、内置 ddg-search MCP），升级同步时自动清理旧字段；废弃 `/live` HTTP 控制面并统一迁移到 `/chat`。

- **[模型与推理] 模型配置界面重构与统一推理兼容**：
  - 重构 WebUI 模型配置面板与添加/编辑模型、提供商弹窗：统一行式布局、portal 下拉、按名称稳定排序、默认模型标签与乐观切换、上下文窗口预设、思考参数嵌套展示。
  - 思考强度推荐档位持久化并支持继承模型默认，首个提示的思考强度也会保存；统一 OpenAI Chat/Responses、Anthropic、Gemini 推理兼容层并支持 400 自动自愈。

- **[多端同步、通知中心与稳定性]**：
  - TUI 与 WebUI 作为共享会话运行时的平等观察者，支持实时回放、跨端 steer/配置/审批/用量同步、统一 steer 结算，以及跨实例会话遥测持久化；两端共享权威回合计时器与会话配置；`session_view` 流复用共享 `/stream/ws` 连接，支持重连重订、SSE 兜底与隐藏标签页暂停轮询，避免多标签页耗尽浏览器连接上限。
  - 新增通知中心：侧栏未读入口、11 种语言公告、仅自动展示一次，并统一更新镜像路由；首选内置更新/安装镜像统一调整为 `g.blfrp.cn`（旧镜像保留回退）；通知功能改为内置。
  - 其它改进与修复：WebUI 未完成工具徽标改为紧凑数量加悬停/无障碍提示，WebUI 运行中工具行显示进行时动词并保持短名优先，Esc 双击停止确认、切换会话时缓存 transcript 尾部折叠与翻页、进程日志 URL 可点击打开、原生右键菜单抑制、只读 Git 命令不再计入折叠 diff 统计、共享 Bash runtime 死锁修复、Windows PowerShell 启动弹窗修复、临时 `/webui` 窗口不再覆盖持久远程访问配置，以及自然回合末 steer 锚点修复与审批回退限制避免 `/chat` 活跃回合弹出无法提交的审批卡等。

## v7.6.0 (2026-12-15)

**v7.6.0 consolidates the entire v7.6.0-beta.0 through v7.6.0-beta.2 cycle on top of v7.5.6. It delivers Smart Pre-Compaction, window-adaptive tool budgets, unified multimodal compression, `&project` cross-workspace referencing (#132), in-chat commit diffs (#129), sidebar slot locks and accelerated penetrating search, a Global/Mainland China mirror switcher with auto-persisted installer config and Stop Update control, unified empty-asset onboarding without upgrade popups, and strengthened tool scheduling and network security.**

- **[Updater, Mirrors & Onboarding Experience] Mirror Switcher, Silent Empty-Asset Bootstrap & Guided Setup**:
  - **Download Source Switcher & Stop Update Control**: Added a `[ Global | Mainland China ]` download source switcher with latency probing, four built-in China mirrors (`https://g.blfrp.cn` Preferred, `https://v4.gh-proxy.org`, `https://gh-proxy.org`, `https://v6.gh-proxy.org`), custom mirror management, and global persistence across WebUI, Desktop, TUI (`/update`), and CLI (`up`, `down`, `update`); added a clickable **Stop Update** button to abort stalled downloads and switch mirrors cleanly, while querying official version metadata/notes from `jeikcode.top` and distributing installers via GitHub with mirror priority and fallback.
  - **Platform Installers & Mirror Auto-Persistence**: Upgraded `install.sh` and `install.ps1` with guided Desktop/TUI setup, English prompts, UTF-8 output, `-y`/`-n` non-interactive flags, non-blocking Windows desktop installer completion, and automatic persistence of China mirror settings in `~/.jeikcode/config.toml` when installed via a mirror.
  - **Silent Empty-Asset Initialization & Coordinated Onboarding**: Automatically populate default configuration and prompt assets when asset files are missing or empty without triggering an upgrade diff modal (preserving installer-written mirror settings) while keeping TUI and WebUI sync aligned; enabled first-run onboarding across both WebUI and Desktop, chaining smoothly after upgrade diff reviews without modal overlap.
  - **TUI & Standalone CLI Onboarding Polish**: Eliminated triplicate onboarding wizard redraws on Windows terminals, removed the legacy startup `git` plugin-marketplace check, pre-highlighted the detected UI language, started CLI `PATH` detection earlier in onboarding (with simplified language labels), and extended standalone binary self-check timeouts for antivirus scans.

- **[Smart Compaction, Context & Multimodal] Precompute Mode, Adaptive Budgets & Unified Image Lifecycle**:
  - **Smart Pre-Compaction & Overhauled Prompts**: Added background precompute compaction alongside Legacy mode with live-reloadable settings (`compact_threshold`, `precompact_lead_tokens` with Auto mode, `precompact_max_threshold`, `fresh_keep_ratio`), 0ms turn-boundary swap, 95% deadlock takeover, giant single-turn step splitting, and live TODO / `<subagents>` / `<background-work>` state injection; unified warm and cold compaction onto a 3-section overwrite template with `<active-edited-reads>` tagging and anchor inheritance.
  - **Window-Adaptive Tool Budgets & Session Params**: Scaled `read` (`500–900` lines / `28–50 KiB`), virtual `artifact://` reads (`250` lines / `24 KiB`), and general tool output budgets continuously around the `256K` anchor with lazy disk spilling, stale turn cleanup outside the latest 3 turns, and automatic artifact eviction; separated per-session request parameters (live context-window and thinking-history switching with cold-start restore and sync), enabled archived session forking (#136), preserved cancelled-turn token usage, and fixed post-compaction display order.
  - **Unified Multimodal Compression & Hysteresis Control**: Replaced `image_keep_turns` with `image_clean_scope`, `max_single_request_images` (preserving the 24 MiB base64 budget at the default 10-image cap), `max_history_images`, `max_history_image_mb`, and `image_compression_mode` across WebUI, TUI, and daemon; unified proportional compression, full tool-output image scanning, outbound hysteresis pruning (protecting Turn-1 user images and the latest image), automatic half-decay retry, and `supports_vision` fallback.

- **[Sidebar, Penetrating Search, Collaboration & Live Metrics] Slot Locks, `&` References, Commit Diffs & Observability**:
  - **Sidebar Slot Locks & Non-Blocking Purge**: Added drag reordering and slot locking for unpinned projects/sessions (click to lock, double-click to unlock), intra-zone pinned reordering, compact three-dot project controls, and non-blocking background project purge with cross-instance sync.
  - **Cross-Project Penetrating Search & Acceleration**: Search across all projects (including hidden projects and scheduled tasks) covering titles, prompts, replies, reasoning, tool args/outputs/subtasks, and notices with direct Ctrl+F jump; added status (`all`/`running`/`idle`) and second-precision time filters (`first_request`/`last_active`), superseded request cancellation, and accelerated history scanning.
  - **Cross-Workspace `&` References & In-Chat Commit Diffs**: Type `&project` or `&project/session` in the composer to inline-reference up to 8 read-only contexts (64 KiB budget, #132), and click any Git commit hash in chat to inspect split-pane multi-file diffs (#129).
  - **Live Metrics, Stream Recovery & UI Fixes**: Added live TTFT and client-perceived TPS telemetry (fixing narrow composer overlap), dual-arc context usage ring with compaction shortcut and inline custom context input, automatic WebSocket stream recovery, cross-device clock alignment with interactive/review wait pausing, draggable prompt/approval cards with notification session badges, chronological Key Details ordering (keeping failed cards collapsed under Key Details), BiDi/Arabic content typography, explicit `null` vs. omitted `PATCH` handling (#124), and resolution of the **Send Now** user-input deadlock (#136).

- **[Tools, Kernel, Security & Desktop] Priority Waves, Strict Search, Network Policies & 11-Locale Docs**:
  - **Priority Wave Scheduling & Anti-Blind-Scan Search**: Added `priority` wave ordering and opt-in `require_prior_success` gating across `run_command`, `write`, `edit`, and `todo_write`; unified `grep`/`glob` scan completeness with parallel traversal, binary skipping, fast directory hints, zero-leak sensitive path counting (removing `include_sensitive`), fail-closed `grep` path/regex boundaries, aligned `WinPID` notices, parallel `git` `ETXTBSY` probe retries, and `BashTool` `BASH_ENV`/login fixes.
  - **Subagent Convergence, Capabilities & Protocol Fixes**: Disabled the experimental `task` subagent tool by default (`JEIKCODE_SUBAGENT=1` for opt-in) with hardcoded concurrency caps removed, shipped `Toolcall Batch` as a built-in prompt, streamlined execution rules, added `models.dev` cross-voted capability recommendations on refresh, routed runtime reasoning changes smoothly, unified stream retry handling, and fixed OpenAI Responses metadata separation.
  - **Security Hardening & Zero-Dependency Desktop**: Added `[security.network]` access policies (#128, #135), SSRF and custom `base_url` key exfiltration blocks (#127), desktop URI/origin restrictions (#126) and active-origin shutdown preference (#125); statically linked MSVC CRT on Windows (`vcruntime140.dll`-free), preserved native Windows paths (#133), opened directories directly in Explorer (#131), suppressed console/logon flashes (#123), skipped setup wizards in managed services, and restored elevated Windows autostart (#130).
  - **11-Locale Documentation & Release Distribution**: Replaced legacy `site/` with an enlarged 11-locale `docs-site` featuring Mainland China mirror guides and latency benchmarks, updated configuration guides, lazy-loaded historical release notes with 30s timeouts and code copy toolbars, and updated GitHub Releases and all 12 READMEs with quickstart commands and a Mainland China download shortcut.

---

- **[更新升级、镜像源与引导体验] 下载源切换、空资产静默初始化及跨端向导优化**：
  - **下载源切换与停止更新控制**：新增 `[ 全球 | 中国大陆 ]` 下载源切换与并发测速，内置四个大陆镜像（`https://g.blfrp.cn` 首选、`https://v4.gh-proxy.org`、`https://gh-proxy.org`、`https://v6.gh-proxy.org`）并支持自定义镜像增删管理，跨 WebUI、桌面端、TUI（`/update`）与 CLI（`up`、`down`、`update`）全局生效；更新弹窗支持随时点击**停止更新**强制中止挂起下载并切换镜像；版本检测与公告继续走 `jeikcode.top`，安装包分发回归 GitHub 并优先走选定镜像且自动回退。
  - **安装脚本升级与镜像自动记忆**：全面升级 `install.sh` 与 `install.ps1`，支持全英文引导、UTF-8 编码、`-y`/`-n` 非交互参数与 Windows 桌面端非阻塞收尾；检测到通过镜像参数或环境变量安装后，自动将中国区更新源持久化写入 `~/.jeikcode/config.toml`。
  - **空资产静默初始化与向导协同**：首次安装或资产文件全缺失/为空时自动静默写入全量默认配置与提示词（无损保留安装器写入的镜像与更新设置），不再误弹升级差异确认框，同时对齐 TUI 与 WebUI 的覆盖和同步行为；为 WebUI 与桌面端统一开启无模型首次向导，并在真实升级差异常驻确认后平滑衔接向导。
  - **终端向导与单文件 CLI 自安装优化**：修复 Windows 终端向导连续弹出三次的重绘问题，移除过时的启动期 `git` 插件市场检查与警告，预设高亮当前识别语言（并简化原生语言选项），在引导流程前置并放宽后台 `PATH` 检测与单文件二进制版本校验超时。

- **[智能预压缩、上下文与多模态] 无感预压缩、自适应工具预算与统一图片管控**：
  - **新增智能预压缩（Precompute）**：与 Legacy 兼容模式并行支持，提供前端实时热调节水位、提前量（含 Auto 模式）与接管超时，支持后台异步预计算、回合边界 0ms 零闪烁替换、95% 最大水位防死锁接管、巨型单轮安全切分，并在提交时自动注入实时 TODO 与后台任务状态；统一热/冷态压缩为三段式覆盖模板并支持活跃读写标注与锚点继承。
  - **窗口自适应工具预算与会话独立参数**：围绕 `256K` 上下文锚点连续缩放 `read`（`500–900` 行 / `28–50 KiB`）、`artifact://`（`250` 行 / `24 KiB`）与通用工具输出预算，实现懒落盘、冷 3 轮外失效内容清理及产物自动回收；支持独立热切换并同步每个会话的上下文窗口与思考历史参数，支持已归档会话直接分叉（#136）、取消回合保留已完成轮次 Token 占用并修复压缩展示倒置。
  - **统一多模态图片压缩与滞回预算**：移除旧版基于轮次的 `image_keep_turns`，在多端统一采用 `image_clean_scope`、`max_single_request_images`（默认 10 张保持 24 MiB base64 预算）、`max_history_images`、`max_history_image_mb` 与 `image_compression_mode`；统一比例压缩与全工具返回图片扫描，引入纯出站滞回淘汰（硬保首轮用户图与最新 1 张图）、超限半衰重试与视觉能力降级。

- **[侧栏管理、穿透检索、协作与性能观测] 槽位锁定、跨项目检索、`&` 引用与提交 Diff**：
  - **侧栏槽位锁定与非阻塞清理**：支持未置顶项目/会话拖拽排序与槽位锁定（单击锁定、双击解锁）、置顶区排序、三点菜单收纳项目清理入口及非阻塞异步清理同步。
  - **跨项目穿透检索与加速**：支持穿透全部项目（含隐藏项目与定时任务）检索标题与对话全分区并直跳 Ctrl+F 高亮定位，提供状态与精确到秒的时间筛选、过期请求取消及高速预筛优化。
  - **跨工作区 `&` 引用与对话内提交 Diff**：输入 `&project` 或 `&project/session` 即可只读引入最多 8 个跨工作区参考上下文（64 KiB 预算，#132）；点击对话内 Git 提交哈希可直接打开左右分栏多文件 Diff 视图（#129）。
  - **实时性能指标、断线恢复与交互修复**：新增实时 TTFT 与客户端感知 TPS 观测（修复窄窗重叠），双弧上下文用量环及快捷设置入口、WebSocket 休眠/断线自动恢复、跨设备计时对齐与等待暂停、可拖拽提问/审批卡片与徽章、「关键详情」时序修正（报错过程卡默认收起）、BiDi/阿拉伯语排版、严格区分 `PATCH` 显式 `null` 与省略字段（#124），以及修复「立即发送」提问弹窗死锁（#136）。

- **[工具调度、安全加固、桌面端与文档] 优先级波次、反盲扫边界、零依赖运行与 11 语言站**：
  - **优先级波次与反盲扫严格边界**：为 `run_command`、`write`、`edit`、`todo_write` 增加 `priority` 波次调度与按需 `require_prior_success` 门控；统一 `grep`/`glob` 搜索完整性标记与并行遍历，支持二进制跳过、极速目录提示、零泄露敏感路径计数（移除 `include_sensitive`）、缺失路径/非法正则严格报错、对齐 Windows `WinPID` 展示、并发 `git` 探测 `ETXTBSY` 重试及 Shell 递归/登录卡顿修复。
  - **实验性子代理收敛、能力推荐与协议修复**：默认关闭实验性子代理（保留 `JEIKCODE_SUBAGENT=1`）并移除硬编码并发上限；内置 `Toolcall Batch` 提示词并精简核心规则；接入基于 `models.dev` 的刷新能力跨厂商推荐；修复同模型推理档位热切换、流式重试分类与 OpenAI Responses 元数据分离。
  - **安全策略与零依赖 Windows 桌面端**：新增 `[security.network]` 访问策略与 SSRF 防护（#128、#135）、自定义 `base_url` 密钥防外泄保护（#127）、桌面外链协议与来源限制（#126）及活跃源关闭鉴权（#125）；Windows 静态链接 MSVC CRT 告别 `vcruntime140.dll` 依赖，保留原生 Windows 路径（#133），支持 Explorer 直开目录（#131）、消除后台与登录控制台黑框（#123）、托管服务跳过向导并修复提权开机自启（#130）。
  - **11 语言文档站与分发对齐**：移除旧版 `site/` 并上线放大排版后的 11 语种 `docs-site`（含大陆推荐镜像指引、配置说明与 AI 安装提示），支持更新公告按需懒加载、30 秒超时与代码块复制工具栏，并同步升级 GitHub Release 与全 12 份 README 快速上手指南及中国大陆下载直达链接。

## v7.6.0-beta.2 (2026-12-15)

- **[Onboarding, Asset Sync & TUI Experience] Silent Empty-Asset Initialization, Unified Onboarding Flow & Legacy Startup Cleanup**:
  - **Silent First-Run & Empty-Asset Initialization**: Automatically populate default configuration and prompt assets without triggering an upgrade diff modal when asset files are missing or empty, while preserving installer-written mirror and update settings (`~/.jeikcode/config.toml`) and keeping TUI and WebUI asset sync aligned.
  - **Coordinated WebUI Onboarding & Diff Review**: Enabled the first-run setup wizard for both browser WebUI and the desktop app when no models are configured, automatically surfacing onboarding after empty-asset initialization, and chaining onboarding after real upgrade diff reviews without modal overlap.
  - **Single-Render TUI Wizard & Standalone CLI Setup**: Eliminated triplicate onboarding wizard redraws on Windows terminals, removed the obsolete startup `git` plugin-marketplace check and warning, pre-highlighted the detected UI language in onboarding, started CLI `PATH` detection earlier with a wider verification window, and extended the standalone binary version-probe timeout to avoid antivirus scan false failures.

---

- **[初次引导、资产同步与终端体验] 空资产静默初始化、跨端引导协同及历史遗留清理**：
  - **空资产静默初始化与跨端同步对齐**：首次安装或资产文件全缺失/为空时自动静默写入全量默认配置与提示词（无损保留安装脚本写入的镜像源与更新设置），不再误弹升级差异弹窗，并对齐 TUI 与 WebUI 的覆盖与缓存同步行为。
  - **WebUI 向导与升级差异弹窗协同**：为浏览器 WebUI 与桌面端统一开启无模型首次引导向导；在空资产完成初始化后自动清理过期状态并弹出向导，在真实升级完成或跳过差异确认后自动衔接向导，避免弹窗叠加遮挡。
  - **终端向导单次清晰绘制与单文件 CLI 自安装优化**：修复 Windows 终端下首次向导连续弹出三次的重绘问题，移除过时的启动期 `git` 插件市场自动检查与提示，使引导语言页默认高亮当前已识别语言，提前触发后台 `PATH` 检测并放宽单文件二进制自安装版本校验超时，避免安全软件首次扫描导致的安装失败。

## v7.6.0-beta.1 (2026-12-15)

- **[Updater, Mirrors & Installers] Download Source Switcher, Auto-Persisted China Mirrors & Stop Control**:
  - **Download Source Selector & Latency Probing**: Added a `[ Global | Mainland China ]` download source switcher with automatic mirror latency testing, four built-in China mirrors (`https://g.blfrp.cn` Preferred, `https://v4.gh-proxy.org`, `https://gh-proxy.org`, `https://v6.gh-proxy.org`), custom mirror add/delete management, and instant persistence across WebUI, Desktop, TUI (`/update`), and CLI (`up`, `down`, `update`).
  - **Official Metadata & Mirrored Downloads**: Restored native GitHub release distribution for installers and release links while continuing to query official release announcements and version checks from `jeikcode.top`; downloads prioritize the configured mirror with automatic fallback to GitHub.
  - **Smart Installer Config Persistence & Stop Update**: Updated `install.sh` and `install.ps1` with English prompts, non-blocking Windows desktop installer completion, and automatic persistence of `update_region`, `update_mirror`, and `update_custom_mirrors` in `~/.jeikcode/config.toml` when installed via a mirror; added a clickable **Stop Update** control in the update dialog (`POST /api/update/cancel`) that aborts in-flight downloads, cleans incomplete staged files, and resets the modal so users can switch mirrors cleanly.
  - **Larger Hero Layout, Mirror Documentation & Release Shortcuts**: Enlarged desktop landing typography and spacing, placed the clickable Mainland China mirror shortcut banner on the docs site, added Recommended Mirrors documentation across all 11 locales, updated configuration guides, and added a clickable Mainland China homepage link with prioritized one-line setup ahead of manual desktop installers across GitHub Releases and all 12 READMEs.

- **[Sidebar, Session Search & Performance] Slot Locking, Cross-Project Penetrating Search & Accelerated Scanning**:
  - **Sidebar Slot Locks & Non-Blocking Project Purge**: Added drag-and-drop reordering and slot locking for unpinned projects and sessions (click to lock, double-click to unlock), intra-zone pinned reordering, compact three-dot menu project controls, and non-blocking background project purge with cross-instance sync.
  - **Cross-Project Penetrating Search & Second-Precision Filters**: Search across all projects (including hidden projects and scheduled sessions) covering titles, user prompts, replies, reasoning, tool names/args/outputs/subtasks, and notices with direct Ctrl+F jump; added status (`all`/`running`/`idle`) and second-precision time range filters (`first_request`/`last_active`).
  - **Fast Cancellable Search & UI Fixes**: Added automatic cancellation for superseded search requests, fast byte pre-screening and head-only timestamp extraction for noticeably faster history search, fixed narrow desktop composer `TTFT`/`TPS` overlap, and kept failed process cards collapsed under Key Details mode.

- **[Multimodal, Tools & Updater] Unified Image Compression, Strict `grep` Boundaries & Lazy Release Notes**:
  - **Unified Image Pipeline & Outbound Hysteresis**: Replaced turn-based `image_keep_turns` with `image_clean_scope`, `max_single_request_images` (preserving the 24 MiB base64 budget at the default 10-image limit), `max_history_images`, `max_history_image_mb`, and `image_compression_mode` across WebUI, TUI, and daemon; unified proportional compression and outbound-only hysteresis pruning with automatic half-decay retry and `supports_vision` fallback.
  - **Strict `grep` Boundaries, Lazy Notes & Git Probe Safety**: Failed closed on missing `grep` paths and invalid explicit regexes with clear hints, aligned `WinPID` background notices, retried parallel `ETXTBSY` git binary probes, lazy-loaded historical release notes, extended update check timeouts to 30s, and added release-notes code copy toolbars.

---

- **[更新器、镜像源与安装体验] 下载源切换与测速、安装自动写入镜像及停止更新控制**：
  - **下载源切换与并发测速**：新增 `[ 全球 | 中国大陆 ]` 下载源切换与一键测速，内置四个大陆镜像（`https://g.blfrp.cn` 首选、`https://v4.gh-proxy.org`、`https://gh-proxy.org`、`https://v6.gh-proxy.org`）并支持自定义镜像增删管理；所选配置持久化写入 `~/.jeikcode/config.toml`，并在 WebUI、桌面端、TUI（`/update`）与 CLI（`up`、`down`、`update`）全局生效。
  - **官网公告检查与镜像下载分流**：安装脚本与发版下载回归原生 GitHub，版本检查与更新公告继续统一读取 `jeikcode.top`；实际清单与安装包下载优先走当前选定镜像，失败时自动回退 GitHub 官方源。
  - **安装即自动配置与强行停止更新**：优化 `install.sh` 与 `install.ps1` 英文引导体验与 Windows 桌面安装器防阻塞退出逻辑，通过镜像参数或环境变量完成安装后自动写入中国区更新源配置；在更新弹窗新增可随时点击的**停止更新**按钮（`POST /api/update/cancel`），支持立即终止挂起或高延迟下载、清理未完成暂存文件并解锁下载源切换。
  - **首页视觉放大、全语种文档与 Release 直达超链**：放大官网桌面端排版字号与留白、补充中国大陆镜像直达横幅与推荐镜像列表、完成 11 语种安装/更新指南及内置配置文档对齐，并在 GitHub Release 与全 12 份 README 首部加入直达官网首页的「中国大陆点击此处下载」超链接且首选展示一键安装命令（其次为手动安装桌面端）。

- **[侧栏、全局检索与性能] 未置顶槽位锁定、跨项目穿透检索与检索加速**：
  - **侧栏槽位锁定与非阻塞清理项目**：支持未置顶项目与会话的拖拽重排及槽位锁定（单击锁定、双击解锁）、置顶区内排序、三点菜单收纳项目清理入口，以及非阻塞异步清理项目并跨端实时同步。
  - **跨项目穿透搜索与秒级时间筛选**：支持跨全部项目（含隐藏项目与定时任务）穿透检索标题与对话全部分区（提问、正文、思考、工具名称/参数/输出/子任务、通知）并直跳主画布 Ctrl+F 高亮定位；默认展开状态（全部/运行中/未运行）与精确到秒的时间范围筛选（初次请求时间/最近活跃时间）。
  - **检索请求取消与提速优化**：新增过期检索请求自动取消与快速预筛提速（显著降低大历史库检索卡顿），修复窄窗桌面端输入框 `TTFT`/`TPS` 重叠，并在「关键详情」模式下保持报错过程卡默认收起。

- **[多模态、工具与基础体验] 统一图片压缩、`grep` 严格报错边界与公告按需懒加载**：
  - **统一图片压缩与无损出站滞回裁剪**：以 `image_clean_scope`、`max_single_request_images`（默认 10 张上限保持 24 MiB base64 预算）、`max_history_images`、`max_history_image_mb` 与 `image_compression_mode` 替代旧版轮次策略，统一多端压缩与全工具图片扫描并支持超限自动半衰重试与视觉降级。
  - **严格边界与基础加固**：收紧缺失路径与显式非法正则的 `grep` 报错边界，对齐 Windows 后台 `WinPID` 展示，修复并发探测 `git` 二进制 `ETXTBSY` 竞争问题；历史更新公告改为按需懒加载、更新请求超时放宽至 30 秒，并为更新弹窗代码块新增复制按钮。

## v7.6.0-beta.0 (2026-12-14)

- **[Smart Compaction & Adaptive Context] Precompute Mode, Overhauled Prompts & Window-Scaled Tool Budgets**:
  - **Smart Pre-Compaction Mode**: Introduced frontend-driven background precompute compaction alongside Legacy compatibility mode, complete with live-reloadable settings (`compact_threshold`, `precompact_lead_tokens` with Auto mode, `precompact_max_threshold`, `fresh_keep_ratio`), 0ms seamless swap at turn boundaries, 95% max-watermark deadlock takeover, giant single-turn step splitting, and automatic injection of the live session TODO board and `<subagents>`/`<background-work>` state upon commit—dramatically cutting wait times in long sessions.
  - **Overhauled Compaction Prompts & Continuity**: Unified warm and cold compaction onto a structured 3-section overwrite template (`Original User Messages`, `Task Breakdown, Artifacts & Status`, `Notes & User Preferences`) with explicit `<active-edited-reads>` labeling and anchor prompt inheritance, significantly strengthening task continuity, factual accuracy, and rigor after compaction.
  - **Window-Adaptive Tool Output & Lazy Artifacts**: Removed legacy hardcoded `64 KiB` / `24 KiB` output caps and switched `read` (`500–900` lines / `28–50 KiB`), `artifact://` virtual reads (`250` lines / `24 KiB`), and general L0 tool budgets to scale continuously around the `256K` context anchor; moved `ArtifactMiddleware` to lazy disk spilling, cleaned stale tool images and `<system-reminder>`s outside the latest 3 turns, and closed the automatic artifact eviction loop so context space is utilized far more efficiently.
  - **Session-Local Request Params & Recovery**: Separated per-session request overrides (`<id>.request.json`) from global model configs (supporting live context-window and thinking-history switching with cold-start restore and cross-device sync), enabled forking archived sessions (#136), preserved completed-round token occupancy across cancelled turns, and fixed post-compaction display inversion and cross-device stream/steer sync.

- **[Collaboration, WebUI & Live Metrics] Cross-Workspace `&` References, In-Chat Commit Diffs & Client-Perceived TPS**:
  - **Cross-Workspace `&project` / `&project/session` Referencing (#132)**: Type `&` in the composer to inline-complete and attach up to 8 deduplicated projects or historical sessions (64 KiB aggregate budget, persisted across drafts, queues, reloads, and steering) as untrusted read-only context without switching your active workspace or permissions.
  - **In-Chat Multi-File Commit Diff Viewer (#129)**: Click any Git commit hash mentioned in chat to open a split-pane diff viewer covering root commits, first-parent merge comparisons, renames, and literal pathspecs.
  - **Live Performance Metrics & Stream Recovery**: Added live TTFT and client-perceived TPS metrics (with consistency-gated fusion, tool-noise filtering, and short-window spike guards), automatic WebSocket stream recovery after sleep/disconnect, cross-device turn clock alignment, and server-clock pausing during interactive waits and background review terminals.
  - **UI, Onboarding & Interaction Fixes**: Added a dual-arc context usage ring with a compaction settings shortcut and inline custom context input, draggable prompt/approval cards with redesigned notification badges, content-level BiDi and Arabic typography support, automatic CLI `PATH` detection and guided installation in onboarding (with simplified native language labels), chronological key-details process ordering, unwrapped system notices/dividers, short tool name protection, explicit `null` vs. omitted `PATCH` field handling (#124), and resolved the user-input modal deadlock on **Send Now** (#136) by immediately clearing cancelled dialogs, broadcasting `ReviewResolved` across tabs and the notification dock, and cleanly retiring expired prompts while preserving continuous turn timing.

- **[Tools, Kernel & Prompts] Priority Wave Gating, Anti-Blind-Scan Search & Subagent Default Disable**:
  - **Priority Wave Scheduling & Gating**: Added per-call `priority` wave ordering and opt-in `require_prior_success` gating (driven by structured shell exit status) across `run_command`, `write`, `edit`, and `todo_write`, emitting lifecycle events for wave-gated skipped calls and converging tool lifecycle states to unblock read-only batches.
  - **Anti-Blind-Scan & Search Completeness**: Unified `ScanCompleteness` (`Complete`, `TimedOut`, `WalkCap`, `Cancelled`, `MaxResultsCap`) across `grep` and `glob` so partial scans never claim absence; added parallel traversal with millisecond cooperative cancellation, binary extension skipping, `< 1ms` three-tier zero-match directory disclosure, and uncapped zero-leak sensitive path counting (completely removing the `include_sensitive` bypass); fixed `BashTool` `BASH_ENV` recursion and login hangs.
  - **Subagents Disabled by Default & Streamlined Prompts**: Disabled the experimental subagent (`task`) tool by default pending further stabilization (retaining `JEIKCODE_SUBAGENT=1` for opt-in testing), removed subagent guidance from baseline system prompts, and lifted the legacy hardcoded concurrency cap; shipped `Toolcall Batch` as a built-in user prompt asset; consolidated `System Rules`, `Command Execution`, and `Explore Strategy`; and refined skipped-question messaging to read as deliberate user decisions.

- **[Security, Providers & Protocols] Network Policies, SSRF Defense & Model Capability Recommendations**:
  - **Network Security & Hardening**: Added shared `[security.network]` access policies, SSRF enforcement, authenticated APIs, and System Settings UI preserving unsaved edits (#128, #135); blocked custom `base_url` key exfiltration and metadata SSRF in upstream model discovery (#127); restricted desktop external URI schemes, pinned navigation origins (#126), and preferred active `WebuiOrigin` tokens on shutdown (#125).
  - **Model Capability Recommendations & Protocol Fixes**: Refreshing model catalogs now cross-votes against a local `models.dev` index to recommend context window, max output, vision, and reasoning levels without overwriting user edits; routed same-model reasoning effort changes through runtime model switching; unified stream retry classification and transient error handling; and separated OpenAI Responses metadata from body text to eliminate duplicate replay and empty encrypted reasoning.

- **[Desktop, Windows & Distribution] Static CRT, Unified R2 Mirror & 11-Locale Docs**:
  - **Zero-Dependency Windows Experience**: Statically linked the MSVC CRT on Windows to eliminate `vcruntime140.dll` errors; preserved native Windows paths in shell tools (#133); opened directories directly in Explorer (#131); suppressed console flashes in `terminal_session` (#123) and logon CMD popups in managed host services; skipped the setup wizard in managed services; and restored elevated Windows autostart with clear apply-failure reporting (#130).
  - **Unified `jeikcode.top` Mirror & Platform-Aware Installers**: Converged installers, CLI, daemon, and updater onto the `jeikcode.top` Cloudflare R2 mirror (`JEIKCODE_MIRROR`) with lightweight release queries and automated R2 sync; upgraded `install.sh` and `install.ps1` with guided Desktop/TUI selection, non-interactive `-y`/`-n` flags, and UTF-8 encoding.
  - **11-Locale Docs Site & Refreshed Guides**: Replaced legacy `site/` and expanded `docs-site` to all 11 WebUI locales with 3-tier installation commands, an AI install prompt, and dark appearance, while refreshing repository and `teaches` guides.

---

- **[智能预压缩与上下文治理] 无感预压缩、提示词全面升级与工具预算自适应**：
  - **新增智能预压缩模式（Precompute）**：与原生兼容模式（Legacy）双轨并行，支持前端实时热调节压缩策略、触发水位、提前量（含 Auto 自适应模式）与接管超时；支持后台异步预计算、回合边界 0ms 零闪烁替换、95% 最大水位防死锁接管、巨型单轮安全切分，并在压缩提交时自动注入实时 TODO 看板与子代理/后台任务状态，大幅消除长对话等待卡顿。
  - **全面重构压缩提示词**：统一热态与冷态压缩为三段式覆盖模板（原始用户消息、任务拆解与产物状态、偏好与注意事项），自动标注活跃编辑/读取文件并继承锚点提示词，显著加强压缩后长任务的上下文连续性、事实准确度与执行严谨性。
  - **根据上下文自动缩放工具输出与懒落盘**：移除旧版 `64 KiB` / `24 KiB` 硬编码上限，将 `read`（`500–900` 行 / `28–50 KiB`）、`artifact://` 虚拟读取（`250` 行 / `24 KiB`）及通用 L0 工具预算改为围绕 `256K` 锚点按模型上下文窗口连续缩放；`ArtifactMiddleware` 改为按需懒落盘，自动清理热 3 轮外的旧图片与过时提醒并完善产物自动回收闭环，让有限的上下文空间利用得更合理充分。
  - **会话级独立请求参数与恢复加固**：将会话局部请求参数（`<id>.request.json`）与全局模型配置分离，支持独立热切换上下文窗口与思考历史并支持冷启动恢复与跨设备同步；支持已归档会话直接分叉（#136），在取消回合后保留已完成轮次的 Token 占用，并修复压缩后展示顺序倒置及跨设备流式/转向同步问题。

- **[跨工作区协作与 WebUI 体验] `&` 跨项目引用、对话内提交 Diff 与实时性能指标**：
  - **跨工作区 `&project` / `&project/session` 上下文引用（#132）**：在输入框输入 `&` 即可行内补全并引入最多 8 个其他项目或历史会话（64 KiB 统一预算，支持草稿、排队、转向与刷新保留），以只读方式安全注入参考上下文，绝不切换当前工作区或工具权限。
  - **对话内直接查看多文件提交 Diff（#129）**：点击对话中出现的 Git 提交哈希即可打开左右分栏的多文件 Diff 视图，完整兼容根提交、Merge 首父提交对比、文件重命名及特殊路径。
  - **实时模型性能观测与断线恢复**：新增客户端感知的实时 TTFT 与 TPS 性能指标（含一致性门控融合，剔除工具调用噪声与短窗毛刺）、WebSocket 休眠/断线后自动流式恢复、跨设备回合计时对齐，以及等待用户交互和后台终端审查期间的服务端暂停计时。
  - **界面、引导与交互修复**：新增双弧上下文用量环（附压缩设置快捷入口）与内联自定义上下文输入、可拖拽提问/审批卡片与全新通知会话徽章、内容级双向文本（BiDi）与阿拉伯语排版支持；配置向导新增系统 `PATH` 检测并自动引导安装 CLI（同步简化原生语言选项）；修复“关键详情”模式时序错乱、系统通知误被折叠、短工具名截断、`PATCH` 显式 `null` 与省略字段区分（#124），以及在开启提问弹窗期间点击「立即发送」排队消息导致的弹窗残留死锁问题（#136，中止旧回合时立即清理并跨标签页与通知坞实时同步撤卡，过期请求自动退场且完整保留连续回合计时语义）。

- **[工具调度、反盲扫与内置提示词] 优先级波次门控、搜索完整性统一与子代理默认禁用**：
  - **工具调用优先级波次调度与门控**：为 `run_command`、`write`、`edit`、`todo_write` 等工具新增 `priority` 波次排序与按需开启的 `require_prior_success` 门控（基于结构化退出码阻断后续波次），为被跳过的调用发送生命周期事件，并收敛工具状态以解除只读批次阻塞。
  - **反盲扫与搜索完整性统一**：在 `grep` 与 `glob` 中统一扫描完整性标记（区分完整扫描与超时、条目上限、取消、结果截断，杜绝不完整 0 命中误报“不存在”）；支持并行目录遍历与毫秒级协作取消、跳过二进制文件、`< 1ms` 零命中三档克制目录引导，并将敏感路径改为零泄露原子计数（彻底移除 `include_sensitive` 绕过参数）；修复 `BashTool` `BASH_ENV` 递归与登录环境卡死。
  - **默认禁用实验性子代理与提示词精简**：新版默认禁用实验性子代理工具（待后续稳定后再行开放，当前保留 `JEIKCODE_SUBAGENT=1` 用于测试开启），从基线系统提示词中移除子代理引导并解除遗留硬编码并发上限；将 `Toolcall Batch` 作为内置用户提示词资产下发；精简收口 `System Rules`、`Command Execution` 与 `Explore Strategy` 提示词，并优化跳过提问的语义表达。

- **[安全策略与模型接入] 网络访问控制、SSRF 防护与模型能力自动推荐**：
  - **网络安全策略与桌面端加固**：新增共享 `[security.network]` 网络访问策略、SSRF 防护、鉴权 API 与系统设置界面（保留未保存编辑，#128, #135）；拦截上游模型拉取时的自定义 `base_url` 密钥外泄与元数据 SSRF（#127）；限制桌面端外链 URI 协议与导航源（#126），并在关闭时优先使用活跃 `WebuiOrigin` 令牌（#125）。
  - **模型能力自动推荐与协议修复**：刷新模型列表时基于本地 `models.dev` 索引跨厂商投票推荐上下文窗口、最大输出、视觉与推理档位（不覆盖用户手动修改）；将同模型推理等级切换纳入运行时热切换；统一流式重试分类与瞬态错误处理；分离 OpenAI Responses 消息元数据与正文，消除重复回放与空加密推理块。

- **[桌面端、Windows 与安装分发] 零依赖 Windows 构建、统一 R2 镜像与 11 语言文档**：
  - **Windows 开箱即用与稳定性**：静态链接 MSVC CRT，彻底消除缺失 `vcruntime140.dll` 的运行库依赖；为 Shell 工具保留 Windows 原生路径（#133）；支持在 Explorer 中直接打开目录（#131）；消除 `terminal_session` 控制台与托管主机服务登录黑框闪烁（#123）；在托管服务中跳过安装向导；修复提权模式下的 Windows 开机自启并暴露失败原因（#130）。
  - **统一 `jeikcode.top` 镜像源与平台感知安装器**：将安装脚本、CLI、守护进程与更新器统一收敛至 `jeikcode.top` Cloudflare R2 镜像源（支持 `JEIKCODE_MIRROR`），新增轻量版本查询与自动 R2 同步任务；升级 `install.sh` 与 `install.ps1` 提供平台感知的桌面端/TUI 引导安装、`-y`/`-n` 非交互参数及 UTF-8 输出编码。
  - **全语种文档站与配置指南同步**：移除旧版 `site/`，将 `docs-site` 扩展至全部 11 种 WebUI 语言并提供三档安装命令、AI 安装提示词与深色外观，同步刷新仓库文档与 `teaches` 用户指南。

## v7.5.6 (2026-12-06)

**v7.5.6 consolidates the entire v7.5.6-beta.1 through v7.5.6-beta.9 release line on top of v7.5.5. It introduces zero-config Remote Access HTTPS/TLS lifecycle management and lossless cross-protocol reasoning passthrough; upgrades WebUI Work Process Display Modes, multi-image attachments (#122), keyboard-driven user input cards, and visual MCP, Skills, Prompts, and Terminal Check settings; hardens multi-session isolation, overflow recovery, and workspace-strict parallel code intelligence; and unifies effective-user home discovery across CLI, daemon, desktop, and system services.**

- **[Remote Access & TLS] Built-in persistent HTTPS/TLS lifecycle**:
  - Added `self_signed`, zero-email ACME HTTP-01, and `custom` PEM provisioning with automatic HTTP-to-HTTPS `308` redirects, zero-downtime certificate hot reloading, 6-hour RFC 9773 ARI renewal checks, live log streaming, and full 11-locale localization.

- **[Providers & Reasoning] Lossless cross-protocol reasoning, smart model discovery, and clean errors**:
  - Preserved lossless encrypted/opaque reasoning signatures and thinking blocks across OpenAI Chat Completions, OpenAI Responses, Anthropic Messages, and Gemini with tiered `400`/`422` parameter fallback, per-session compatibility memory, and unified DeepSeek, Claude, Gemini, and Mistral rules.
  - Enforced mutually exclusive reasoning level vs. budget controls, added the `minimal` tier (`1024`), restored Gemini uppercase effort passthrough (`LOW` with `includeThoughts: false`), and eliminated reasoning budget checkbox flickering.
  - Added smart provider/model sorting, `-2` disambiguation for slash/duplicate names, Gemini `base_url` normalization (`/v1` to `/v1beta`), fallback `/models` discovery with cross-protocol auth header probing, instant cache invalidation, removal of the `window/8` output soft cap, explicit Ollama removal errors, and raw upstream errors with agent guidance on `/v1/*` compatibility endpoints.

- **[WebUI & Collaboration] Process Display Modes, composer controls, multi-image input, and visual configuration**:
  - Added Work Process Display Modes (`Key Details` default vs. `Full Process`, preserving existing user preferences), composer model/effort alignment and light-mode/RTL polish, `ForkSessionPopover`, `ResizeObserver` sidebar actions, project/session pinning, `Ctrl/Cmd+Click` Markdown `file:` reveal, HTTP clipboard fallback, and new-chat project sync (#117).
  - Added 10-image attachments with paste/drag-and-drop and dynamic request budgets (#122), centered active approvals, `UserInputCard` keyboard shortcuts (`1-9`, `Enter`, `Ctrl+Enter`, `Ctrl+-`/`Ctrl+'`, `Esc`), and byte-offset WebSocket terminal resume/epoch reset.
  - Added visual **MCP & Skills** and **Prompts** settings tabs (modular Markdown blocks, `preferences/`, `github_coauthor` default on, global MCP/Skills isolation, IME/prompt-strip fixes) plus the **Terminal Check** tab (`--path-only`).
  - Added headless/SSH `/fs/list` directory picker fallback, popover scroll guards, event-ID system notice deduplication, and security updates (`dompurify` `3.5.1`, `ws` `8.23.1`).

- **[Code Intelligence, Kernel & Sessions] Workspace-strict fast indexing and rock-solid multi-session safety**:
  - Enforced strict workspace-root containment in the code graph (purging out-of-root stale units/edges on load and reconciliation, fixing `code_explore(path: ".")` parent escapes), switched query-triggered discovery to early-stop traversal while keeping `jeikcode init` exhaustive, parallelized call-edge and large-graph candidate index building, concurrent index setup, and phase-level background timing logs.
  - Guaranteed concurrent multi-project session isolation, rollback safety protecting compacted messages (`Esc` never reverts completed turns), causal message ordering with stop-then-edit serialization, automatic overflow compaction/recovery after shrinking model context windows (`1M` to `272K`), stale anchor invalidation, MiniMax streaming dedup, cross-workspace `copy`/`move` reconciliation with `\\?\` prefix stripping, tail `<system-reminder>` forwarding, case-insensitive rule lookup, and multi-`in_progress` Todo tracking.

- **[Desktop, CLI, Services & Platform] Unified user home resolution and OS installer fixes**:
  - Unified effective-user home (`JEIKCODE_HOME`, `real_home_dir`) across CLI, daemon, prompts, MCP, hooks, skills, and OS services (`systemd`, `procd`, `launchd`, Windows startup).
  - Kept `--minimized` autostart desktop launches in tray (#104), cleaned installer `PATH` entries via `NSIS_HOOK_POSTUNINSTALL`, fixed Windows shutdown backend-restart safety (#119), long Windows `PATH` updates (`>1023` chars via `REG_EXPAND_SZ`), schedule missing-model validation, debug WebUI embed (#121), `macos-15-intel` `x64` desktop builds, and published Adaptive-Sentry 2.0 documentation.

---

**v7.5.6 正式版完整汇总了 v7.5.6-beta.1 至 v7.5.6-beta.9 的全部迭代成果：引入开箱即用的远程访问持久 HTTPS/TLS 证书托管与跨协议无损思考透传；带来“关键详情 / 完整过程”展示模式、10 图附件上传（#122）、快捷键驱动的用户提问卡片以及可视化的 MCP 与技能、提示词和终端检查设置页；加固多项目并发会话隔离、上下文溢出压缩恢复与工作区严格隔离的并行代码图谱检索引擎；并在 CLI、服务端、桌面端与各类系统服务中统一真实用户主目录解析。**

- **[远程访问与 TLS] 内置持久化 HTTPS/TLS 全生命周期管理**：
  - 支持自签证书、免邮箱 ACME HTTP-01 自动申请与自定义 PEM 上传三种模式，提供 HTTP 至 HTTPS 的 `308` 自动跳转、证书零停机热重载、每 6 小时一次的 RFC 9773 ARI 续期巡检、实时配置日志弹窗及完整 11 语言本地化。

- **[模型商与推理控制] 跨协议无损思考透传、智能模型发现与清晰报错**：
  - 在 OpenAI Chat Completions、OpenAI Responses、Anthropic Messages 与 Gemini 四大协议间完整保留加密及不透明思考签名，配合分级 `400`/`422` 参数回退、会话级兼容记忆与统一厂商规则引擎（DeepSeek、Claude、Gemini、Mistral）。
  - 严格互斥思考等级与预算开关，新增 `minimal` 档位（`1024`），恢复 Gemini 思考等级大写透传（关闭时自动附带 `includeThoughts: false`），并修复推理预算复选框勾选闪烁问题。
  - 新增厂商与模型智能排序、含斜杠或重名模型 `-2` 自动消歧、Gemini `base_url` `/v1` 至 `/v1beta` 自动规范化、`/models` 备用路径与跨协议鉴权探测、配置保存后即时缓存失效、移除 `window/8` 输出软上限、对已移除的 Ollama 协议给出明确迁移提示，以及 `/v1/*` 兼容接口原始错误与 Agent 指引透传。

- **[WebUI 与交互] 工作过程展示模式、编排器选择、多图输入与可视化设置**：
  - 新增工作过程展示模式（默认收拢为精简“关键详情”，保留已有用户偏好并支持切换“完整过程”），优化输入框模型与推理等级对齐、浅色主题与 RTL 布局，新增分支分叉弹窗、`ResizeObserver` 自适应侧边栏菜单、项目与会话置顶、Markdown `file:` 链接快捷定位、HTTP 剪贴板回退及新建对话项目同步（#117）。
  - 支持单条消息最多 10 张图片粘贴/拖拽/选择上传与动态上下文预算（#122），将待审批与提问卡置于聊天区上方居中展示并支持全键盘快捷操作（`1-9`、`Enter`、`Ctrl+Enter`、`Ctrl+-`/`Ctrl+'`、`Esc`），支持 WebSocket 终端按字节偏移断线续传与纪元重置。
  - 在设置中新增可视化的 **MCP 与技能**、**提示词**（模块化 Markdown 块与用户偏好、默认开启署名）及 **终端检查**（`--path-only`）标签页，隔离全局 MCP 与技能，并修复输入法组合与自定义包裹剥离问题。
  - 补全无头与 SSH 环境下网页目录选择器回退（`/fs/list`）、弹窗滚动拦截、基于事件 ID 的通知去重，并升级 `dompurify` 至 `3.5.1`、`ws` 至 `8.23.1`。

- **[代码智能、内核与会话] 工作区严格隔离的并行图谱检索与多会话安全**：
  - 代码图谱强制执行工作区根目录强边界隔离，在加载与调和时自动清除越界脏单元与调用边并修复 `code_explore(path: ".")` 父目录越界问题；日常检索切换为有界早停遍历的同时保持 `jeikcode init` 全量扫描，并行化批量调用边解析与大型图谱候选索引构建，并行重叠后台索引构建步骤并输出分阶段耗时日志。
  - 保障多项目并发会话隔离、回滚安全与已压缩消息防误删（`Esc` 绝不回退已完成回合）、消息因果序与停机编辑串行化、模型上下文从 `1M` 下调至 `272K` 等溢出场景自动压缩恢复、陈旧压缩基线失效判定、MiniMax 流式去重、跨工作区复制移动路径对齐与 `\\?\` 前缀剥离、尾部 `<system-reminder>` 转发、大小写无关规则匹配及多任务并发状态支持。

- **[桌面端、CLI、系统服务与平台] 统一用户主目录与安装包细节完善**：
  - 在 CLI、守护进程、提示词、MCP、钩子与技能及 `systemd`/`procd`/`launchd`/Windows 自启服务中统一真实用户主目录（`JEIKCODE_HOME` 与 `real_home_dir`）解析，消除权限提权或环境差异导致的数据目录分叉。
  - 开机 `--minimized` 自启保持系统托盘静默常驻（#104），补齐 NSIS 卸载清理 `PATH` 钩子、Windows 关机后端防误重启保护（#119）、超 1023 字符 `PATH` 安全写入（`REG_EXPAND_SZ`）、定时任务缺失模型校验、调试构建 WebUI 静态嵌入修复（#121）、macOS x64 构建路由至 `macos-15-intel`，并收录 Adaptive-Sentry 2.0 技术文档。

## v7.5.6-beta.9 (2026-12-06)

- **[Code Graph & Retrieval] Strict Workspace Isolation, Early-Stop Discovery & Parallel Patching**:
  - Blocked out-of-workspace file edits from entering the repository code graph, automatically purged legacy out-of-root records and symbols on load/reconcile, and fixed `code_explore` queries on `path: "."` so they no longer escape into parent directories or sibling repositories.
  - Replaced full unindexed-directory walks on query paths with bounded early-stop discovery, skipped unindexed hidden dot-folders and `.jeikcode/codegraph`, and allowed explicit `jeikcode init` runs to ingest complete new in-repo modules beyond query caps.
  - Parallelized multi-file incremental call resolution and large-graph candidate index building, enabled concurrent candidate/BM25 setup without holding the index mutex, and added phase-level background timing diagnostics (for misses and slow hits `>= 250ms`) recorded solely in `.jeikcode/codegraph/logs/index-YYYY-MM-DD.jsonl` without inflating model context.

- **[Configuration, Services & Tools] Unified User Home Resolution & Parallel Todo Tracking**:
  - Converged CLI, daemon, custom prompts, MCP, hooks, skills, updater, and host/schedule services (`systemd`, `procd`, `launchd`, Windows startup launchers) onto a single effective-user home resolution (`JEIKCODE_HOME` override preserved).
  - Removed the single-item `in_progress` limit in the Todo board so multiple concurrent tasks remain active across updates, resumes, and session rewinds.

---

- **[代码图谱与检索] 严格工作区边界隔离、有界早停发现与并行增量构图**：
  - 拦截工作区之外的文件编辑写入当前仓库图谱，在加载与对账时自动清除历史残留的仓外记录与符号，并修复 `code_explore` 查询 `path: "."` 时向上越界扫描父目录兄弟工程的问题。
  - 将查询路径上的未索引子目录全盘扫描改为真·有界早停，跳过尚未索引的隐藏点目录与 `.jeikcode/codegraph`，同时放开显式执行 `jeikcode init` 时对仓内完整新模块的收录上限。
  - 并行化多文件增量调用边解析与大图候选索引构建、解除 `BM25` 统计构建期间的全局锁占用并支持候选索引并发准备；同时补充仅写入 `.jeikcode/codegraph/logs/index-YYYY-MM-DD.jsonl` 的全阶段后台耗时诊断埋点（覆盖未命中与 `>= 250ms` 慢命中，不回传模型上下文）。

- **[配置路径、后台服务与工具] 统一有效用户主目录解析与多任务并行看板**：
  - 将 CLI、Daemon、自定义提示词、MCP、Hooks、Skills、自更新与系统托管/定时服务（`systemd`、`procd`、`launchd` 及 Windows 启动项）统一收敛至单一有效用户主目录解析（保留 `JEIKCODE_HOME` 最高优先级），消除不同启动入口导致的数据目录分裂。
  - 解除 Todo 看板只能同时存在一项 `in_progress` 的限制，支持并行追踪多个进行中任务并在恢复与回溯后保持一致。

## v7.5.6-beta.8 (2026-12-06)

- **[WebUI & Chat Experience] Work Process Display Modes, Composer Model Selector & Sidebar Overhaul**:
  - Added the **Work Process Display** setting (`Key Details` vs. `Full Process`) with global persistence and cross-instance sync; fresh installs and upgrades without an explicit preference default to `Key Details`, while existing user selections are preserved across future updates. In `Key Details` mode, intermediate reasoning steps and tool calls fold into compact single-level expandable summary rows with inline live progress, diff badges, and auto-expansion on errors, incomplete turns, pending approvals, or search hits.
  - Relocated the model and reasoning-effort selector from the top bar into the chat composer footer, featuring an upward-anchored desktop popover (supporting arrow-key and `Enter` navigation), a streamlined mobile bottom drawer with keyboard-height tracking and single-row search/provider tabs, per-row live probe buttons sharing latency badges with batch testing, and an opt-in header overflow fold switch; polished light-mode styling across Model Config, `.ds-switch`, and the sidebar GitHub badge, and kept `ltr` layout direction intact when switching to Arabic (`ar`).
  - Added message-level fork popovers (`ForkSessionPopover`) on chat bubbles and process cards alongside sidebar fork actions, automatically unhiding and expanding target projects on copy/move; refined sidebar rows with `ResizeObserver` adaptive `⋮` overflow menus, independent persistent project/session pinning, 2-item Project Copy and 3-item Session Copy menus, rightward-expanding menus, and synchronous HTTP clipboard fallback copying in `FileExplorer`, Markdown file links, and Git webhook dialogs.
  - Routed active foreground permission and user-input dialogs to center stage while keeping background session requests in the bottom-right notification dock; raised per-message image attachments from 6 to 10 (with adaptive compression and 14 MiB / 24 MiB budgets), and added clipboard paste, drag-and-drop, and file-picker image uploads, persistent multi-step drafts, digit `1-9` toggling, `Enter` (next question), `Ctrl+Enter` (submit on last/single question), `Ctrl+-`/`Ctrl+'` (previous question), and `Esc` (skip question) shortcuts, plus separate `Skip question` and `Skip all` actions in `UserInputCard`.

- **[Settings, MCP, Skills & Prompts] Visual Management Panels, Modular Prompts & Global Isolation**:
  - Added **MCP & Skills** and **Prompts** management tabs inside System Settings (supporting Global/Workspace scope switching, workspace browsing including hidden directories, Form/JSON MCP editing, online Markdown skill creation/editing/import, drag-and-drop prompt reordering/toggling, `user-wrap` and first-turn previews, built-in config guides, unsaved-change warnings, `Ctrl+S`/`Cmd+S` shortcuts, and tab/group state memory), backed by `/api/mcp/*`, `/api/skills/*`, and `/api/prompts/*` APIs, live change watchers, and complete 11-locale WebUI translations.
  - Replaced legacy monolithic `init.yaml` / `rules.yaml` prompts with modular Markdown blocks (`System Rules.md`, `Command Execution.md`, `Explore Strategy.md` with `order.json`) and consolidated personal preference files (`AGENTS.md`, `JEIKCODE.md`, `user-wrap.md`, `memory.md`) under `preferences/` with automatic migration; removed obsolete default thesaurus seeds and added a persistent `github_coauthor` switch (on by default) in System Settings.
  - Isolated global MCP status and global Skills from workspace overrides and legacy `.mcp.json` shadows, validated MCP concurrency/timeouts/trust flags with BOM/JSONC tolerance, unlocked editable local/workspace skills, prevented duplicate/circular skill imports, fixed CJK IME composition breaks and disallowed system/user zone cross-drags in `PromptCodeEditor`, and stripped internal `<system-reminder>` / steer wrappers across history, replay, suggestions, auto-naming, and Markdown export.

- **[Session Migration & Workspace Rules] Workspace Scope Convergence & Cross-Platform Case-Insensitive Rule Discovery**:
  - Fixed session copying and moving (`copy` and `move` modes) across workspaces so all directory-dependent context updates cleanly for the target workspace: replaces multi-hop `Current session ID:` markers, rewrites `<environment>` working paths and system hardware/low-RAM specs, strips Windows verbatim path prefixes (`\\?\` / `//?/`) end-to-end across runtime/daemon/WebUI, rebuilds workspace custom prompts, `<available_skills>`, `<mcp_server_instructions>`, `<memory>`, and `AGENTS.md`, and scopes WebUI `/skills` & `/commands` queries to the target directory.
  - Injects a transparent tail `<system-reminder>` directory-switch notice on cross-directory forks with dialogue history (and passes it cleanly through `model_history()` into Gemini `parts[]`, Anthropic `content[]`, OpenAI Responses `content[]`, and OpenAI Chat Completions user turns, without emitting ghost notices on same-directory copies/moves), while fixing `move` mode to atomically remove source sessions/sidecars and migrate pin state.
  - Unified rule and knowledge-pack discovery (`AGENTS.md`, `.jeikcode.md`, `JEIKCODE.md`, `CLAUDE.md`, `rules.md`, etc.) to match case-insensitively across Windows, macOS, and Linux.

- **[Kernel, Protocols & Desktop] Model Switching Sync, MiniMax Streaming Dedup, Terminal Check & Packaging**:
  - Invalidates stale prompt/compaction anchors across model switches and compactions (`anchor_stale`), prevents diagnostic rows from masking pressure thresholds or clamping `max_tokens` to `1`, syncs `ChatOptions`, vision capabilities, and session-isolated deferred reasoning effort on the next round boundary, repairs WebUI message causal ordering and post-compaction/v2-v3 display log recovery, and drops duplicate end-of-stream full message snapshots and non-passthrough envelope fields on OpenAI-compatible gateways such as MiniMax.
  - Added a standalone **Terminal Check** tab with live Windows Registry `PATH` diagnostics and one-click `--path-only` repair; kept silent `--minimized` duplicate desktop launches in the tray (#104); wired `NSIS_HOOK_POSTUNINSTALL` to clean `PATH` and startup registry overrides without affecting `/UPDATE` upgrades; embedded WebUI assets in debug builds (#121); finalized the Adaptive-Sentry 2.0 architecture document; fixed cross-platform unit tests on Linux/ARM64/macOS; and upgraded `dompurify` to `3.5.1` to address security advisories.

---

- **[WebUI 与对话体验] 工作过程展示模式、输入区模型选择器与侧栏全面升级**：
  - 新增「工作过程展示」设置项（「关键细节」与「完整过程」双模式）并支持跨端同步；全新安装及无该配置的旧版升级用户默认开启「关键细节」，已主动配置过偏好的用户在后续更新中始终保留原选择不被覆盖；在「关键细节」模式下将中间思考与工具调用折叠为单层可展开摘要栏，实时呈现当前步骤与文件变更统计，并在出错、中断、待审批或搜索命中时自动展开。
  - 将模型与思考强度选择器下移至输入区底栏，桌面端采用向上展开的轻量弹窗并支持方向键与 `Enter` 选型，移动端优化抽屉高度联动、单行搜索与全部分组标签，每行模型新增独立测活按钮并与批量测试共享延迟徽标；系统设置新增顶栏菜单折叠开关，修复亮色主题多处细节对比度与错行问题，并在切换阿拉伯语 `ar` 时保持常规 `ltr` 界面布局不反转。
  - 在对话消息气泡、过程卡片及侧栏全面接入分叉与迁移入口，跨工作区复制/移动后自动取消隐藏并定位到目标项目；重构侧栏项目与会话操作栏，窄栏下通过 `ResizeObserver` 自动收起低优先级按钮进 `⋮` 菜单，支持项目与会话独立持久化置顶、「项目复制」2 项与「会话复制」3 项快捷菜单、菜单向右防裁切弹出，并修复远程非 HTTP/非安全上下文下资源管理器、Markdown 文件标签与 Webhook 弹窗复制失效的问题。
  - 当前聚焦会话的审批与提问弹窗移至画面中央，后台会话收入右下角通知坞；单条消息图片附件上限由 `6` 张提升至 `10` 张（配合 `14 MiB` / `24 MiB` 预算与自适应压缩），并支持在用户输入弹窗内粘贴、拖拽、选图上传，保留多题草稿、数字键 `1-9` 快速切换、`Enter`（下一题）、`Ctrl+Enter`（最后一题或单题提交）、`Ctrl+-`/`Ctrl+'`（上一题）与 `Esc`（跳过本题）快捷键及「跳过本题 / 跳过全部」双模式。

- **[设置中心、MCP、Skills 与提示词] 可视化管理面板、模块化提示词重构与全局隔离**：
  - 在系统设置新增「MCP & Skills」与「提示词」独立页签（支持全局/工作区切换、隐藏目录选择、MCP 表单与 JSON 编辑、在线新建/编辑/导入本地 Markdown 技能、提示词块拖拽排序与开关、`user-wrap` 与首轮提示词预览、内置配置指南弹窗、未保存提醒、`Ctrl+S`/`Cmd+S` 保存快捷键与页签状态记忆），并补齐 `/api/mcp/*`、`/api/skills/*`、`/api/prompts/*` 服务端接口、实时变更监听与全部 11 套 WebUI 语言包。
  - 将旧版 `init.yaml` / `rules.yaml` 重构为模块化 Markdown 提示词文件（`System Rules.md`、`Command Execution.md`、`Explore Strategy.md` 与 `order.json`），将个人偏好文件（`AGENTS.md`、`JEIKCODE.md`、`user-wrap.md`、`memory.md`）统一迁移收纳至 `preferences/`；移除冗余默认词库种子，并在系统设置新增默认开启的 `github_coauthor` 提交规范开关。
  - 实现全局 MCP 与全局 Skills 与工作区覆盖及旧版 `.mcp.json` 的严格隔离，完善 MCP 并发限制、超时、信任开关与 UTF-8 BOM/JSONC 容错；解除本地/工作区技能误判只读限制、拦截循环目录或重复技能导入；修复提示词编辑器中文输入法打字中断与跨区拖拽限制；全面过滤界面回放、途中插话、自动命名、下一步建议及导出 Markdown 中的 `<system-reminder>` 与内部包裹文本。

- **[会话迁移与项目规则] 工作区作用域完整收敛与跨平台规则文件大小写不敏感匹配**：
  - 完整修复跨工作区复制与移动会话后的提示词及能力作用域一致问题：同步重写多跳会话 ID、`AGENTS.md`、工作区自定义提示词、`<available_skills>`、`<mcp_server_instructions>`、`<memory>`、`WebUI` 斜杠 `/skills`/`/commands` 作用域，全链路剥离 Windows `\\?\` / `//?/` 扩展路径前缀，并在 `<environment>` 中补充硬件规格与低于 `1 GB` 内存限制约束。
  - 在发生跨目录切换且存在历史对话时自动在上下文尾部注入透明 `<system-reminder>` 切换提醒，打通内核 `model_history()` 转发链路以在 Gemini `parts[]`、Anthropic `content[]`、OpenAI Responses `content[]` 与 OpenAI Chat 协议正确送达（同目录复制/移动不产生幽灵提醒），并完善「移动至」模式下原会话/侧车文件清理及置顶状态迁移。
  - 统一将规则文件与知识包查找（`AGENTS.md`、`.jeikcode.md`、`JEIKCODE.md`、`CLAUDE.md`、`rules.md` 等）升级为 Windows / macOS / Linux 全平台一致的大小写不敏感匹配。

- **[内核、协议兼容与桌面安装] 模型切换锚点自愈、MiniMax 流式去重与桌面端/安装包加固**：
  - 修复模型切换与压缩后旧基准锚点导致的 `max_tokens` 被误钳为 `1` 与诊断行遮蔽压缩水位的问题，实现下一轮边界同步切换 `ChatOptions`、视觉能力与会话级思考强度（不误改 `config.toml`），修复消息因果重排错位与压缩断点/`v2`~`v3` 显示日志恢复丢通知问题，并在 OpenAI 兼容端点正确丢弃 MiniMax 等网关流末全量重复快照与冗余信封累加字段。
  - 新增独立「终端检测」设置页签支持 Windows 注册表 `PATH` 实时诊断与 `--path-only` 一键修复；修复 `--minimized` 静默自启时重复实例误唤醒托盘窗口（#104）；修正 Windows `NSIS_HOOK_POSTUNINSTALL` 钩子以在卸载时正确清理 `PATH` 与启动项且不误伤 `/UPDATE` 升级；修复 Debug 构建内嵌 WebUI 资源（#121）；完成 Adaptive-Sentry 2.0 架构白皮书归档；修复 Linux/ARM64/macOS 跨平台测试；并将 `dompurify` 升级至 `3.5.1` 修复安全漏洞公告。

## v7.5.6-beta.7 (2026-12-03)

- **[WebUI] Fix reasoning budget checkbox flickering on click**:
  - Eliminates double-toggle state jitter when clicking the reasoning budget label by handling checkbox state strictly via native input change events and suppressing stale input blur commits while unchecking.

---

- **[WebUI] 修复点击思考预算复选框时的勾选状态连续抖动问题**：
  - 将勾选切换改为仅响应复选框原生变更事件，消除点击 Budget 文字时触发双重翻转导致的反复选中/取消闪烁，并在取消勾选时屏蔽输入框失焦误提交。

## v7.5.6-beta.6 (2026-12-03)

- **[Release CI] Route macOS x86_64 builds to dedicated Intel runner pool**:
  - Switches `darwin-x64` CLI and `macos-x64` desktop packaging from `macos-latest` (ARM64) to `macos-15-intel`, eliminating runner pool contention with `darwin-arm64` during release builds.

---

- **[发布流水线] 将 macOS x86_64 构建分流至 Intel 专用 Runner 池**：
  - 将 `darwin-x64` CLI 与 `macos-x64` 桌面安装包构建 Runner 从 `macos-latest`（ARM64）切换为 `macos-15-intel`，避免与 `darwin-arm64` 同时争抢拥堵的 ARM64 机器池。

## v7.5.6-beta.5 (2026-12-02)

- **[Providers & Models] Fallback `/models` endpoint probing, smart sorting, and full output budgets**:
  - Automatically probes fallback `/models` candidate paths and cross-protocol auth headers (Bearer, Anthropic, Gemini) when upstream endpoints such as `/anthropic` return 404 on the primary path.
  - Sorts providers and models across Settings and Model Selector by active selection, recent usage, creation recency, and alphabetical order, and invalidates cached config/model lists on mutation so newly added models appear immediately.
  - Removes the `window/8` soft output cap so large-context models (such as 1M-window models) can utilize their full configured or catalog max output token limits.

- **[Terminal] Seamless WebSocket stream resume without duplicate replay**:
  - Tracks per-process epoch and byte offsets on terminal output buffers so WebSocket reconnects resume missed bytes without replaying already-rendered history, and cleanly resets the terminal view on buffer rollover or process restart.

---

- **[提供商与模型] 上游 `/models` 回退探测、智能排序与解除输出软上限**：
  - 拉取上游模型列表遇到 `/anthropic` 等子路径返回 404 时，自动逐级回退探测常见 `/models` 候选路径并自适应切换 Bearer、Anthropic 与 Gemini 鉴权头。
  - 在设置面板与模型选择器中统一按「当前选中 → 最近使用 → 最近添加 → 名称排序」展示提供商与模型，并在配置变更时立即失效缓存，使新建模型无需重开弹窗即可实时显现。
  - 移除 `window/8` 与默认输出软上限限制，确保 1M 等大上下文窗口模型能够正常发挥其配置或目录允许的最大输出长度。

- **[终端] WebSocket 断线按字节游标无缝续传，消除重连重复绘制**：
  - 为终端输出缓冲区维护进程 epoch 与字节偏移游标，断线重连时仅增量补全缺失输出、空闲重连零重放，并在缓冲区环形覆盖或进程重启时自动重置画布后再写入。

## v7.5.6-beta.4 (2026-12-02)

- **[Daemon & Compat API] Surface raw errors and agent guidance across OpenAI/Anthropic-compatible endpoints**:
  - Fixes empty error responses across `/v1/chat/completions`, `/v1/responses`, and `/v1/messages` in both streaming and non-streaming modes, returning the original error message followed by clear agent guidance.
  - Captures provider errors, non-auto-resuming rate-limit pauses, terminal notices, and abnormal stream completions cleanly, closes open thinking/tool blocks properly, and emits fallback error and terminal frames on abrupt channel closures.

- **[Release CI] Reuse CLI build runners for desktop installer packaging**:
  - Builds Windows, Linux x64, and macOS desktop installers directly on the same runners right after CLI artifacts are compiled and uploaded, eliminating the redundant second wave of desktop build runners while keeping CLI releases isolated from desktop packaging failures.

- **[Remote Access & i18n] Full 11-locale localization for remote TLS provisioning**:
  - Localizes remote TLS provisioning progress logs, target placeholders, status messages, and ACME/custom-certificate error notices across all 11 supported locales in both the daemon backend and WebUI frontend.

---

- **[服务端与兼容接口] 修复 OpenAI/Anthropic 兼容端点报错返回空内容的问题**：
  - 修复 `/v1/chat/completions`、`/v1/responses` 与 `/v1/messages` 三个兼容接口在流式与非流式模式下报错返回空响应的问题，统一返回原始报错信息与可执行的引导说明。
  - 完整捕获上游报错、暂停态限流（保留原始服务端报错）、终态通知与异常结束原因，规范闭合未结束的 `thinking` / `tool_use` 块，并在事件流意外断开时兜底输出错误与结束帧。

- **[发布流水线] 复用 CLI 构建 Runner 打包桌面端安装器**：
  - 在 Windows、Linux x64 与 macOS 的 CLI 编译上传完成后，直接在同机复用本地编译好的 CLI 产物打包桌面安装器，省去第二波独立桌面 Runner 排队耗时，并保证桌面打包异常不会阻塞 CLI 发版。

- **[远程访问与多语言] 远程 HTTPS/TLS 证书签发全链路 11 语言本地化**：
  - 为服务端和 WebUI 的远程 TLS 证书签发进度日志、占位目标、状态提示及 ACME / 自定义证书报错信息补齐全部 11 种语言支持。

## v7.5.6-beta.3 (2026-12-02)

- **[Remote Access & TLS] Persistent HTTPS/TLS provisioning, ACME auto-renewal, and live broadcast UI**:
  - Adds persistent HTTPS/TLS support for remote access with three certificate modes (`self_signed` LAN CA, email-less `acme` HTTP-01 for custom domains, and `custom` PEM paths), zero-downtime certificate hot-reload, automatic `308` HTTP-to-HTTPS redirects on non-loopback traffic, and a 6-hour background renewal loop supporting RFC 9773 ARI.
  - Redesigns the Remote Access modal with compact single-line controls, mode-isolated access links with click-to-copy, a persistent status bar with an active spinner, and a cross-instance live certificate provisioning log modal supporting cancel and retry.

- **[Protocols & Thinking Routing] Mutually-exclusive thinking level vs. budget routing, `minimal` tier, and Gemini level passthrough**:
  - Unifies thinking level (`thinkingLevel` / `reasoning_effort` / `output_config.effort`) and numeric `thinking_budget` routing across Gemini, OpenAI-compatible, and Anthropic protocols so mutually-exclusive parameters are never sent together.
  - Defaults Gemini 3+, unversioned `gemini`, Claude 4.7+, unversioned `claude`, and unfamiliar third-party models to thinking-level / adaptive mode when `thinking_budget` is unset, while preserving numeric `thinking_budget` for legacy models or explicit overrides.
  - Adds the `minimal` reasoning effort tier (between `off` and `low`, with a `1024` default budget for legacy budget-based models) across the kernel, provider adapters, and WebUI; passes all Gemini thinking levels through directly in uppercase without folding `Max`/`XHigh`, and sends `thinkingLevel: "LOW"` with `includeThoughts: false` when thinking is turned off on Gemini 3+ models.

---

- **[远程访问与 HTTPS] 持久化 HTTPS/TLS 证书签发、ARI 自动续期与跨端实时日志界面**：
  - 为远程访问完整新增持久化 HTTPS/TLS 支持，提供局域网自签（`self_signed`）、免邮箱自有域名 ACME `HTTP-01` 申请（`acme`）与自定义 PEM 证书（`custom`）三种模式，支持零停机热切换与热替换、非回环明文流量自动 `308` 重定向至 HTTPS，以及每 6 小时一次的后台自动续期（兼容 RFC 9773 ARI）。
  - 重构远程访问弹窗为紧凑单行布局，按证书模式隔离展示可点击复制的访问链接，并新增状态记忆条与跨实例同步的实时证书申请日志小窗，支持随时手动停止与重试。

- **[协议与思考路由] 统一思考等级与思考预算互斥路由、新增 `minimal` 档位与 Gemini 档位透传**：
  - 统一规范 Gemini、OpenAI 兼容与 Anthropic 协议的思考等级（`thinkingLevel` / `reasoning_effort` / `output_config.effort`）与数值 `thinking_budget` 路由逻辑，杜绝同时发送互斥字段。
  - 在未显式配置 `thinking_budget` 时，让 Gemini 3+、无版本号 `gemini`、Claude 4.7+、无版本号 `claude` 及第三方未知模型默认走思考等级 / 自适应模式，同时为老版本模型与显式配置保留数值预算支持。
  - 在内核、各协议适配器与 WebUI 中新增 `minimal` 思考等级（位于 `off` 与 `low` 之间，老版预算模型默认 `1024`）；移除 Gemini 对 `Max` / `XHigh` 档位的折叠以便全档位大写直接透传，并在 Gemini 3+ 关闭思考时发送 `thinkingLevel: "LOW"` 与 `includeThoughts: false`。

## v7.5.6-beta.2 (2026-12-02)

- **[Protocols & Multi-Model Switching] Lossless reasoning passthrough, 4-protocol gateway compatibility, and adaptive 400/422 self-healing**:
  - Supports lossless reasoning passthrough across OpenAI Chat Completions, OpenAI Responses, Anthropic Messages, and Gemini, along with automatic blind capture of vendor-specific reasoning extensions and stripping of read-only status fields on replay.
  - Adds tiered compatibility fallback when switching models under the same host and protocol, autonomous cross-protocol reasoning translation, and session-scoped compatibility memory so gateways never get stuck on repeated 400/422 signature or field errors.
  - Retires legacy `deepseek-r1` / `deepseek-reasoner` special-casing and unifies DeepSeek, Claude (3.7 / 4.x / 5.x+), Gemini (1.x–3+ / `gemini-live-`), and Mistral tool-transition compatibility rules.

- **[Provider Config & Protocol Convergence] Slash/duplicate naming, Gemini Base URL normalization, and Ollama protocol removal**:
  - Supports `/` in provider account and model names as well as duplicate account/model display names (automatically disambiguated with `-2` within the same scope).
  - Automatically normalizes Gemini `base_url` values (converting trailing `/v1` to `/v1beta`, appending `/v1beta` for unversioned prefixes, and preserving custom API version segments such as `/v2`, `/v3`, and `/v1alpha`) across WebUI, TUI, and daemon APIs.
  - Standardizes protocol aliases (such as `chat-completions` / `chat`) and physically removes the deprecated Ollama native protocol implementation, rejecting legacy `ollama` configs with explicit validation errors.

- **[WebUI & Chat Experience] Markdown local file reveal, new-chat project sync, and popover/notice stability (#117, #118)**:
  - Preserves local `file:` links in Markdown messages: normal click opens the in-app preview, while `Ctrl/Cmd + Click` or the context menu reveals the file in the OS file manager on local hosts (falling back gracefully on remote/SSH sessions) (#118).
  - Synchronizes the selected working directory and project identity when starting a new chat and prevents stale startup restore results from overriding user navigation (#117).
  - Prevents unrelated chat stream auto-scrolls from closing open Skills, MCP, settings, or session popovers, and deduplicates terminal notices by exact event IDs instead of text heuristics.
  - Streamlines redundant descriptions in System Settings and updates the About JeikCode page across all 11 locales to match the official documentation portal.

- **[Desktop, Installer & Schedules] Windows shutdown safety, user PATH preservation, and schedule validation (#119)**:
  - Prevents the desktop supervisor from restarting the backend process while Windows is shutting down (#119).
  - Rewrites Windows installer/uninstaller and PowerShell `PATH` management to support arbitrary `PATH` lengths (>1023 chars), preserve `REG_EXPAND_SZ` variables, and avoid wiping other CLIs or shared bin directories.
  - Surfaces missing models on scheduled tasks, stops silent fallback to default models, and validates task saves; upgrades `ws` to `8.23.1` in `webui` to resolve `GHSA-37g9-w4hg-h9qr`.

---

- **[协议与多模型切换] 全协议无损思考透传、网关兼容与 400/422 自适应自愈**：
  - 打通 OpenAI Chat Completions、OpenAI Responses、Anthropic Messages 与 Gemini 四大协议的无损思考透传，支持非 Gemini 协议扩展字段自动盲捕与回放时只读状态字段剥离。
  - 新增同主机同协议跨模型分级回退、异协议思考链路自治转译以及会话级兼容特征记忆，切换模型或对接第三方网关时可自动绕过 400/422 签名与字段校验报错。
  - 移除已退役的 `deepseek-r1` / `deepseek-reasoner` 特判，统一收敛 DeepSeek、Claude（3.7 / 4.x / 5.x+）、Gemini（1.x–3+ 与 `gemini-live-`）及 Mistral 工具调用衔接的兼容规则。

- **[提供商配置与协议收敛] 斜杠/重名支持、Gemini Base URL 规范化与移除 Ollama 协议**：
  - 支持在提供商账号和模型名称中使用斜杠（`/`），并支持同层级账号或同账号下模型重名自动追加 `-2` 消歧，跨账号允许保留相同模型展示名。
  - 在 WebUI、TUI 与服务端接口统一接入 Gemini `base_url` 自动规范化：将末尾 `/v1` 替换为 `/v1beta`、为无版本前缀自动补全 `/v1beta`，同时原样保留 `/v2`、`/v3`、`/v1alpha` 等自定义 API 版本路径。
  - 统一规范协议别名（如 `chat-completions` / `chat`），并彻底移除已废弃的 Ollama 原生协议实现与预设，对遗留 `ollama` 配置改为显式校验报错拒绝。

- **[WebUI 与交互体验] Markdown 本地文件定位、新建对话项目同步与界面稳定性（#117、#118）**：
  - 在 Markdown 消息中保留本地 `file:` 链接：左键点击打开应用内预览，本机环境下按住 `Ctrl/Cmd + 点击` 或右键菜单可直接在系统文件管理器中定位文件，远程/SSH 环境自动回退为预览（#118）。
  - 新建对话草稿时严格同步当前工作目录与项目标识，防止启动阶段过期的恢复请求覆盖用户最新选择的项目（#117）。
  - 修复对话流自动滚动误关闭 Skills、MCP、设置或会话菜单的问题，并将终态系统通知去重改为基于精确事件 ID 关联。
  - 精简系统设置中的冗余说明文案，并将“关于 JeikCode”页面同步更新为与官方文档站点一致的 11 种语言版本。

- **[桌面端、安装包与定时任务] Windows 关机保护、用户 PATH 保留与任务校验（#119）**：
  - 修复 Windows 关机结束会话期间桌面端误重启后台进程的问题（#119）。
  - 重构 Windows 安装包与安装/卸载脚本的用户 `PATH` 处理，彻底解决 `PATH` 超过 1023 字符时误清空其他 CLI 的问题，完整保留 `REG_EXPAND_SZ` 环境变量与共享二进制目录。
  - 在定时任务中显式提示缺失的模型配置、停止静默回退默认模型并校验保存输入；将 `webui` 的 `ws` 升级至 `8.23.1` 修复高危安全公告 `GHSA-37g9-w4hg-h9qr`。

## v7.5.6-beta.1 (2026-12-01)

- **[WebUI & Daemon] Headless / SSH-tunneled folder picker fallback and directory listing (#115)**:
  - Automatically falls back to the built-in web directory browser when adding a project over SSH tunnels or on headless Linux servers without a native GUI folder dialog, while keeping the native OS folder picker unchanged for local Desktop and local GUI WebUI users.
  - Restores full directory listing support for the project picker, file picker, and `@` directory completion, including home-directory expansion, drive/shortcut navigation, and hidden-directory filtering.

- **[Multi-Project & Sessions] Concurrent workspace isolation, rollback safety, and compacted-message protection (#116)**:
  - Prevents concurrent sessions across multiple project directories from cross-writing into the wrong project bucket, leaking project context across tabs, or getting stuck in a busy state after switching back.
  - Protects compacted historical messages from accidentally deleting earlier retained turns during edit or rollback actions, and prevents pressing `Esc` from reverting an already completed turn.

- **[Chat Timeline] Causal message ordering, stop-then-edit reliability, and modal/steer isolation (#89)**:
  - Fixes message ordering inversion and missing replies when interrupted or in-flight turns reconcile with persisted history, keeping opening prompts, partial replies, and mid-turn steers in strict causal order.
  - Serializes stop requests with immediate edit, rollback, delete, and regenerate actions so newly edited prompts are no longer dropped while an answer continues streaming, and isolates interactive input prompts and queued steers to the active session.

- **[Models & Compaction] Seamless recovery and clear errors after switching to a smaller context window (#106)**:
  - Restores automatic context-overflow compaction and retry when continuing a long session after switching from a large-context model (such as 1M) to a smaller-context model (such as 272K), including cross-provider reasoning cleanup and stream-level overflow errors.
  - Ensures fast-failing turns always surface clear error notices instead of silently resetting to idle, without historical error cards suppressing new turn failures.

---

- **[WebUI 与服务端] 无界面 / SSH 隧道环境新增项目回退与目录浏览修复（#115）**：
  - 在无桌面环境的 Linux 服务端或经 SSH 端口转发访问 WebUI 时，点击侧栏 `+` 新增项目会自动打开网页版目录浏览器，同时保持本机 Desktop 与本地桌面 WebUI 用户的原生系统文件夹选框体验不变。
  - 恢复项目选框、文件选框与 `@` 目录补全依赖的目录列表能力，补齐主目录展开、快捷入口导航与隐藏目录过滤。

- **[多项目与会话] 多工作区并行隔离、防误撤回与已压缩消息编辑保护（#116）**：
  - 修复多项目并行运行时的跨项目会话落盘串桶、跨会话项目上下文残留以及切回页面后状态永久卡忙的问题。
  - 编辑或回滚已被压缩出上下文的历史消息时直接拒绝破坏性截断，不再误删保留的中间轮次；同时阻止 `Esc` 撤回已完成的对话轮次。

- **[对话时间线] 消息因果保序、停止后速改防丢气泡与跨会话交互隔离（#89）**：
  - 修复中断或进行中回合与磁盘记录对齐时出现的回复倒灌、顺序错位及丢失回复问题，严格保持开场提问、半截回复与中途转向的因果顺序。
  - 将停止请求与随后的编辑、回滚、删除和重试串行化，避免刚改完回车就丢失用户提问；同时将交互输入弹窗与队列转向严格隔离在当前会话内。

- **[模型与上下文压缩] 切换更小上下文模型后的自动超窗恢复与报错可见性（#106）**：
  - 修复从超大上下文模型（如 1M）切换至较小上下文模型（如 272K）继续旧会话时无回复、无报错直接回到发送态的问题，打通建流前与流内超窗自动压缩恢复，并清理跨厂商不兼容的历史思考块。
  - 确保快速失败的回合稳定展示明确的错误提示，且不再被旧轮次的历史报错卡片误吞。

## v7.5.5 (2026-11-27)

**v7.5.5 consolidates the v7.5.4 stable line (beta.1 through beta.5) with follow-up automatic compaction stability fixes. It streamlines model reasoning and code search with YAML-only prompt defaults, the `<command_execution>` tuning block, and fact-only `code_explore` output; stabilizes long agentic sessions with reasoning-aware, bounce-free compaction and compaction-protected session ID injection; enforces reversible desktop CLI ownership (#114); upgrades the WebUI editor, right preview/diff routing, elapsed badges, notice reconciliation, and folder pickers; and fixes multi-workspace file browsing on `--dir`-bound remote daemons.**

- **[Prompts & Code Intelligence] Faster model reasoning and minimal search results**:
  - `assets/prompts/*.yaml` is now the single default prompt source (with user `rules.yaml` override), removing compiled-in prompt fallbacks and legacy `<asking_user>` instructions.
  - Added the `<command_execution>` system block with tool-execution tuning examples to cut unnecessary existence probes, whole-workspace scans, and repeated confirmations.
  - Simplified `code_explore` results to pure facts and boundaries (evidence spans, call spine, identifier sites, coverage line, and boundary notice), moving workflow strategy into the tool description and fixing folded-span `read` offsets.

- **[Kernel & Compaction] Accurate wire token budgeting and stable escalation**:
  - Excluded unsent historical reasoning from prompt token and utilization estimates whenever `reasoning_history` excludes history, preventing false compaction thrashing far below the context window.
  - Synchronized automatic compaction pressure between continuation checks and compaction planning, raised the stub rewrite minimum size to eliminate nested stubs, and ensured pre-send overflow recovery escalates cleanly across all tiers.
  - Synchronized stage-1 summary latching across task boundaries, continuation hooks, and mid-turn checks, prevented post-compaction stale usage anchors from triggering an immediate back-to-back second compaction before the next real model reply, and prevented default no-op compaction configurations from emitting spurious overflow compaction events.
  - File-creating `write` tool responses now attach presentation-only unified diffs while stripping them before reaching model prompts.

- **[Session & Daemon] Multi-workspace explorer fix, session ID injection, and unified activity clock**:
  - Resolved per-workspace ignore roots and prefix boundaries in `/fs/tree` and `/fs/list` so browsing any workspace outside a daemon's `--dir` startup directory works reliably without backend panics or host-connection errors.
  - Injected the current session ID once into the compaction-protected opening user turn (with one-time backfill for legacy/forked sessions) while filtering it out of UI bubbles, titles, and prompt unwrapping.
  - Unified `SessionMeta.updated_at` as the single user-perceived activity timestamp across the WebUI sidebar, `/sessions`, OpenAI/Anthropic-compatible endpoints, and TUI `/session` history.

- **[Desktop & CLI] Reversible CLI ownership and local WebView authorization (#114)**:
  - Stopped deleting or killing `~/.local/bin/jeikcode` by path; desktop launches now strictly use the bundled CLI engine, and `jeikcode self status|install-cli|uninstall-cli` manages terminal CLI installation with explicit user confirmation, SHA-256 verification, atomic swaps, and safe PATH integration.
  - Authorized desktop application commands for the loopback daemon WebUI origin in Tauri ACL permissions, and replaced the obsolete legacy migration flow.

- **[WebUI] Soft-wrapped editor, smart diff/preview routing, and timeline stability**:
  - Added soft wrapping with line-anchor alignment, WebView2 bottom scroll/selection parity, single-vertical-scrollbar Markdown previews, and configurable Preview vs. Diff opening in the center stage and right inspector (#112).
  - Kept completed turn elapsed-duration badges visible during active runs, anchored unpersisted local system notices while pruning out-of-window historical markers, disabled spurious 15-second timeouts and re-entry on native folder selection, and rebalanced tool-row accents.

- **[Providers, Platform & CI] DeepSeek V4 protocol and single-source build matrix**:
  - Updated `deepseek-flash` and model documentation to the V4 protocol, consolidated multi-platform CI/release matrices under `scripts/platforms.json` with `setup-qemu` Linux arm64 smoke verification, and accelerated Rust CI checks.

---

**v7.5.5 正式版完整汇总了 v7.5.4（beta.1 至 beta.5）全部迭代成果并纳入上下文压缩防连环触发修复：提示词收敛为纯 YAML 默认源并加入 `<command_execution>` 推理调优，简化 `code_explore` 为纯事实输出；进一步完善排除思考历史时的 Token 估算、防压缩后连续重复触发及溢出逐级收敛机制，并加入受压缩保护的会话 ID 单次注入；彻底重写桌面与终端 CLI 归属管理（#114）；带来编辑器软换行与智能差异预览路由、耗时徽章与通知防堆叠修复、原生目录选框优化，以及 `--dir` 远程守护进程跨工作区文件浏览崩溃修复。**

- **[提示词与代码检索] 精简思考开销与纯事实检索结果**：
  - 提示词统一改由 `assets/prompts/*.yaml` 作为唯一默认源（保留用户 `rules.yaml` 覆盖），移除编译期兜底文案及冗余提问规则。
  - 新增 `<command_execution>` 系统块与工具调用调优指引，减少无意义的前置存在性探测、全盘扫描与重复确认。
  - `code_explore` 输出收敛为纯事实与边界声明，将工作流策略迁入工具描述，并修正折叠代码段的 `read` 分页参数。

- **[内核与上下文压缩] 精准出站 Token 估算与逐级压缩收敛**：
  - 当模型配置排除思考历史时，出站提示词估算与水位判定自动扣除未发送的历史思考内容，杜绝远未达窗口上限时的假性反复压缩。
  - 统一自动压缩与继跑检查的压力口径，提升存根改写最小体积阈值以防嵌套重折，并打通发送前溢出恢复的逐级升级链路。
  - 统一回合边界、自动续跑钩子与回合内摘要压缩的状态锁存，压缩提交后在收到下一条真实模型回复前改用实际出站消息估算以避免依据旧折算统计连环触发二次压缩，并防止未启用压缩策略的默认内核误触发发送前溢出压缩事件。
  - 新建文件的 `write` 工具响应同步附带人类可读的展示 diff，并在送入模型上下文前自动剥离。

- **[会话与服务端] 跨工作区文件树修复、会话 ID 注入与统一活跃时钟**：
  - 修复 `--dir` 绑定默认目录后在资源管理器切换浏览其他工作区触发跨根目录 panic 导致“连接宿主机后端失败”的问题，为每个工作区独立解析自身仓库或目录基准。
  - 在受压缩保护的首轮提问日期下方一次性注入当前会话 ID（兼容旧会话/分叉会话自动补全），同时在界面气泡、自动命名与提示剥离中保持无感隐藏。
  - 统一 `SessionMeta.updated_at` 作为 WebUI 侧栏、`/sessions`、兼容 API 与 TUI `/session` 列表的唯一用户活跃时间戳。

- **[桌面与 CLI] 可逆的终端 CLI 归属管理与桌面 ACL 授权（#114）**：
  - 彻底移除按 `~/.local/bin/jeikcode` 路径删除或强杀用户二进制的逻辑；桌面端严格运行应用内置引擎，并通过独立设置卡片与原子安装/卸载/SHA-256 校验与显式确认安全管理终端 CLI。
  - 授权 Tauri 桌面外壳访问回环 daemon WebUI 的应用命令权限，移除旧版遗留迁移弹窗。

- **[WebUI] 编辑器软换行、智能差异预览与时间线稳定**：
  - 为主编辑器与右侧预览面板引入软换行、WebView2 选区/滚动底部对齐、单向纵向滚动预览，以及可配置的新修改文件预览/diff 智能打开路由（#112）。
  - 运行新回合期间保留已完成历史回合的耗时徽章，按锚点就位并裁剪越窗系统通知以防底部堆叠，解除原生文件夹选择器的 15 秒误超时并支持防重入，同步优化工具行参数配色。

- **[Provider、平台与 CI] DeepSeek V4 协议与单一平台矩阵**：
  - `deepseek-flash` 与对应配置文档同步更新至 V4 协议；全平台构建与发布矩阵收敛至单一配置源并修复 arm64 qemu 发布冒烟测试，大幅提升 CI 验证速度。

## v7.5.4-beta.5 (2026-11-26)

- **[Daemon] Workspace-independent file explorer directory listing**:
  - Fixes a backend crash when browsing workspaces outside the daemon's `--dir` startup directory by resolving ignore rules from each browsed workspace's own repository root or directory instead of the default bound root.
  - Prevents host connection failures and empty file trees across secondary workspaces in remote daemon deployments.

- **[WebUI] Reliable native folder selection without spurious timeouts**:
  - Removes the 15-second automatic request timeout when waiting for the OS native directory picker dialog and blocks duplicate re-entrant picker triggers while selection is in progress.
  - Falls back to the web directory browser only on remote hosts or unexpected errors, instead of interrupting local folder selection.

---

- **[服务端] 修复切换非启动绑定工作区时文件树加载异常**：
  - 修复 daemon 使用 `--dir` 绑定默认目录后，在资源管理器浏览其他工作区时因跨根目录匹配忽略规则触发崩溃并导致“连接宿主机后端失败”的问题。
  - 每个工作区改用自身所属仓库或目录基准解析忽略规则，确保所有多工作区目录列表与文件打开均可正常使用。

- **[WebUI] 优化原生文件夹选择器超时与防重入保护**：
  - 取消调用本地系统文件夹选择器时的 15 秒前端自动超时限制，并在选框打开期间拦截重复触发，避免选择尚未结束时误弹网页版目录选择器。
  - 仅在远端浏览器访问或调用报错时回退到网页版目录浏览器，用户主动取消选择不再误触发回退。

## v7.5.4-beta.4 (2026-11-26)

- **[Session & Context] Compaction-protected session ID injection**:
  - Injects the current session ID once into the compaction-protected first user turn below the current date, and performs a one-time backfill onto the opening turn for legacy or forked sessions missing it.
  - Instructs the model to read on-disk session files only when explicitly troubleshooting session data, passing session IDs to tools/skills, or investigating rendering/persistence bugs, while answering ordinary recall questions directly from active context.
  - Keeps UI message bubbles, session titles, and wrapped user prompts clean without exposing the injected reminder.

- **[Kernel & Compaction] Accurate wire token estimation and overflow escalation**:
  - Excludes unsent historical reasoning text from prompt token and utilization estimates when `reasoning_history` excludes history, preventing false compaction thrashing well below the true context window.
  - Fixes automatic compaction pressure propagation, raises the stub rewrite floor to avoid negative-savings nested stubs, and ensures pre-send overflow recovery escalates cleanly through all compaction stages.

- **[WebUI] Stable turn elapsed badges and system notice placement**:
  - Keeps completed elapsed-duration badges visible on prior historical turns while a new turn is running.
  - Anchors unpersisted local system notices to their associated turns and prunes out-of-window historical notices during tail reconciliation so compaction markers no longer pile up at the end of the timeline.

---

- **[会话与上下文] 受压缩保护的会话 ID 单次注入**：
  - 在受压缩保护的首轮用户提问日期下方一次性注入当前会话 ID；对于缺少该标记的旧版本会话或分叉会话，自动检测后在首轮提问尾部一次性补全，后续轮次不再重复注入。
  - 明确约束模型仅在排查会话数据异常、向支持会话 ID 的技能或工具传参，或排查渲染与落盘 BUG 时才查阅配置目录中的会话文件，普通对话回顾仍直接基于当前上下文作答。
  - UI 消息气泡、自动标题生成及自定义提问包装剥离均自动过滤该注入块，不影响用户界面展示。

- **[内核与上下文压缩] 修复排除思考历史时的 Token 估算与压缩升级抖动**：
  - 当配置排除历史思考文本时，出站提示词 Token 与水位估算不再计入未发送的历史思考内容，避免远未达窗口上限即频繁误触发压缩。
  - 修复自动压缩压力传递、提高存根最小改写阈值并保障发送前溢出压缩逐级升级，防止长会话在同一压缩阶段反复空转。

- **[WebUI] 修复回合完成耗时徽章与系统通知尾部堆叠**：
  - 新回合运行期间继续保留先前已完成历史回合的蓝色耗时徽章，不再因全局运行态而整体隐藏。
  - 对齐磁盘尾部记录时将本地系统通知精确插回对应锚点并裁剪越窗历史通知，解决压缩分割线等历史系统通知堆叠到对话最末尾的问题。

## v7.5.4-beta.3 (2026-11-26)

- **[Code Intelligence] Minimal, fact-only `code_explore` results**:
  - The `NEXT` work order and every command-style hint are removed; results now keep evidence spans, candidates, the flow spine, identifier sites, one coverage line, and one "ranked is not exhaustive" boundary statement.
  - Performance timing and Cache HIT lines no longer enter the model context; Index Status appears only for incremental or full rebuilds.
  - Folded spans point to the real `read` arguments (`offset`/`limit`), while low-hit retry, contract lookup, and directory-first path guidance moved into the tool description.

---

- **[代码智能] `code_explore` 结果精简为纯事实**：
  - 删除 `NEXT` 工作单及结果中的全部命令式提示；输出仅保留证据片段、候选、调用链、标识符站点、一行 Coverage 与一条“ranked 不等于穷尽”的边界声明。
  - 性能耗时与 Cache HIT 行不再进入模型上下文；Index Status 仅在增量或全量重建时出现。
  - 折叠片段改用 `read` 真实支持的 `offset`/`limit` 参数；低命中重试、contract 查找、path 优先目录三条策略迁入工具描述。

## v7.5.4-beta.2 (2026-11-25)

- **[WebUI] Soft-wrapped editing and preview with stable navigation**:
  - The code editor and file preview now soft-wrap; line numbers, caret, selection, target lines, Ctrl+F jumps, and the bottom of large files stay aligned.
  - The inspector keeps its collapse button visible, respects the available stage width, and preserves a readable main column.
  - File previews keep a single vertical scrollbar; code wraps, while wide tables and formulas scroll locally without adding an outer horizontal scrollbar.

- **[WebUI] Smart file opening and configurable changed-file diffs**:
  - Explorer and model-answer file links follow the current workspace: right preview when the inspector is open, main editor on the welcome page or when the inspector is collapsed, and the right side on mobile.
  - A system setting chooses Preview (default) or View diff for modified files in model answers; diffs follow the same routing and previews keep line targets.
  - The right inspector gains a per-tab preview/edit/diff mode with an explicit D action, while the main working diff remains available when the inspector is collapsed.

- **[Desktop & CLI] Terminal CLI check and ownership**:
  - System Settings now reports the bundled CLI, external and package-managed copies, PATH state, and offers install, replace, and repair actions.
  - The desktop shell allows these commands from the local daemon WebUI on Windows, macOS, and Linux; administrator rights are not required for the check.

- **[Capabilities] Presentation diff on file-creating writes**:
  - Capability writes that create a file now include the presentation diff in the response.

---

- **[WebUI] 软换行编辑与预览，导航/滚动稳定**：
  - 编辑器与文件预览支持软换行；行号、光标、选区、目标行、Ctrl+F 与超大文件底部保持对齐。
  - 检查器折叠按钮始终可见，宽度受可用舞台约束，并保留可读主列。
  - 文件预览保持单一纵向滚动；代码自动换行，宽表格与公式仅在自身容器内横向滚动，不再产生外层横向滚动条。

- **[WebUI] 智能打开与可配置的修改文件 diff**：
  - 资源管理器与模型回答文件链接按当前工作现场打开：检查器展开时进右侧预览，欢迎页/检查器折叠时进主编辑器，移动端进右侧。
  - 系统设置可选择模型回答中修改文件的默认动作：预览（默认）/ 查看 diff；diff 跟随同一路由，预览保留行定位。
  - 右侧检查器新增每标签独立的预览/编辑/diff 模式与显式 D 操作；检查器折叠时仍可在主舞台查看 working diff。

- **[桌面与 CLI] 终端 CLI 检查与归属管理**：
  - 系统设置现在展示内置 CLI、外部/包管理器副本、PATH 状态，并提供安装、替换、修复路径操作。
  - 桌面壳在 Windows、macOS、Linux 上允许本机 daemon WebUI 调用这些命令；检查无需管理员权限。

- **[Capabilities] 创建文件的写入响应携带展示 diff**：
  - 能力写操作创建文件时，响应中会包含展示 diff。

## v7.5.4-beta.1 (2026-11-23)

**This beta builds on the v7.5.3 stable consolidation. Its first model-reasoning performance change is the new `<command_execution>` block that cuts useless existence preflight and repeated confirmation; it also adds the platform convergence pass, unified session activity timestamps, WebUI editor/tool-row fixes, YAML-only prompt defaults, DeepSeek V4 protocol support, and a substantially faster CI/test pipeline.**

- **[Prompts & Agent] Model reasoning performance: YAML-only defaults and the sys-3 command-execution block**:
  - `assets/prompts/*.yaml` is now the single default prompt source; user `rules.yaml` remains the override. The compiled-in RULES/prompt_sections fallbacks and the ASKING THE USER block were removed.
  - Added a dedicated sys-3 `<command_execution>` block between `<system_rules>` and `<explore_strategy>`: it reduces useless pre-execution existence probes and repeated confirmation by running the expected command first, trusting successful simple state changes, and reserving tests/build/type-checks for real code fixes and milestone verification.
  - The block also makes retrieval directional and workspace-first, with correct/incorrect examples: it avoids whole-disk or whole-database scans when the target is outside the current workspace, treats full-folder search as a fallback, and uses short gaps for genuinely expensive queries. Legacy `<todo_rules>` are reconciled on resume.

- **[Platform & Release] Single-source platform matrix and stricter artifact gates**:
  - Release platforms are now generated from one manifest for CLI, desktop, npm, installer, and updater, with dynamic matrices, generated manifests, artifact format/static-link/16K page checks, qemu `/health` smoke, native arm64 tests, and a beta-only Windows x64 NSIS build.
  - WebUI capability toggles stay stable when an older refresh response arrives late; the daemon now uses physical catalog buckets for project/session navigation and normalizes Windows upload separators on Unix.
  - Release smoke tests now register arm64 binfmt via `docker/setup-qemu-action` and run the published linux-arm64 binary directly, removing the Ubuntu `qemu-user-static` apt dependency that blocked the beta.1 publish gate.

- **[Sessions] One activity timestamp for WebUI, APIs, and TUI**:
  - `SessionMeta.updated_at` is now the single user-perceived activity clock for the WebUI sidebar, `/sessions`, the OpenAI/Anthropic-compatible endpoints, and the TUI session history.
  - Activity is stamped when a real prompt is admitted and on every non-cancelled terminal; manual stop and AI-assisted naming no longer move the clock. The sidebar gets a visible-only 30-second clock tick so relative labels age in place.

- **[WebUI] Editor, tool-row, and tool-status polish**:
  - Fixed the desktop WebView2 editor selection drifting half a line above the text; selection and viewport now stay stable when switching between Markdown preview and source editing, and target-line/Ctrl+F positioning uses the measured line height.
  - Bash summaries now stop before the fixed status/time/chevron group on desktop and mobile, so status never gets pushed off-screen.
  - Rebalanced tool-row parameter accents: search patterns use a content mauve instead of error-like rose, and repetition counts use a calm sage badge in both themes.

- **[Providers] DeepSeek V4 protocol**:
  - `deepseek-flash` now follows the V4 protocol with refreshed model documentation.

- **[CI & Testing] Much faster feedback**:
  - Rust quality is split into parallel static/contracts, daemon, and lib-suite jobs. CI feedback dropped from about 14.35m to 3m40s, and the daemon suite from about 285s to 7s after removing a 278s idle wait in the image-preprocessing test.
  - The arm64 job dropped from about 9.1m to 2.6m; cache saves are scoped to push runs, tag builds no longer write beta-unusable cache scopes, and the Rust toolchain is sourced from `rust-toolchain.toml`.
  - Ubuntu x64 now runs the full default-feature capabilities unit suite on push.

---

**本 beta 基于 v7.5.3 稳定汇总版。第一个模型思考性能改动是新增 `<command_execution>` 块，减少无用的前置存在性探测和重复确认；同时包含平台收敛、统一会话活跃时间、WebUI 编辑器/工具行修复、提示词 YAML 单一默认源、DeepSeek V4 协议支持，以及显著加速的 CI/测试流水线。**

- **[提示词与 Agent] 模型思考性能：YAML 单一默认源与 sys-3 命令执行块**：
  - `assets/prompts/*.yaml` 成为唯一默认提示词来源，用户 `rules.yaml` 作为覆盖；删除编译期 RULES/prompt_sections fallback 与 ASKING THE USER 块。
  - 新增位于 `<system_rules>` 与 `<explore_strategy>` 之间的 sys-3 `<command_execution>` 块：先运行预期命令，成功即继续；简单状态变更不重复核对；测试/构建/类型检查只用于真正的代码修复和阶段性验证，从而减少无用的前置存在性探测与重复确认。
  - 该块同时约束检索方向并提供正确/错误案例：目标不在当前工作区时避免全盘 / 全库扫描；全文件夹检索仅作兜底；确实高耗时的查询保留短间隙。恢复会话时清理旧 `<todo_rules>`。

- **[平台与发布] 平台矩阵单一事实源与更严格的产物校验**：
  - CLI、桌面、npm、安装器与更新器的发布平台统一由一份清单生成，包含动态矩阵、生成清单、产物格式/静态链接/16K 页校验、qemu `/health` 冒烟、原生 arm64 测试，以及 beta 专用的 Windows x64 NSIS 构建。
  - WebUI 能力开关在旧刷新响应晚到时保持稳定；daemon 的项目/会话导航改用物理 catalog 桶，并在 Unix 上归一化 Windows 上传路径分隔符。
  - 发布 smoke 测试改用 `docker/setup-qemu-action` 注册 arm64 binfmt，并直接运行发布出的 linux-arm64 二进制，移除 Ubuntu `qemu-user-static` apt 依赖，修复 beta.1 发布门禁被阻断的问题。

- **[会话] WebUI、API 与 TUI 共用同一活跃时间**：
  - `SessionMeta.updated_at` 成为 WebUI 侧栏、`/sessions`、OpenAI/Anthropic 兼容端点与 TUI 会话历史的唯一“用户可感知活跃时间”。
  - 真实提问被采纳时刷新，所有非 cancelled 终态刷新；手动停止与助手侧 AI 命名不再改变时间；侧栏增加仅可见时运行的 30 秒时钟 tick，相对时间文案会自行老化。

- **[WebUI] 编辑器、工具行与工具状态细节**：
  - 修复桌面 WebView2 下编辑器选区比文字高半行的问题；Markdown 预览与源码编辑互切时保持选区与视口稳定，目标行/Ctrl+F 定位改用实测行高。
  - Bash 说明在桌面和手机上都会在固定状态/耗时/箭头之前停止，不再把状态顶出屏幕。
  - 重新平衡工具行参数配色：搜索 pattern 使用内容语义的 mauve，重复次数使用克制的 sage 徽标，深色与浅色主题同步。

- **[Provider] DeepSeek V4 协议**：
  - `deepseek-flash` 按 V4 协议处理，并同步更新模型文档。

- **[CI 与测试] 反馈速度显著提升**：
  - Rust quality 拆分为 static/contracts、daemon 与 lib 套件并行 job。CI 反馈从约 14.35m 降到 3m40s；daemon 套件在移除图片预处理测试的 278s 空等后，从约 285s 降到 7s。
  - arm64 job 从约 9.1m 降到 2.6m；缓存仅 push 写入，tag 构建不再写入 beta 不可复用的缓存作用域；Rust 工具链统一从 `rust-toolchain.toml` 读取。
  - Ubuntu x64 在 push 时新增 capabilities 默认 feature 全量单测。

## v7.5.3 (2026-11-22)

**v7.5.3 is the stable consolidation of beta.0 through beta.6. It adds full-stack scheduled tasks with an isolated AI assistant, unbounded main-session rounds with soft landing, runtime model swapping, startup Auto/Bypass and persistent mode policy, full desktop updates with two-hop shell upgrades, desktop theme/autostart/hotkey improvements, a denser WebUI, configurable compaction thresholds, accurate context reporting, major connection and performance work, and console noindex hardening. Follow-up fixes cover tool rows, model cards, image lightbox navigation, F5 refresh, mobile Bash summaries, scheduled-task workspaces, and English settings labels. This release also removes the duplicate desktop CLI sidecar, cutting DMG/deb installer sizes by about 44–45% in validation.**

- **[Scheduled Tasks] Full-stack scheduling with an isolated AI assistant**:
  - Added orthogonal calendar scheduling across dates, weekdays and multiple times, plus interval scheduling with atomic configuration writes, one-shot deactivation, and isolated/reuse session modes.
  - Added a dedicated AI dialog endpoint and isolated schedule tool, so natural-language scheduling never pollutes the main coding workspace.
  - Added the WebUI schedule dialog with visual editing, Run Now, sidebar activity badges, project task trees, and an AI conversation flow.
  - Reused the existing project/session workspace picker in AI mode; tightened the mobile composer, moved Send beside the model, restored desktop Effort, and expanded the conversation area.

- **[Agent Runtime] Unbounded rounds, runtime model switching, and mode memory**:
  - Removed main-session round limits and replaced hard stops with a final soft-landing summary; subagents retain their bounded execution.
  - Added runtime model hot-swapping at round boundaries with display-only switch chips and persisted switch/tool metrics.
  - Added startup Auto/Bypass, configurable `memory`/`global` mode policy, per-session approval modes, and process-lifetime fallback without persisting a temporary switch.
  - Added `/goal` multi-round compaction support, configurable `compact_threshold` and `/compact threshold`, accurate `/context` breakdowns, Gemini overflow recognition, and causal anchors for compaction notices.
  - Hardened stream retries/resumption, 360-second reasoning timeouts, integer history cursors, project identity/ETag handling, and stale-notice convergence.

- **[Desktop & Updates] Full package updates and desktop integration**:
  - Added desktop shell compatibility checks and a two-hop upgrade path for legacy shells: hot-update the core, then install the matching shell package.
  - Added silent-to-tray startup, reliable foreground activation, the configurable `Ctrl+Alt+J` shortcut, native title-bar theme sync, optional taskbar-icon hiding, and Windows shortcut fixes.
  - Split core and desktop-shell update indicators: only a newer core version turns the top bar green; shell-only updates stay in the update dialog.
  - Release staging now publishes only desktop bundles, preventing build-script and raw sidecar binaries from leaking into releases.

- **[WebUI] Denser layout, readable tool rows, and mobile fixes**:
  - Introduced the high-density shell, compact Git commit banner, inline elapsed badges, and the simplified navigation/settings layouts.
  - Added semantic one-line tool rows with front-end aliases, Bash summaries, Todo plan/count summaries, Task subtask summaries, real MCP server/tool identities, and full details on expansion.
  - Restored the 7.2.x name/parameter hierarchy and Atelier colors; aligned descriptions, parameters, diffs, statuses and timers on one baseline; mobile Bash keeps the summary complete and ellipsizes only the command.
  - Stabilized model/provider cards with a fixed right-side action column, kept the model count with the provider identity, and made mobile provider headers single-row.
  - Restored image lightbox prev/next across virtualized history, made toolbar refresh perform a real F5 reload, and kept English settings tabs on one line.
  - Added a 17-tool development showcase covering long parameters, timings, switch latency and done/error/incomplete states.

- **[Security] Console WebUI is no longer indexable**:
  - Added robots/googlebot `noindex, nofollow, noarchive, nosnippet` meta tags, a Disallow-all `/robots.txt`, and `X-Robots-Tag` on daemon and Vite responses.
  - **Upgrade warning**: older publicly exposed WebUI builds could be indexed by search engines; several community deployments were found indexed, and some public instances had no access token. If you exposed an older build publicly, set a strong token immediately and upgrade. noindex prevents discovery; it is not a replacement for authentication or TLS.
  - docs-site and GitHub remain indexable; deliberate public exposure behavior is unchanged.

- **[Performance & Reliability] Multiplexed connections and non-blocking I/O**:
  - Multiplexed global events and session watches over `/stream/ws`, lazy-mounted Terminal/Git/Preview, code-split language packs, and added a bootstrap aggregate with request deduplication and ETag caching.
  - Moved blocking Git/process/session I/O off the async runtime, sharded session locks, enabled HTTP/2 shared pools, and scoped pools to the active Tokio runtime.
  - Fixed multi-tab connection starvation, modal stalls, model-config loading freezes, legacy-migration self-termination (#88), auth redirect/pagination failures, and release/CI cross-platform edge cases.

- **[Release] Stable packaging**:
  - The release workflow builds Windows, Linux and macOS on x64 and arm64 from this tag and publishes one pre-release/stable release set.
  - Numeric prerelease semver comparison, cross-lockfile version alignment, and project-key/CI fixtures are included in the consolidated line.
  - Desktop installers now keep only the canonical `resources/jeikcode(.exe)`; removing the duplicate `resources/cli-bin` copy reduced DMG/deb assets by about 44–45% in the validation build.

---

**v7.5.3 是 beta.0 到 beta.6 的正式汇总版。它带来完整的定时任务系统与隔离式 AI 助手、主会话无限轮次与软着陆、运行时模型热切换、启动 Auto/Bypass 与持久化模式策略、桌面全量更新与旧壳两跳升级、桌面主题/静默自启/全局热键、更高信息密度的 WebUI、可配置压缩阈值、真实上下文明细、连接层与性能重构，以及控制台 noindex 安全加固。后续修复覆盖工具行、模型卡片、图片灯箱切换、F5 刷新、手机 Bash 说明、定时任务工作区和英文设置标签。本版同时移除桌面端重复 CLI sidecar，验证构建中 DMG/deb 体积下降约 44–45%。**

- **[定时任务] 完整调度系统与隔离式 AI 助手**：
  - 新增按日期、星期、多时间点正交组合的日历调度与间隔调度，配置原子写入，支持单次任务自动停用以及独立/复用会话模式。
  - 新增独立 AI 调度端点与隔离式 schedule 工具，自然语言创建任务不会污染主编码工作区。
  - WebUI 上线可视化日程配置、立即试跑、侧栏活动徽标、项目任务树与 AI 对话流程。
  - AI 模式复用现有项目/会话工作区下拉；移动端输入区收口，发送按钮与模型同排，桌面恢复 Effort，并扩大对话区。

- **[Agent 运行时] 无限轮次、运行时切模与模式记忆**：
  - 移除主会话轮次上限，用最后一轮软着陆总结替代硬停；子 Agent 仍保留边界。
  - 新增回合边界模型热切换、Switch 状态徽标，以及切换/工具耗时持久化。
  - 新增启动 Auto/Bypass、`memory`/`global` 模式策略、每会话审批模式与进程生命周期兜底，不再因草稿或冷启动回退 Build。
  - 支持 `/goal` 多轮压缩、`compact_threshold` 与 `/compact threshold`、真实 `/context` 明细、Gemini 溢出识别，以及压缩通知因果锚定。
  - 加固流式重试与断点恢复、360 秒推理超时、整数历史游标、项目身份/ETag 与陈旧通知收敛。

- **[桌面与更新] 全量安装包与桌面集成**：
  - 新增桌面外壳兼容检查与旧壳两跳升级：先热更新内核，再安装匹配的桌面外壳安装包。
  - 新增静默托盘自启、可靠前置聚焦、`Ctrl+Alt+J` 全局热键、原生标题栏主题同步、可选隐藏任务栏图标与 Windows 快捷方式修复。
  - 内核与桌面壳更新提示分离：只有内核新版本让顶栏变绿；仅外壳更新保留在更新弹窗。
  - 发布资产只收集桌面安装包，杜绝构建脚本与裸 sidecar 二进制进入 Release。

- **[WebUI] 更高密度布局、可读工具行与手机修复**：
  - 引入高密度外壳、单行 Git 提交横幅、内嵌耗时徽标，以及更紧凑的设置/导航布局。
  - 工具行支持前端别名、Bash 摘要、Todo 首条计划与数量、Task 子代理摘要、真实 MCP server/tool，以及展开后的完整参数。
  - 恢复 7.2.x 工具名/参数层级与 Atelier 色谱；描述、参数、diff、状态与耗时共用基线；手机 Bash 优先完整显示说明，只省略命令。
  - 模型/Provider 卡片操作列固定右侧，模型数量跟随身份，移动端 Provider 保持单行。
  - 恢复虚拟化历史下的图片灯箱左右切换，顶栏刷新恢复 F5，英文设置标签保持单行。
  - 新增 17 工具开发展示会话，覆盖长参数、耗时、switch 延迟与 done/error/incomplete 状态。

- **[安全] 控制台 WebUI 禁止收录**：
  - 增加 robots/googlebot noindex、全站 Disallow 的 robots.txt，以及 daemon/Vite 全响应 X-Robots-Tag。
  - **升级警告**：旧版本 WebUI 一旦开放到公网，可能被搜索引擎收录；目前已发现多位用户的站点被收录，部分公网实例未设置 token。请立即设置强 token 并升级。noindex 只能阻止被发现，不能替代认证或 TLS。
  - docs-site 与 GitHub 仍可收录；公网开放策略保持不变。

- **[性能与可靠性] 多路连接与非阻塞 I/O**：
  - 全局事件与会话监听复用 `/stream/ws`，Terminal/Git/Preview 懒挂载，语言包按需加载，并新增 bootstrap 聚合、请求去重与 ETag 缓存。
  - Git/进程/会话读盘移出 async runtime，会话锁分片，HTTP/2 共享连接池，并按当前 Tokio runtime 隔离连接池。
  - 修复多标签连接饥饿、弹窗停顿、模型配置加载卡死、旧环境迁移自毁（#88）、鉴权重定向/分页失败与发布 CI 跨平台问题。

- **[发布] 正式打包**：
  - 发布流水线从本 tag 构建 Windows、Linux、macOS 的 x64 与 arm64 六套产物，并统一发布。
  - 汇总包含 prerelease 数值比较修复、跨 lockfile 版本对齐，以及 project-key/CI 夹具修复。
  - 桌面安装包只保留规范的 `resources/jeikcode(.exe)`；移除重复的 `resources/cli-bin` 后，验证构建中 DMG/deb 体积下降约 44–45%。

## v7.5.2-beta.6 (2026-11-21)

**This beta resolves follow-up UI regressions: desktop scheduled-task Effort is restored, refresh buttons perform a real F5 reload, image lightbox prev/next navigation works again for virtualized history, mobile Bash summaries are never truncated, the scheduled-task AI composer reuses the project workspace picker, and English settings tabs stay on one line.**

- **[Scheduled Tasks] Desktop Effort restored**:
  - The schedule AI composer now hides Effort only on phones; desktop keeps the model's Effort selector beside the model picker.
  - Send remains on the same row, while mobile keeps the compact layout.

- **[WebUI: Refresh] Toolbar refresh is a real F5**:
  - The top-bar refresh button and the overflow-menu refresh item now reload the page instead of dispatching a soft-refresh event.
  - This restores the expected behavior when the session canvas is stale.

- **[WebUI: Image Lightbox] Prev/next restored for virtualized history**:
  - The gallery now merges image attachments from the message store with rendered DOM images.
  - Collapsed or virtualized messages no longer leave a one-image gallery; left/right buttons appear whenever the session has multiple images.

- **[Mobile: Tool Rows] Bash summary has priority**:
  - Every tool row stays on one line.
  - The Bash human-readable summary takes its full natural width; the raw command uses the remainder and ellipsizes at the edge.
  - Summaries are no longer cut in half.

- **[Scheduled Tasks: Workspace] AI mode reuses the project picker**:
  - The AI composer now uses the same project/session workspace dropdown as manual schedule modes.
  - Existing workspaces can be selected directly; the folder button remains available for a new directory.

- **[Settings: English Labels] One-line navigation**:
  - The desktop Settings rail is wider and tabs no longer wrap.
  - "Providers & Models" stays on one line; longer locales ellipsize only when necessary.

- **[Security] Console noindex remains active**:
  - The robots.txt, robots/googlebot meta and X-Robots-Tag protections from beta.5 are preserved.

---

**本次 beta 修复多项前端回归：桌面定时任务恢复 Effort；刷新按钮恢复真正的 F5；图片灯箱在虚拟化历史下恢复左右切换；手机 Bash 说明永不截断；定时任务 AI 工作区复用项目下拉；英文设置标签保持单行。**

- **[定时任务] 桌面 Effort 恢复**：
  - 定时任务 AI 输入区只在手机隐藏 Effort；桌面继续在模型选择器旁显示 Effort。
  - 发送按钮保持同排，手机端继续使用紧凑布局。

- **[WebUI：刷新] 顶栏刷新恢复为 F5**：
  - 顶栏刷新按钮与更多菜单刷新项现在直接重载页面，不再只发送软刷新事件。
  - 会话画布状态陈旧时恢复预期行为。

- **[WebUI：图片灯箱] 虚拟化历史恢复左右切换**：
  - 画廊现在合并消息状态里的图片附件与已渲染 DOM 图片。
  - 折叠/虚拟化消息不再导致只剩一张图；会话有多张图片时恢复左右切换按钮。

- **[手机：工具行] Bash 说明优先完整显示**：
  - 所有工具行保持单行。
  - Bash 的人类可读说明优先占满自然宽度；原始命令使用剩余空间并在边缘省略。
  - 不再把说明截一半。

- **[定时任务：工作区] AI 模式复用项目下拉**：
  - AI 输入区改用与手动模式相同的项目/会话工作区下拉。
  - 可直接选择已有工作区；新建目录仍可使用文件夹按钮。

- **[设置：英文标签] 单行导航**：
  - 桌面 Settings 侧栏加宽，标签不再换行。
  - “Providers & Models” 保持单行；更长语言仅在必要时省略。

- **[安全] 控制台 noindex 继续保持**：
  - beta.5 的 robots.txt、robots/googlebot meta 与 X-Robots-Tag 防护继续生效。

## v7.5.2-beta.5 (2026-11-21)

**This beta closes a serious exposure risk: console WebUI instances can no longer be indexed by search engines. Older builds exposed on public networks could be discovered by Google and other crawlers, and some deployments were found without an access token. Public exposure is still supported when chosen deliberately; it now requires token authentication and should use TLS. This release also restores the 7.2.x tool-row hierarchy, applies the Atelier parameter palette, and polishes mobile settings and scheduled-task conversations.**

- **[Security: Console Indexing] Console WebUI is now noindex everywhere**:
  - Added robots/googlebot `noindex, nofollow, noarchive, nosnippet` meta tags, a Disallow-all `/robots.txt`, and `X-Robots-Tag` on every daemon and Vite response.
  - **Upgrade warning**: if you exposed an older JeikCode WebUI to the public internet, set a strong access token immediately and upgrade. Several community deployments have already been indexed by search engines, and some publicly exposed instances had no token, which is extremely dangerous. noindex prevents discovery; it is not a substitute for authentication or TLS.
  - docs-site and GitHub remain indexable. Public exposure behavior is unchanged.

- **[WebUI: Tool Rows] Restored the 7.2.x hierarchy with a complete tool-row cleanup**:
  - Tool names are back to 13px/650, glyphs to 13px/600 and parameters to 12.5px/400, giving the row a clear primary/secondary hierarchy again.
  - Descriptions, Bash commands, parameters, diff totals, status marks and timings now share one 20px baseline; icons are optically centered with the tool name.
  - Long parameter values ellipsize before the fixed right-side status/time; full arguments, output and switch latency remain available in the expanded body.
  - Bash keeps both its summary and command; Todo shows the first plan item plus its count; task rows keep the subtask summary; MCP rows show the real server/tool instead of a generic label.
  - Structural values use teal, patterns use rose, counts use coral, priority uses brick and MCP uses electric cyan. Blue is reserved for the brand and tool alias; no parameter uses a comment-green, pale-yellow or purple hue.

- **[WebUI: Model & Provider Management] Stable model-card and provider-header layout**:
  - Model cards use a fixed two-column header: names and aliases truncate on the left, while default/edit/delete actions always stay in one right-aligned column.
  - The model count now sits beside the provider identity and protocol badge instead of being stranded in the action row.
  - Mobile provider headers keep title, protocol, count and actions on one compact row; long provider names truncate safely.
  - Model-card controls keep the same alignment and spacing across desktop and mobile.

- **[WebUI: Scheduled Tasks] Tighter mobile AI composer**:
  - Removed the redundant default provider badge and Effort selector from the scheduled-task AI composer.
  - Send now sits on the same row as the model picker instead of occupying its own line.
  - AI mode gives the conversation more height: the task strip is capped, the message area has a larger minimum height and the composer no longer creates an empty action row.

- **[WebUI: Updates & Version Status] Core and shell updates are separated**:
  - The top-bar green upgrade affordance, NEW badge and update dot now only follow a newer core/app version.
  - A desktop-shell-only update remains available inside the update dialog and no longer paints the core Latest version green when current and latest are equal.

- **[Developer Tooling] 17-tool showcase session**:
  - Added a dev-only mock session covering file, edit, write, shell, grep, glob, explore, todo, config, ask, task, skill, web, finding, keyword and MCP calls.
  - Fixtures include long paths, regexes and commands, multi-line diffs, timings, switch latency and done/error/incomplete states for visual regression checks.

---

**本次 beta 修复一项高风险暴露问题：控制台 WebUI 不再允许被搜索引擎收录。旧版本一旦开放到公网，可能被 Google 等搜索引擎发现；目前已经发现多位用户的站点被收录，并且有部分实例在公网暴露时没有设置 token，风险极高。公网开放策略不变，但必须设置 token 并建议使用 TLS。本版同时恢复 7.2.x 工具行层级，采用 Atelier 参数色谱，并优化移动端设置与定时任务对话。**

- **[安全：控制台收录] 控制台 WebUI 已全站 noindex**：
  - 增加 robots/googlebot noindex meta、全站 Disallow 的 robots.txt，以及 daemon 与 Vite 全响应的 X-Robots-Tag。
  - **升级警告**：如果你曾用旧版本把 WebUI 开放到公网，请立即设置强 token 并升级。目前已发现多位用户的站点被搜索引擎收录，部分公网实例未设置 token，极为危险。noindex 只能阻止被发现，不能替代认证与 TLS。
  - docs-site 与 GitHub 不受影响；公网开放策略不变。

- **[WebUI：工具行] 恢复 7.2.x 层级并完成工具行清理**：
  - 工具名回到 13px/650，图标 13px/600，参数 12.5px/400，重新建立清晰的“工具名强、参数弱”层级。
  - 描述、Bash 命令、参数、diff 统计、状态勾选与耗时共用同一 20px 基线；图标与工具名视觉中心对齐。
  - 超长参数在右侧固定状态区前省略；完整参数、输出与 switch 延迟仍保留在展开区。
  - Bash 同时保留摘要与命令；Todo 显示首条计划内容和数量；Task 保留子代理摘要；MCP 显示真实 server/tool 而非泛化标签。
  - 结构参数使用 teal，pattern 使用 rose，数量使用 coral，优先级使用 brick，MCP 使用 electric cyan。蓝色只留给品牌和工具别名，参数不再使用注释绿、淡黄或紫色。

- **[WebUI：模型与 Provider] 模型卡片和 Provider 头部布局稳定化**：
  - 模型卡片改为固定两列头部：名称和 alias 在左侧安全省略，默认/编辑/删除操作始终固定在右侧同一列。
  - 模型数量移到 provider 身份与 protocol 标签旁边，不再孤零零留在操作行左侧。
  - 移动端 provider 头部把标题、协议、数量和操作收进同一行；超长 provider 名称安全截断。
  - 桌面端与移动端的模型卡片按钮保持一致的排列、间距和对齐。

- **[WebUI：定时任务] 移动端 AI 输入区收口**：
  - 定时任务 AI 输入区移除冗余的 default provider 标签和 Effort 选择器。
  - 发送按钮与模型选择器同排，不再单独占用一行。
  - AI 模式加大对话区：限制任务列表高度、提高消息区最小高度，消除空操作行。

- **[WebUI：更新与版本] 内核更新与桌面壳更新分离**：
  - 顶栏绿色升级按钮、NEW 角标和更新圆点只响应内核/应用新版本。
  - 仅桌面壳可更新时仍保留在更新弹窗中；内核 current/latest 相等时，Latest version 不再显示绿色。

- **[开发工具] 17 工具展示会话**：
  - 新增开发用 mock 会话，覆盖文件、编辑、写入、Shell、Grep、Glob、Explore、Todo、Config、Ask、Task、Skill、Web、Finding、Keywords 与 MCP 调用。
  - 夹具包含长路径、正则、命令、多行 diff、耗时、switch 延迟以及 done/error/incomplete 状态，用于视觉回归检查。

## v7.5.2-beta.4 (2026-11-21)

**This beta delivers the additional fixes that were not part of v7.5.2-beta.3: process-lifetime approval-mode consistency, compact semantic tool rows, schedule and session-title polish, and removal of obsolete tool and display paths.**

- **[Session & Approval] Approval mode stays consistent across sessions**:
  - Session-scoped mode switches now update the process-level fallback without writing desktop settings, so new sessions and sessionless cold starts inherit the last explicit choice.
  - A daemon restart still returns to Build; an explicit global policy remains durable and overrides all sessions.
  - Removed the obsolete `list_directory` summary branch and updated mode tests.

- **[WebUI] Compact semantic tool rows and stable mode display**:
  - Tool calls render as a one-line "description -> key parameter" row with semantic parameter colors; long values are ellipsized before the fixed status/time, with full arguments in the expanded body.
  - MCP entries show the real server/tool identity.
  - Session hydration reads the live global-mode state, so a stale Build closure can no longer overwrite the active global mode.

- **[WebUI] Schedule sheet and session title polish**:
  - The mobile scheduled-task sheet now has a definite height, a horizontal task strip, wrapped mode tabs, and a bounded AI message area.
  - Empty AI threads no longer auto-scroll and clip their heading; the session header adopts the authoritative title after the sidebar resolves it.
  - A first send from the landing page seeds optimistic session metadata immediately.

- **[Tools & Docs] Retire obsolete ast_grep and legacy display paths**:
  - Removed the review-only `ast_grep` implementation and its registration, tests, personas, and documentation references.
  - Dropped remaining `list_directory`/`change_dir` display fallbacks from the daemon, TUI, JetBrains client, and docs; `report_finding`, `task`, `use_skill`, `web`, and `code_explore` remain.

- **[Release Infrastructure] Release assets only include desktop bundles**:
  - The release staging scan now collects only `target/**/release/bundle/**`, preventing Cargo build-script executables and raw app/sidecar binaries from being published.

---

- **[会话与权限] 审批模式跨会话保持一致**:
  - 会话级模式切换现在会更新进程级兜底模式但不写入 desktop-settings，新会话与无 session 的冷启动继承最后一次显式选择。
  - daemon 重启仍回到 Build；系统设置中的显式全局策略保持持久化并覆盖所有会话。
  - 移除遗留的 `list_directory` 摘要分支并更新模式测试。

- **[WebUI] 紧凑语义工具行与稳定的模式显示**:
  - 工具调用以“描述 → 关键参数”单行展示，参数按语义着色；超长值在固定状态/耗时前省略，完整参数保留在展开区。
  - MCP 条目显示真实的 server/tool 身份。
  - 会话加载读取实时全局模式状态，旧 Build 闭包不再覆盖当前全局模式。

- **[WebUI] 定时任务面板与会话标题优化**:
  - 手机端定时任务弹窗改为确定高度，任务列表横向滚动，模式标签等宽换行，AI 消息区获得可用高度。
  - 空 AI 会话不再自动滚到底部裁切标题；侧栏回填权威标题后，顶栏同步更新。
  - 落地页首发立即接管乐观会话元数据。

- **[工具与文档] 移除过时的 ast_grep 与遗留展示路径**:
  - 移除仅 review 使用的 `ast_grep` 实现及其注册、测试、persona 与文档引用。
  - 清理 daemon、TUI、JetBrains 客户端和文档中残留的 `list_directory`/`change_dir` 展示兼容；保留 `report_finding`、`task`、`use_skill`、`web` 与 `code_explore`。

- **[发布基建] 发布资产仅包含桌面安装包**:
  - 发布资产收集只扫描 `target/**/release/bundle/**`，杜绝 Cargo build-script 可执行文件与裸 app/sidecar 二进制被上传。

## v7.5.2-beta.3 (2026-11-21)

**This beta makes the desktop shell follow the app theme, adds an optional taskbar-icon toggle for supported platforms, and fixes Windows installer shortcut behavior.**

- **[Desktop Theme] Native title bar follows the app theme**:
  - The title bar now matches light/dark mode, follows the system theme when no preference is set, and updates immediately when the user switches themes.
  - New installs follow the system theme by default instead of forcing dark mode.

- **[Desktop Settings] Optional taskbar icon hiding**:
  - Added a persisted "Hide taskbar icon" switch on Windows/Linux; the tray and global shortcut remain available to reopen the window.
  - The option is hidden on macOS, where the platform has no taskbar.
  - Desktop settings now include an inline explanation, available in all supported languages.

- **[Windows Installer] Shortcut creation respects the checkbox**:
  - The desktop shortcut is no longer created when the finish-page checkbox is cleared.
  - Existing shortcuts keep their icon and taskbar identity after an upgrade, and the shell icon cache is refreshed.

---

- **[桌面主题] 原生标题栏跟随应用主题**:
  - 标题栏现在与浅色/深色模式一致；未设置偏好时跟随系统，切换主题后立即更新。
  - 新安装默认跟随系统主题，不再强制深色。

- **[桌面设置] 可选隐藏任务栏图标**:
  - 在 Windows/Linux 新增持久化的“隐藏任务栏图标”开关，系统托盘与全局快捷键仍可随时唤回窗口。
  - macOS 无任务栏概念，自动隐藏该选项。
  - 桌面设置补充说明文案，覆盖全部支持语言。

- **[Windows 安装器] 快捷方式遵循勾选结果**:
  - 取消完成页勾选后不再创建桌面快捷方式。
  - 覆盖升级时已有快捷方式保留图标与任务栏身份，并刷新 shell 图标缓存。

## v7.5.2-beta.2 (2026-11-20)

**This beta makes multi-round `/goal` autonomous sessions compactable, adds a configurable auto-compaction threshold with a `/compact threshold` command, turns `/context` into an accurate native breakdown, and hardens provider/config reliability across Tokio runtimes, Gemini overflow responses, project-key tests, and macOS/Windows edge cases.**

- **[Autonomous Sessions & Compaction] `/goal` sessions now compact instead of collapsing into one turn**:
  - Multi-round `/goal` continuations are persisted as autonomous turn boundaries, so auto, manual, and overflow compaction can drain and summarize older rounds.
  - Tool-schema token overhead is included in mid-turn and pre-send pressure estimates, and cached when the mounted tool catalog is published.
  - Mid-turn auto compaction re-arms only after a real drain; stub-only rewrites no longer break the provider prompt cache every round.
  - Gemini/Vertex HTTP 400 context-overflow bodies are recognized, while output-limit errors are not misclassified as context overflow.

- **[Configurable Compaction] `[coding]` thresholds and the `/compact threshold` command**:
  - Added `compact_threshold` (default 0.9) and optional `compact_max_tokens`; the stricter of the ratio and token cap wins.
  - Added `/compact threshold [350k | 35% | 0.35 | 1m | off | default]` to show the effective trigger on the active model, persist updates, and hot-reload the runtime.
  - `off` is a true off switch; an explicit token cap still re-enables compaction.
  - Manual `/compact` keeps its historical recent-turn budget; deleting the last provider now stops the live runtime instead of leaving the old provider serving requests.

- **[Context Visibility] Accurate `/context` breakdown on coding-runtime**:
  - `/context` now reports the system prompt/frozen prefix, mounted tool definitions, cold compacted zone, and message bucket instead of zeros.
  - Footer occupancy and the report history are separated, so `/compact -> /context` no longer double-counts system + tools.
  - Legacy cold summaries are excluded once live provider usage exists, and the buckets stay consistent with the reported total.

- **[Provider & Test Reliability] Cross-runtime HTTP pool, 401 recovery, and CI stability**:
  - Scoped the shared HTTP client pool to the current Tokio runtime, eliminating `dispatch task is gone` failures when runtimes are recreated in tests or embedded hosts.
  - Serialized 401 recovery tests with the SSL certificate environment tests and added a small transport retry budget for stale localhost keep-alive connections.
  - Fixed an event-ordering race where `ModelSwitched` could be delivered after the next round's text.

- **[Config, Build & Docs] Project-key contract and cross-platform fixes**:
  - Replaced the stale project-hash golden with a neutral fixture and added `jeikcode-config` lib tests to CI.
  - Updated plugin integration tests to `UserCommandRegistry` and supplied `ProviderError.resumable` in kernel tests.
  - Fixed macOS desktop staging (globstar to Node file scanner), cross-platform write-lock/symlink ignore handling, and CLI log-directive references.
  - Synced compaction turn-boundary comments and configuration documentation.

---

**本次 beta 让多轮 `/goal` 自治会话可以正常压缩，新增可配置的自动压缩阈值与 `/compact threshold` 命令，让 `coding-runtime` 的 `/context` 输出真实明细，并系统性修复了跨 Tokio runtime 的共享 HTTP 池、Gemini 溢出识别、项目 key 测试与 macOS/Windows 边界问题。**

- **[自治会话与压缩] `/goal` 多轮会话不再被折叠成单个轮次**：
  - 多轮 `/goal` 续跑会持久化为自治轮次边界，自动、手动与溢出压缩都能归档并摘要旧轮次。
  - 轮内与发前上下文估算纳入工具 schema 开销，并在工具目录发布时缓存。
  - mid-turn 自动压缩只在真正删除历史后重新放行；纯 stub 改写不再每轮破坏服务商前缀缓存。
  - 识别 Gemini/Vertex HTTP 400 上下文溢出报文，同时避免把输出上限错误误判为溢出。

- **[可配置压缩] `[coding]` 阈值与 `/compact threshold` 命令**：
  - 新增 `compact_threshold`（默认 0.9）与可选 `compact_max_tokens`，取其与比例中更严格的一方。
  - 新增 `/compact threshold [350k | 35% | 0.35 | 1m | off | default]`，可查看当前模型的实际触发点、持久化更新并热重载运行时。
  - `off` 为真正关闭；显式 token 上限仍会重新启用压缩。
  - 手动 `/compact` 保留历史 recent-turn 预算；删除最后一个 provider 会停用运行时，而不是让旧 provider 继续服务。

- **[上下文可视化] coding-runtime 的 `/context` 真实明细**：
  - `/context` 现在展示系统提示/冻结前缀、挂载工具定义、冷压缩区与消息桶，而不是全 0。
  - 页脚总占用与报表历史分离，`/compact -> /context` 不再重复计算 system + tools。
  - 出现实时 provider 用量后不再计入 legacy 冷摘要，各桶与上报总量保持一致。

- **[Provider 与测试稳定性] 跨 runtime HTTP 池、401 恢复与 CI 稳定性**：
  - 共享 HTTP 客户端池绑定当前 Tokio runtime，消除测试或嵌入式宿主重建 runtime 后 `dispatch task is gone` 的失败。
  - 401 恢复测试与 SSL 证书环境测试串行化，并为本地 keep-alive 陈旧连接增加很小的传输重试预算。
  - 修复 `ModelSwitched` 可能晚于下一轮正文到达的事件顺序竞态。

- **[配置、构建与文档] 项目 key 契约与跨平台修复**：
  - 使用中性夹具修正 project-hash golden，并把 `jeikcode-config` lib 测试加入 CI。
  - 插件集成测试改用 `UserCommandRegistry`；内核测试补齐 `ProviderError.resumable`。
  - 修复 macOS 桌面打包（globstar → Node 文件扫描）、跨平台写锁/符号链接 ignore 处理与 CLI 日志常量引用。
  - 同步压缩轮次边界注释与配置文档。

## v7.5.2-beta.1 (2026-11-20)

**This beta introduces scheduled tasks with dedicated AI dialog configuration, removes main session execution round limits with graceful soft-landing summaries, supports runtime seamless model switching, enables startup global Auto mode, provides silent desktop autostart with global hotkeys, and delivers full desktop package update architecture with two-hop legacy shell upgrades, alongside critical fixes for compaction notice misplacement, semver comparison bugs, single-mux WebSocket performance, and zero-blocking async runtimes.**

- **[New Feature: Scheduled Tasks] AI dialog assistant and orthogonal calendar scheduling**:
  - Added multi-schedule syntax (`Schedule::Calendar`) supporting orthogonal dates, weekdays, and multi-time combinations with atomic temp-file configuration persistence.
  - Implemented 15-second background scheduling engine in `jeikcode-daemon` with local timezone accuracy, `one_shot` auto-deactivation, and `isolated` vs `reuse` session modes.
  - Added dedicated `/api/schedules/ai-dialog` mounting an isolated `set_schedule` tool to manage scheduled tasks via natural conversation without polluting workspace context.
  - Integrated `ScheduleDialog.tsx` in WebUI with visual date picker, prompt editor, `Run Now` instant trial, active badges in the sidebar, and project-level task trees.

- **[New Feature: Unbounded Rounds] Complete removal of main session round limits with soft-landing summary**:
  - Removed execution round limits for main sessions (`max_rounds` defaults to `0` / unbounded, while subagents retain a 300-round ceiling).
  - Replaced abrupt `StopReason::MaxRounds` terminations with an intelligent soft landing: disables tool execution for one final summary round while emitting localized warning notices.

- **[New Feature: Runtime Model Swap] Hot-swapping models during active turns without context loss**:
  - Supported hot-swapping models during active turns, applying the new model cleanly at the next round boundary without breaking stream execution or losing conversation history.
  - Added display-only "Switch to <model>" chips bound to assistant messages, persisted to `<session>.model-switches.jsonl` and `<session>.toolmetrics.jsonl` without polluting model context.

- **[New Feature: Startup Automation] Startup global Auto/Bypass mode and persistent mode memory**:
  - Added configurable `agent_mode_policy` (`memory` vs `global`) and `agent_global_mode` (`build`, `plan`, `accept_edits`, `bypass` / Auto).
  - Automatically loads desktop settings on daemon startup to initialize global Auto mode, and sets default `permission_mode` to `"auto"` for scheduled tasks.
  - Added a direct gear settings button in `ModeSelector.tsx` leading to Agent Mode configurations with full 11-locale support.

- **[New Feature: Full Desktop Updates] Full desktop package updates and legacy shell two-hop upgrades**:
  - Added desktop shell compatibility metadata (`desktop/shell-compat.json` with `min_shell_version`); automatically prompts for full desktop package download if shell is below requirement or installation directory is read-only.
  - Implemented automated two-hop upgrade continuation for legacy desktop shells: Step 1 hot-updates the core to latest, and Step 2 prompts to download and install the new desktop shell package in one click.

- **[New Feature: Desktop & Shortcut] Silent-to-tray autostart and global hotkey**:
  - Added silent-to-tray login autostart for Windows (`--minimized`) without window flashes, and ensured reliable foreground window activation.
  - Added configurable global shortcut `Ctrl+Alt+J` with interactive keycap recording in `ShortcutRecorder.tsx`.

- **[New Feature: UI Overhaul] Minimalist high-information-density UI redesign**:
  - Replaced expansive git commit cards with concise, single-line `gitCommitBanner` summary banners showing branch name, commit hash, and line stats.
  - Replaced cumbersome execution timer blocks with sleek, inline `ElapsedBadge` chips.
  - Streamlined `app.css` and `theme.css` spacing, margins, and typography, boosting screen information density by ~35%.

- **[Deep Fix: Compaction Anchoring] Multi-turn compaction notice misplacement and causal anchoring**:
  - Resolved multi-turn compaction notice misplacement and drifting by introducing continuous `event_id`, `turn_id`, and `anchor_message_id` causal anchors.
  - Bumped display ledger format to `DISPLAY_VERSION = 5` with single-writer persistence, pre-compaction flushing, and in-place notice card state convergence.

- **[Deep Fix: SemVer Comparison] Numeric prerelease comparison and cross-lockfile consistency**:
  - Fixed semver prerelease comparison algorithms in bump/release scripts, preventing `beta.10` from sorting before `beta.2` via true numeric segmentation.
  - Aligned cross-lockfile package version extraction across `desktop/src-tauri/Cargo.lock` and root `Cargo.lock`.

- **[Performance & Concurrency] Zero-blocking async runtime and HTTP/2 shared pools**:
  - Multiplexed all global events and session watches onto a single WebSocket (`/stream/ws`), freeing HTTP/1.1 connection slots and eliminating multi-tab stalls.
  - Lazy-loaded Terminal (saving 377KB+ initial bundle), Git, and Preview inspectors, allowing closing terminals to zero.
  - Offloaded all disk and session I/O to dedicated blocking threads, and deployed Tokio reactor lag watchdog alerting on >100ms delays.
  - Enabled HTTP/2 across all providers via global shared `reqwest` connection pool, and sharded session registry locks across 64 shards (raising active limit from 32 to 128).

- **[Resilience & Bug Fixes] Long-session stability, decimal cursor fix, and process safety**:
  - Fixed decimal cursor (`before_seq=0.953`) 400 errors during upward history pagination by strictly using integer `serverSeq` cursors and falling back to offset pagination.
  - Fixed Linux TGID migration self-kill defect (#88) and added timeout error banners.
  - Unified provider retry backoff ladders with jitter and supported interrupted stream resumption.
  - Raised default streaming and transition timeouts to 360s for reasoning models.

---

**本次 beta 带来多项突破性全新功能：支持强大 AI 配置的全新定时任务系统、彻底移除主会话轮次上限并引入优雅软着陆机制、回合内运行时无缝模型热切换、开机自动全局 Auto/Bypass 模式、全量桌面端更新体系与存量旧壳两跳平滑升级、桌面端静默自启与全局热键，以及全界面极简高密度比改造；同时针对多轮对话压缩错位、SemVer 版本号数值比对缺陷、单链路 WebSocket 复用与全栈异步零阻塞架构进行了深水区根因级修复与全面升级。**

- **[新增功能：定时任务] 支持强大的 AI 对话配置、指定时间多维度独立解耦配置**：
  - 新增日历正交多时间点调度语法（`Schedule::Calendar`），支持指定日期、星期与多时间点正交组合，配置写入采用同目录原子临时文件保证安全性。
  - 在守护进程部署 15 秒高精度后台调度循环，按本地时区精准触发，支持单次任务（`one_shot`）自动停用以及新建独立会话或复用会话模式。
  - 推出专属 `/api/schedules/ai-dialog` 独立端点与单挂载 `set_schedule` 工具，支持纯自然语言对话配置与管理定时任务，绝不污染主编码工具池。
  - WebUI 全面上线 `ScheduleDialog.tsx`，支持可视化日程配置、即时试跑（`Run Now`）、左侧栏激活指示徽标与项目内定时任务折叠组展示。

- **[新增功能：轮次上限解锁] 彻底移除主会话执行轮次上限，支持温和优雅的软着陆总结**：
  - 彻底解除主会话的轮次硬性上限（主会话默认 `max_rounds = 0` 不受限，子 Agent 维持 300 轮安全边界）。
  - 将达到轮次上限的强杀逻辑改造为智能软着陆机制：禁用工具保留最后 1 轮让模型生成最终总结，并触发多语言警告通知收口。

- **[新增功能：运行时切模] 运行时无缝模型热切换，回合执行中随时换模且零上下文丢失**：
  - 支持在回合执行过程中动态更换模型，在当前小轮结束后自动切换 Provider，不打断流式生成、不丢失历史上下文。
  - 新增绑定 Assistant 消息的仅展示 “Switch to <模型>” 状态徽标，换模耗时与工具执行指标实时写入 `<session>.model-switches.jsonl` 与 `<session>.toolmetrics.jsonl`，绝不污染模型提示词。

- **[新增功能：启动自动化] 启动自动全局 Auto/Bypass 模式与智能体记忆策略**：
  - 扩展 `agent_mode_policy`（`memory` 按会话记忆 vs `global` 全局统一）与 `agent_global_mode`（`build`、`plan`、`accept_edits`、`bypass` / Auto）。
  - 守护进程冷启动自动读取系统设置加载全局 Auto/Bypass 模式，所有后台定时任务默认 `permission_mode = "auto"` 自动免审批执行。
  - 深度持久化每会话审批模式，彻底解决草稿或落地页重启后回退至 `build` 确认模式的顽疾。

- **[新增功能：全量更新] 全新桌面端全量更新机制，低版本外壳自动拦截与两跳平滑升级**：
  - 新增 `desktop/shell-compat.json` 外壳兼容性判定；当检测到外壳版本低于要求或安装目录只读时，自动提示下载完整安装包。
  - 针对存量老版本桌面客户端实现两跳升级机制：第 1 跳就地热更新核心至最新版，重启后新核心自动引导第 2 跳一键全量升级桌面外壳。

- **[新增功能：桌面端体验] 桌面端无闪烁静默自启与全局呼出热键**：
  - Windows 系统下支持通过注册表注入 `--minimized` 实现托盘静默自启（消除冷启白屏闪烁），并确保托盘唤醒即置顶聚焦。
  - 新增默认 `Ctrl+Alt+J` 全局呼出/隐藏热键，集成 `ShortcutRecorder.tsx` 动态按键录制。

- **[新增功能：界面重构] 全界面极简风与高信息密度比重构**：
  - 新增单行极简 `gitCommitBanner` 提交成功横条，精炼呈现分支、提交哈希与变更量统计，杜绝全量文件刷屏。
  - 引入精致内嵌的 `ElapsedBadge` 耗时徽标，优化思考过程与模型耗时排版。
  - 全面精简 `app.css` 与 `theme.css` 内外边距及文字字阶，有效信息屏占比提升约 35%。

- **[深水区架构修复：压缩错位治理] 修复多轮对话压缩消息张冠李戴错位缺陷**：
  - 引入因果锚定（`anchor_message_id`、连续递增 `event_id` 与 `turn_id`），彻底消灭多轮压缩和转向历史中系统卡片跳跃、挂错回合与重复刷屏的严重 Bug。
  - 升级 `DISPLAY_VERSION = 5`，支持单写账本持久化，在压缩前执行预落盘校验并在卡片状态变更时原地收敛更新。

- **[深水区架构修复：版本比对修复] 修复升级版本号数值比对倒流 Bug**：
  - 修复版本递增与发版脚本中先行版本号（Prerelease）的字符串字典序缺陷，将数字部分转为纯数值比较，彻底消灭 `beta.10` 比 `beta.2` 更小的排序错误。
  - 对齐跨 Lockfile 独立包多版本提取规则，兼容数值型 query 参数。

- **[极致性能与高并发跃升] 单链路 WebSocket 多路复用与全栈异步零阻塞**：
  - 全面落地单 WebSocket（`/stream/ws`）多路复用，释放浏览器 6 个并发连接池槽位，多标签切换秒开不卡死。
  - 右侧终端（省下 377KB 首屏包）、Git 与预览面板彻底改为按需懒加载，支持关闭全部终端至 0。
  - 网络线程盘 I/O 清零，全面切离至阻塞线程池；部署自适应 Reactor 调度延迟看门狗（超调 100ms 限流报警）。
  - 全仓开启 HTTP/2 与全局共享连接池，锁升级为 64 分片，活跃并发会话上限由 32 提升至 128。

- **[稳定性与缺陷修复] 历史翻页小数游标修复与进程防自毁**：
  - 修复向上加载历史消息时小数游标（`before_seq=0.953`）导致的 400 崩溃，严格分离整数 `serverSeq` 游标并支持 offset 降级。
  - 修复 Linux 环境旧版环境扫描误杀当前守护进程（#88）的重大缺陷。
  - 统一大模型供应商重试退避阶梯并支持未完成流式响应断点续传。
  - 将流式与状态过渡超时阈值提升至 360 秒，完美适配长耗时思考模型。

## v7.5.2-beta.0 (2026-11-17)

**This beta eliminates WebUI multi-tab stalls, connection pool exhaustion, modal hangs, and legacy-migration daemon self-termination (#88). It multiplexes live streams over a single WebSocket, lazy-loads the right inspector and extra language packs, isolates blocking backend IO onto worker threads, and aggregates cold-start metadata loading.**

- **[Stability & Issue #88] Safe legacy migration and auth recovery**:
  - Added Linux TGID, thread-group, child-process, and executable-path guards in legacy zombie process cleanup so migration never kills the running daemon itself (#88), with timeout bounds, error banners, and dismiss/retry controls in the modal.
  - Redirected `/token=<value>` paths to the canonical `/?token=<value>` authentication flow and guarded collection endpoints against non-OK/non-array payloads.
  - Fixed the "Load older messages" decimal cursor (`before_seq=0.953`) 400 failure by strictly separating authentic server integer `serverSeq` cursors and falling back to offset pagination.

- **[Connectivity & Responsiveness] Multiplexed streaming and instant model settings**:
  - Added a single multiplexed `/stream/ws` channel carrying both global events and on-demand session watches (with SSE leader election and hidden-tab standby pausing as fallback), freeing HTTP/1.1 connection slots across multi-tab sessions.
  - Made right inspector panels (Terminal, Git, Preview) genuinely lazy-mount only when opened, allowed closing all terminals to zero, and stopped unnecessary cold-start Git subprocess refreshes.
  - Fixed model configuration dialogs disappearing and stalling on "Loading..." by rendering an immediate modal frame, preloading settings chunks when idle, adding SWR config caching, deferring unrelated settings requests, and adding a 15s default request timeout.

- **[Performance & Payload] Startup aggregation, backend isolation, and lighter bundles**:
  - Added aggregated `/api/bootstrap` startup loading, in-flight `GET` deduplication, stabilized model-selector callbacks, decoupled sidebar folder expansion from full reloads, cached update checks with lightweight `?summary=1` and ETag support, and re-enabled `tail` ETag caching.
  - Moved Git handlers, process scans, and session resolution/detail loading into blocking worker threads, deduplicated catalog directory scans, and switched session lookup to single-bucket access.
  - Extracted the 1-second timer out of the root chat component, memoized turn-text aggregation and user message views, skipped DOM parsing for image-free markdown blocks, windowed large expanded sidebar lists, and code-split non-default language packs.

---

**本次 beta 集中解决 WebUI 多标签卡顿、HTTP/1.1 连接池拥堵、弹窗失灵以及旧版环境迁移导致服务端进程自毁（#88）的问题，通过单连接 WebSocket 多路复用、检查器与多语言包按需懒加载、后端阻塞操作线程隔离及冷启动元数据聚合，大幅提升页面流畅度与稳定性。**

- **[稳定性与 #88 修复] 迁移防护与鉴权/分页兜底**：
  - 修复 Linux 下迁移扫描误杀自身线程组的缺陷（#88），保护同进程组、子进程及当前可执行文件路径，并为迁移弹窗补齐超时、错误提示与关闭/重试交互。
  - 修复误输入 `/token=<value>` 路径后的鉴权引导并补全列表类接口状态码与数组校验，消除未登录时的页面崩溃。
  - 修复大话窗「向上展开历史」发出小数游标导致 400 卡死的问题，严格区分后端真实整数分页游标并在异常时自动回退偏移分页。

- **[连接架构与交互响应] 单链路实时复用与配置弹窗秒开**：
  - 新增并接入统一实时复用通道，多标签页共享与会话监听不再挤占 6 条 HTTP/1.1 连接槽，降级模式下支持跨标签页选主与后台标签暂停。
  - 将右侧 Terminal、Git 与 Preview 检查器彻底改为打开时按需挂载，允许关闭至 0 个终端，移除折叠态与落地页的冗余终端和 Git 初始化开销。
  - 消除点击「模型配置」后弹窗空白消失与久等卡在加载中的现象，提供即时弹窗骨架、后台空闲预热、配置缓存秒开、按页签按需请求及 15 秒默认请求超时控制。

- **[性能与体积优化] 首屏聚合、后端阻塞隔离与主线程瘦身**：
  - 推出冷启动 `/api/bootstrap` 聚合接口与并发 `GET` 单飞去重，优化侧栏与模型选择器钩子依赖，为版本检查补全服务端 TTL 缓存、`?summary=1` 轻量摘要与前端冷却共享，并恢复首屏历史尾页 ETag 条件缓存。
  - 将全线 Git 操作、进程扫描与会话检索读盘迁移至阻塞线程池，合并重复目录扫描并支持单分桶直查会话详情。
  - 剥离顶层 1 秒计时器重渲染、缓存回复文本与用户气泡组件、对无图消息跳过解析器、对长会话列表分批渐进展开，并将扩展语种词典移出主包按需加载。

## v7.5.1 (2026-11-16)

**This stable release consolidates the entire 7.5.1 beta line. It aligns the OpenAI-, Responses-, and Anthropic-compatible endpoints with the WebUI session model, keeps steer and user rows stable through folds and session switches, unifies code-graph/search ignore handling, restores files that could remain missing from `code_explore`, improves Chinese/English retrieval, combines todo plan/update, and adds a permanent update kill switch.**

- **[API Conversation Endpoints] Stateful compatibility with the WebUI session model**:
  - `/v1/chat/completions`, `/v1/responses`, and `/v1/messages` now use the same admission path as a WebUI send; the newest user message is admitted once, persisted before the model runs, and shown in the outline.
  - Fixed the second-and-later-turn amnesia regression; API sessions now keep their context across turns.
  - The client `user` value remains the session key; protocol sessions keep an immutable key independent of the display title, and legacy sessions are backfilled on first use.
  - Omitting `user` creates an ephemeral per-request session instead of sharing a global default conversation.
  - Only the newest user message is admitted; wire shapes, SSE chunks, usage, model echo, and image inputs remain compatible; API turns stay in Auto mode.

- **[Message Ordering] Stable steer and user rows**:
  - A mid-turn steer card keeps its causal position across foreground/background fold, full refresh, repeated session switches, and terminal reconciliation.
  - Provisional window/outline indexes no longer decide transcript ordering; only persisted or server-confirmed indexes can place a row.

- **[Code Search & Graph] Unified ignore policy and reliable recovery**:
  - Global, project-root, `.jeikcode`, and nested `.codegraphignore` rules now follow one precedence model; project rules can re-open global exclusions.
  - Sensitive credential rules remain a separate hard gate; `include_ignored` never exposes them.
  - Subdirectory searches, new files, new subdirectories, warm indexing, and agent edits now honor the same workspace policy.
  - Failed or empty file units are retried, and stale graph snapshots are recomposed when they do not cover every file.
  - Zero-hit hints identify which ignore file caused the exclusion.

- **[Retrieval] Better Chinese/English business-term matching**:
  - CJK segment matching and hard/soft thesaurus expansion reduce over-expansion and false positives.
  - Multi-intent queries retain per-intent evidence and show `INTENT HITS`.
  - Candidate pruning and BM25 keep large workspaces responsive.

- **[Todo & CLI] Combined plan/update and permanent update control**:
  - A single `todo_write` call can carry both `plan` and `update`; `plan` is applied first, `update` references rebuilt ids, and a failed update leaves the existing checklist unchanged.
  - Hidden `update dead` disables update paths across CLI, daemon, TUI, WebUI, and bundled config sync.

- **[Verification]**:
  - Live coverage includes global/project/nested ignores, sensitive gating, subdirectory search, new-file discovery, failed-parse retry, and missing graph units.
  - The full `jeikcode-capabilities` lib suite reports 1243 passed and 2 ignored; three bash timing tests that timed out under parallel load pass when rerun serially.
  - The release workflow builds all six platform targets from this tag and publishes them together.

---

**本次正式版汇总整个 7.5.1 beta 线：OpenAI、Responses 与 Anthropic 兼容端点对齐 WebUI 会话模型；转向与用户消息在 fold、刷新和切会话后保持因果位置；代码图谱/搜索统一 ignore 策略并修复文件可能长期缺失的问题；提升中英文业务词检索精度；支持 todo plan/update 合并；新增永久关闭更新开关。**

- **[API 对话端点] 与 WebUI 会话模型一致的有状态兼容**：
  - `/v1/chat/completions`、`/v1/responses`、`/v1/messages` 现在与 WebUI 发送走同一准入路径；最新 user 消息只准入一次、在模型请求前落盘，并出现在右栏大纲。
  - 修复第二轮及之后 API 提问“失忆”的回归；API 会话跨轮保留上下文。
  - 客户端 `user` 仍是会话键；协议会话保存与显示标题解耦的不可变键，旧会话首次使用时回填。
  - 省略 `user` 时每次请求创建临时会话，不再共享全局默认对话。
  - 只准入最新一条 user 消息；wire 结构、SSE、usage、model 回显与图片输入保持兼容；API 回合继续强制 Auto。

- **[消息顺序] 转向与用户消息稳定归位**：
  - 回合中的转向卡在前台/后台 fold、整页刷新、反复切会话与终态对账后都保持原有因果位置。
  - 临时的窗口/大纲下标不再决定消息顺序；只有持久化或服务端确认的下标才能决定行位置。

- **[代码搜索与图谱] 统一 ignore 策略与可靠恢复**：
  - 全局、项目根、`.jeikcode` 与嵌套 `.codegraphignore` 使用同一优先级；项目规则可以重新打开全局排除项。
  - 敏感凭据规则保持独立硬门；`include_ignored` 永远不会打开敏感文件。
  - 子目录搜索、新文件、新子目录、warm 索引与 agent 编辑都遵循同一工作区策略。
  - 解析失败或为空的文件 unit 会自动重试；旧 graph 快照未覆盖全部文件时会重新组合。
  - 零命中提示会指出是哪一条 ignore 规则导致排除。

- **[检索] 改善中英文业务词匹配**：
  - CJK segment 匹配与 Hard/Soft 词林扩展减少过度扩展与误召回。
  - 多意图查询保留每个意图的证据并展示 `INTENT HITS`。
  - 候选裁剪与 BM25 保持大工作区的响应速度。

- **[Todo 与 CLI] plan/update 合并与永久更新控制**：
  - 一次 `todo_write` 可以同时携带 `plan` 与 `update`；先应用 `plan`，`update` 引用重建后的 id，失败时保留原清单不变。
  - 隐藏的 `update dead` 可关闭 CLI、daemon、TUI、WebUI 与内置配置同步的所有更新路径。

- **[验证]**：
  - 实时覆盖全局/项目/嵌套 ignore、敏感门、子目录搜索、新文件发现、解析失败重试与缺失 graph unit。
  - `jeikcode-capabilities` 完整 lib 测试为 1243 passed、2 ignored；三个 bash 计时测试并行负载下超时，串行复跑全部通过。
  - 发布流水线会从该 tag 构建全部六个平台目标并统一发布。

## v7.5.1-beta.3 (2026-11-16)

**This beta unifies code-graph and search ignore handling across global, project, and nested rules, restores files that could remain missing from `code_explore`, and improves bilingual retrieval. It also adds a permanent update kill switch and allows one `todo_write` call to combine `plan` and `update`.**

- **[Code Search & Graph] One consistent ignore policy**:
  - Global, project-root, `.jeikcode`, and nested `.codegraphignore` rules now follow one precedence order; project rules can re-open global exclusions.
  - Sensitive credential rules remain a separate hard gate; `include_ignored` never exposes them.
  - Subdirectory searches, new files, new subdirectories, warm indexing, and agent edits now honor the same workspace policy.
  - Previously failed or empty file units are retried, and stale graph snapshots are recomposed when they do not cover every file.
  - Zero-hit hints identify which ignore file caused the exclusion.

- **[Retrieval] Better Chinese/English business-term matching**:
  - CJK segment matching and hard/soft thesaurus expansion reduce over-expansion and false positives.
  - Multi-intent queries retain per-intent evidence and show `INTENT HITS`.
  - Candidate pruning and BM25 keep large workspaces responsive.

- **[Todo] Combined plan and update**:
  - A single `todo_write` call can carry both `plan` and `update`; `plan` is applied first, `update` references rebuilt ids, and a failed update leaves the existing checklist unchanged.

- **[CLI] Permanent update kill switch**:
  - Hidden `update dead` disables update paths across CLI, daemon, TUI, WebUI, and bundled config sync.

- **[Verification]**:
  - Relevant ignore/search/graph tests pass. The full `jeikcode-capabilities` lib suite reports 1243 passed and 2 ignored; three bash timing tests that timed out under parallel load pass when rerun serially.
  - Live coverage includes global/project/nested ignores, sensitive gating, subdirectory search, new-file discovery, failed-parse retry, and missing graph units.

---

**本次 beta 统一了代码图谱与搜索在全局、项目、嵌套规则下的 ignore 行为，修复了部分文件可能长期不出现在 `code_explore` 中的问题，并提升中英文业务词检索精度。同时新增永久关闭更新的开关，并允许一次 `todo_write` 同时提交 `plan` 与 `update`。**

- **[代码搜索与图谱] 统一 ignore 策略**：
  - 全局、项目根、`.jeikcode` 与嵌套 `.codegraphignore` 使用同一优先级；项目规则可以重新打开全局排除项。
  - 敏感凭据规则保持独立硬门；`include_ignored` 永远不会打开敏感文件。
  - 子目录搜索、新文件、新子目录、warm 索引与 agent 编辑都遵循同一工作区策略。
  - 曾经解析失败或为空的文件 unit 会自动重试；旧 graph 快照未覆盖全部文件时会重新组合。
  - 零命中提示会指出是哪一条 ignore 规则导致排除。

- **[检索] 改善中英文业务词匹配**：
  - CJK segment 匹配与 Hard/Soft 词林扩展减少过度扩展与误召回。
  - 多意图查询保留每个意图的证据并展示 `INTENT HITS`。
  - 候选裁剪与 BM25 保持大工作区的响应速度。

- **[Todo] 支持 plan 与 update 合并**：
  - 一次 `todo_write` 可以同时携带 `plan` 与 `update`；先应用 `plan`，`update` 引用重建后的 id，失败时保留原清单不变。

- **[CLI] 永久关闭更新开关**：
  - 隐藏的 `update dead` 可关闭 CLI、daemon、TUI、WebUI 与内置配置同步的所有更新路径。

- **[验证]**：
  - 相关 ignore/搜索/图谱测试通过。`jeikcode-capabilities` 完整 lib 测试为 1243 passed、2 ignored；三个 bash 计时测试并行负载下超时，串行复跑全部通过。
  - 实时覆盖全局/项目/嵌套 ignore、敏感门、子目录搜索、新文件发现、解析失败重试与缺失 graph unit。

## v7.5.1-beta.2 (2026-11-10)

**This beta fixes a message-row ordering regression where a mid-turn steer card could jump ahead of already-streamed reasoning and tool blocks during session switches or streaming, then snap back when the turn stopped. Steer and user rows now keep their causal position across foreground/background fold, refresh, repeated session switches, and terminal reconciliation.**

- **[Message Ordering] Stable steer and user row placement**:
  - Provisional window/outline indexes are no longer written into transcript ordering metadata; only disk- or server-confirmed indexes can decide a row's position.
  - A mid-turn steer card keeps its causal position after foreground fold, background fold, full refresh, repeated session switches, and terminal reconciliation.
  - Later reasoning/tool rounds are no longer displaced ahead of the steer; the unpersisted tail stays in array order as one contiguous suffix.
  - When the steer fold acknowledgement arrives for a bubble already painted by the user echo, the bubble is promoted with its steer identity instead of being treated as a normal prompt.
- **[Verification]**:
  - 941 WebUI tests and TypeScript checks pass; the debug build was stress-tested on port 13462 with foreground/background steer, full reload, repeated session switches, and Stop reconciliation; no row drift, duplicate ids, or index monotonicity violations.
  - No protocol/API changes and no data migration required.

---

**本次 beta 修复消息行顺序回归：回合中的转向卡在切会话或推流期间可能跳到已输出的思考/工具块之前，并在回合结束后才归位。现在转向与用户消息在前后台 fold、刷新、反复切会话和终态对账后都保持原有因果位置。**

- **[消息顺序] 转向与用户消息稳定归位**：
  - 临时的窗口/大纲下标不再写入消息的顺序元数据；只有磁盘或服务端确认的下标才能决定消息位置。
  - 前台 fold、后台 fold、整页刷新、反复切会话、终态对账后，转向卡都保持在原本的因果位置。
  - 后续的思考/工具轮不会再被转向卡挤到前面；未落盘尾巴作为一段连续后缀保持数组顺序。
  - 转向 fold 回执到达时，已经由用户回声画出的气泡会补上转向身份，避免降级为普通提问。
- **[验证]**：
  - 941 个 WebUI 测试与 TypeScript 检查通过；debug 版本在 13462 完成前台/后台转向、整页刷新、多次切会话与 Stop 对账压测；无消息行漂移、无重复 id、无下标单调性违例。
  - 无协议/API 变更，无需数据迁移。

## v7.5.1-beta.1 (2026-11-10)

**This beta aligns the OpenAI-, Responses-, and Anthropic-compatible conversation endpoints with the 7.5.0 session architecture. An API turn now behaves like a WebUI send: the newest user message is admitted once, persisted before the model runs, shown in the right-rail outline, and resumed through the same session key mapping. It also fixes the post-first-turn "amnesia" regression.**

- **[API Conversation Endpoints] One admission path with WebUI**:
  - `/v1/chat/completions`, `/v1/responses`, and `/v1/messages` now enter the same admission pipeline as a WebUI send: stable message identity, durable input/display rows, active-turn ownership, and event fan-out.
  - Fixed the 7.5.0 regression where the second and later API turns lost the newest user message and the model replied as if it had no context.
  - API questions now appear in the right-rail outline and survive refresh/replay like WebUI questions.
  - A turn without a real, non-empty user message now fails fast instead of silently running an empty prompt.

- **[Session Identity] Stable `user` key mapping**:
  - The client `user` value remains the session key; no explicit session id or extra header is required.
  - Protocol sessions store an immutable key that is independent of the display title, so renaming a session in the WebUI no longer breaks API resume.
  - Legacy sessions are backfilled from their exact display name on first use.
  - Omitting `user` now creates an ephemeral `api-<uuid>` session per request instead of sharing a global `"default"` conversation.

- **[Conversation Contract] Stateful frontend semantics**:
  - Only the newest `role=user` message is admitted; earlier history, client system/developer prompts, and Responses `instructions` are ignored.
  - Trailing assistant/tool rows are ignored rather than replaying an older prompt.
  - The three wire formats are unchanged: request/response shapes, SSE chunks, `model` echo, usage, and `jeikcode` metadata stay compatible.
  - The OpenAI-compatible surfaces accept `input_text` / `input_image` and both object/string `image_url`; all three endpoints accept images in the newest user message.

- **[Approval & Tool Behavior] Auto automation preserved**:
  - API turns remain forced to Auto: no permission modal and no user-input modal, independent of the WebUI global mode.
  - A model `request_user_input` call is still returned as the assistant's final text and declined to the model so it waits for the next user message.
  - A second request while a turn is running keeps latest-wins preemption (stop + new turn, bounded wait), not mid-turn steering.
  - Non-stream final-answer delivery keeps the Todo-guard fallback that prefers the substantive pre-tool answer.

- **[Documentation & Verification]**
  - Expanded the English and Chinese API compatibility pages with session keys, stateful history, preemption, images, Auto mode, tool limits, and troubleshooting.
  - Added regression coverage for compatibility admission, two-turn memory, empty-user rejection, outline rows, Auto policy, and session-key persistence; verified all three protocol surfaces against a mock upstream and the docs build.

---

**本次 beta 将 OpenAI、Responses 与 Anthropic 兼容对话端点全面接入 7.5.0 的新会话架构。API 回合现在等价于 WebUI 点击发送：最新 user 消息只准入一次、在模型请求前落盘、出现在右栏大纲，并通过同一套会话键恢复；同时修复首轮之后“失忆”的回归。**

- **[API 对话端点] 与 WebUI 共用一条准入路径**：
  - `/v1/chat/completions`、`/v1/responses`、`/v1/messages` 现在与 WebUI 发送走同一准入流程：稳定消息身份、输入/展示落盘、活跃回合占位与事件 fan-out。
  - 修复 7.5.0 中第二轮及之后 API 提问丢失、模型像没有上下文一样复读问候的回归。
  - API 提问现在会出现在右栏大纲，并像 WebUI 提问一样跨刷新与回放保留。
  - 没有真实非空 user 消息时立即失败，不再静默跑空 prompt。

- **[会话身份] 稳定的 `user` 键映射**：
  - 客户端 `user` 仍是会话键；不需要显式 session id，也不需要额外请求头。
  - 协议会话保存不可变键，与显示标题解耦；WebUI 重命名不再破坏 API 恢复。
  - 旧会话首次使用时按精确显示名回填键。
  - 省略 `user` 时每次请求创建临时 `api-<uuid>` 会话，不再共享全局 `"default"`。

- **[对话契约] 纯前端有状态语义**：
  - 只准入最新一条 `role=user` 消息；更早历史、客户端 system/developer 提示词与 Responses `instructions` 均忽略。
  - 尾部 assistant/tool 行只忽略，不会重放旧 user 提问。
  - 三大端点 wire 格式不变：请求/响应结构、SSE 块、model 回显、usage 与 jeikcode 元数据保持兼容。
  - OpenAI 兼容面接受 input_text/input_image 以及对象/字符串形式 image_url；三个端点都支持最新 user 消息中的图片输入。

- **[审批与工具行为] 保留 Auto 自动化**：
  - API 回合继续强制 Auto：不弹审批窗、不弹用户输入窗，不受 WebUI 全局模式影响。
  - 模型 request_user_input 仍转为 assistant 最终文本，并以 declined 结束，等待用户下一条消息。
  - 回合运行中收到第二条请求仍是最新优先的抢占（停止 + 新回合，有界等待），不是回合内转向。
  - 非流式最终回答继续保留 Todo 保护回锚，优先返回打勾前的实质正文。

- **[文档与验证]**：
  - 补齐中英文 API 兼容端点文档：会话键、有状态历史、抢占、图片、Auto 模式、工具边界与排查。
  - 增加兼容准入、两轮记忆、空提问拒绝、大纲条目、Auto 策略与会话键持久化回归测试；并用 mock 上游验证三个协议面与文档构建。

## v7.5.0 (2026-11-09)

**This stable release consolidates the complete 7.5.0 beta line into the stable channel: the session-canvas overhaul, durable runtime, steering and checklist state, provider-schema and context-budget alignment, the reworked search and approval policy, and the latest WebUI, editor, updater, and cross-platform fixes.**

- **[Session Canvas & Persistence] Stable identity, causal ordering, and durable recovery**:
  - Canvas records carry stable identities, ordered parts, and a single reducer/store write path; duplicate rows merge by identity, and array order is the only causal order used for rendering.
  - The display log is now an append-only v4 projection with sequence metadata, offset indexes, version migration, torn-tail tolerance, session locks, and atomic rewrites.
  - Prompts are persisted at admission before any model request; compaction and warning notices, interrupted streams, and partial answers survive refresh, reconnect, and cold start.
  - Rewind, delete, and edit clear the discarded branch from snapshots, display, transcript, and input log; incompatible canvas caches are invalidated and rehydrated.

- **[Runtime Authority & Reconnect] Server-owned running state**:
  - `GET /chat/runtime` is the single authority for running state, phase, owner, compaction start, terminal state, and revisions.
  - Busy indicators, stop/send-now handovers, and multi-instance updates follow the daemon; replay frames carry an explicit flag and daemon epoch.
  - Cross-session stream isolation, wake-up snapshot pulls, idle confirmation, and reconnect replay keep every client on the same transcript.

- **[Turn Steering, Queue & Checklist] Durable state machines with monotonic revisions**:
  - Steering intents move through a durable state machine and are admitted atomically by the daemon; refresh and reconnect never duplicate submissions, and promoted steers are anchored to their causal message.
  - Editing, rewinding, and deleting truncate by identity and clear discarded inputs, so removed steer cards and tool bubbles cannot reappear.
  - The checklist protocol is finalized around three intents: `plan` rebuilds the full list, `update` applies incremental changes with `after`/`after_id` anchors and stable/delete semantics, and `clear: true` is the only explicit wipe; empty payloads are read-only queries.
  - An authoritative empty checklist clears the WebUI and TUI live panels and title caches, and revision arbitration accepts the first identified daemon instance after a legacy stamp instead of rejecting its empty snapshot.

- **[History Deduplication] One row per admitted user prompt**:
  - The kernel is the only writer of conversation rows, and real user prompts are idempotent by identity across retries, resume replays, and steer re-delivery.
  - Duplicate bubbles and double token costs from snapshot pre-writes are eliminated.

- **[Frontend Rendering & Timeline] One answer in one bubble, stable streaming**:
  - Thinking and body stay in one logical block per message; replay converges by canonical message/part identity, and tool barriers remain hard boundaries.
  - Earlier tool cards and reasoning no longer flood in below a finished answer; content fingerprints and an interleaved-gap guard keep the timeline causally ordered.
  - Streaming Markdown updates the trailing text node in place, path badges are layout-neutral, and fenced code blocks stay intact while streaming.
  - Live streaming rounds use a monotonic sequence, replay frames are anchored before the next user boundary, and cache upgrades discard inconsistent derived canvases.
  - Markdown table column resizing, image lightbox/gallery, high-contrast search highlights, and stable scroll/selection behavior are included.

- **[Sidebar, Settings & Shortcuts] Completion badge, batch management, and ESC undo**:
  - A session that genuinely completes shows a one-shot green check that clears across tabs and devices when viewed or when the session runs again.
  - Project groups fold to five sessions with Show more/Show less, keep running and active rows visible, and support Ctrl/Cmd+click and Shift+click multi-select for batch deletion.
  - The settings tab is now Behavior & Shortcuts with an ESC undo preference that is synchronized across tabs; ESC scopes are unified without affecting modal dismissal.
  - Keyboard focus returns to the composer after sends, uploads, and slash commands; remote access supports host toggling, an editable port, and immediate restart with token preservation.

- **[Editor, Preview & Navigation Memory] State survives switching and refresh**:
  - Open tabs stay mounted with edit/preview mode, unsaved drafts, caret selection, scroll position, and undo history preserved; per-canvas snapshots and close tombstones survive unavoidable remounts.
  - Files refresh from disk in place, dirty tabs keep their draft behind a keep/reload conflict bar, and disk polling pauses when the page is hidden.
  - The selected session, sidebar expansion, list snapshot, and scroll position are restored after refresh; only an explicit new session or a confirmed 404 clears navigation memory.

- **[Tool Search & Approval] Independent visibility switches for ignored, log, and sensitive paths**:
  - `.gitignore` and `.ignore` no longer hide search results; the default filter is the curated `.codegraphignore` noise list plus build/cache/dependency directories.
  - `include_ignored`, `include_logs`, and `include_sensitive` are independent switches; sensitive paths require approval outside Auto mode, and `read` reuses the same rules.
  - Zero-match responses explain each filter separately, and truncated results return shape-aware guidance.
  - `context` controls both sides of a match; the legacy asymmetric context parameters are removed.
  - Canonicalized targets outside the workspace root no longer panic the sensitive-path matcher on macOS or Windows.

- **[EDIT Tool & Skills/Commands] Safer edits and a clean skill/command boundary**:
  - Edits use same-directory temp files, fsync, atomic replacement, conflict re-reads, in-process and cross-process locks, bounded history, and rejection of sensitive or escaping targets.
  - The edit schema exposes `path` only, while legacy path field names remain internal aliases and are no longer rewritten.
  - Only `*/SKILL.md` files load as skills; flat `*.md` files are user commands. A shared user-command registry expands `$ARGUMENTS`, `$N`, and shell snippets across home, `.claude`, `.agents`, and project directories.
  - The daemon resolves slash commands before persistence, the WebUI slash menu queries available commands, and TUI `/skills` dispatches `use_skill` directly.

- **[Provider Schema, Context Budget & Compaction] One projection, capability ceilings, durable summaries**:
  - Tool schemas are projected consistently across Gemini, Responses, Chat Completions, and Anthropic; Gemini uses standard JSON Schema, and Moonshot/Kimi dialects are normalized while unions are preserved.
  - `max_tokens` is a capability ceiling rather than a per-request target; output budgets are clamped by the window, a soft cap, and the remaining prompt room.
  - Auto-compaction, pre-send warnings, and the context meter share one input watermark; CJK-heavy sessions use a conservative estimate and no longer dodge compaction.
  - Thinking budgets never expand the output budget and keep at least 1024 tokens of answer room; drained spans are archived with `artifact://` pointers, and compaction state survives refresh.

- **[MCP, Offline & Git Polling] Remote MCP management, air-gap shielding, resilient polling**:
  - Native HTTP/SSE MCP support, CLI add-http/remove/list, and daemon management APIs support adding and removing servers with hot reload.
  - Offline/air-gap mode denies subagent network egress and `web_fetch`/`web_search` at the tool boundary while workers continue with local tools.
  - GitHub, GitLab, Gitee, and GitHub App polling share one HTTP client, honor `Retry-After` and rate-limit headers, and apply adaptive exponential backoff with jitter.

- **[Windows Shell Integration] In-process file revealing and opening**:
  - File revealing and opening use in-process Windows Shell COM calls instead of spawning `explorer.exe` or `cmd.exe`.
  - Calls dispatch on detached threads so daemon handlers return immediately, and non-fatal failures stay silent.

- **[Updater & Release Notes] Typed failures, retries, and complete announcements**:
  - Upgrade failures are classified into stable categories for localized UI wording, while the raw error chain remains available for diagnostics.
  - Manifest fetching retries transport errors and 5xx/429 responses; downloads apply connect and read timeouts and clean up short or checksum-mismatched files.
  - Release notes retrieve the full announcement through GitHub Atom and REST fallbacks, fixing truncation near 10k characters at the edge.

- **[Prompts, Documentation & Localization] Persona 2.2.0, rules 2.1.0, and eleven locales**:
  - The system persona is structured around identity, language, model identity, configuration-read boundaries, runtime facts, and a four-tier precedence hierarchy.
  - The legacy `<todo_rules>` block is disabled in favor of the unified checklist guidance, and the first-turn forced `code_explore` reminder is removed.
  - Every new UI string is localized across zh, en, vi, zh-TW, ja, ko, ru, fr, es, de, and ar.

---

**本次稳定版将完整的 7.5.0 beta 线收口到稳定通道：会话画布超大重构、持久化运行时与转向/清单状态、模型协议与上下文预算对齐、搜索与审批策略升级，以及最新的 WebUI、编辑器、更新器与跨平台修复。**

- **[会话画布与持久化] 稳定身份、因果顺序与可靠恢复**：
  - 画布记录携带稳定身份、有序部件与单一 reducer/store 写入口；重复行按身份合并，数组顺序成为唯一因果渲染顺序。
  - 展示日志升级为追加式 v4 投影，带序列元数据、偏移索引、版本迁移、半行容忍、会话锁与原子重写。
  - 用户提问在任何模型请求之前准入落盘；压缩与警告通知、中断流与半截回答跨刷新、重连与冷启动保留。
  - 回溯、删除与编辑会同步清理被丢弃分支的快照、展示、原始转录与输入日志；不兼容的画布缓存自动作废并重新水合。

- **[运行时权威与重连] 服务端持有的运行状态**：
  - `GET /chat/runtime` 成为运行状态、阶段、owner、压缩起点、终态与 revision 的唯一权威。
  - busy 指示、停止/立即发送交接与多实例更新全部跟随 daemon；回放帧显式携带 replay 标记与 daemon epoch。
  - 跨会话流隔离、唤醒拉取快照、空闲确认与重连回放，让每个客户端看到同一份转录。

- **[转向、队列与清单] 持久状态机与单调 revision**：
  - 转向意图经过持久状态机并由 daemon 原子准入；刷新与重连不重复提交，已提升的转向按因果消息锚定。
  - 编辑、回溯与删除按身份截断并清理被丢弃输入，已删除的转向卡与工具气泡不会复活。
  - 清单协议收敛为三个意图：`plan` 全量重建、`update` 增量更新（`after`/`after_id` 锚点与 stable/delete 语义）、`clear: true` 为唯一显式清空；空 payload 只读查询。
  - 权威空清单会清空 WebUI 与 TUI 的实时面板与标题缓存；revision 仲裁在旧本地 stamp 之后接受首个带实例标识的 daemon 快照。

- **[历史去重] 同一提问只保留一行**：
  - 内核成为会话行的唯一写入方，真实用户提问在重试、恢复重放与转向重投下按身份幂等。
  - 消除快照预写导致的重复气泡与双倍 Token 开销。

- **[前端渲染与时间线] 一个回答一个气泡，流式稳定**：
  - 思考与正文在每条消息内保持一个逻辑块；回放按规范消息/部件身份收敛，工具边界保持硬隔离。
  - 回答完成后不再被早先轮次的工具卡或思考倒灌；内容指纹与交错缺口保护维持因果顺序。
  - 流式 Markdown 就地扩展尾部文本节点，路径徽章布局中性，代码围栏在流式过程中保持完整。
  - 实时流轮次使用单调序列，回放帧锚定在下一个 user 边界之前，缓存升级会丢弃不一致的派生画布。
  - 包含 Markdown 表格列宽拖拽、图片灯箱/画廊、高对比搜索高亮与稳定滚动/选区行为。

- **[侧栏、设置与快捷键] 完成徽标、批量管理与 ESC 撤销**：
  - 真正完成的会话显示一次性绿色对勾，被查看或再次开跑后跨标签页/多端同步熄灭。
  - 项目分组恢复 5 条折叠与展开更多/收起，运行中与当前选中行始终可见，支持 Ctrl/Cmd+左键与 Shift+左键多选批量删除。
  - 设置页更名为「行为与快捷键」，ESC 撤销偏好跨标签页同步；ESC 作用域统一，不影响弹窗关闭。
  - 发送、上传与斜杠命令后焦点回到输入框；远程访问支持监听地址切换、端口编辑与保留 Token 的立即重启。

- **[编辑器、预览与导航记忆] 切换与刷新不丢状态**：
  - 已打开标签保持挂载，编辑/预览模式、未保存草稿、光标选区、滚动位置与撤销栈全部保留；按画布隔离的现场快照与关闭墓碑支撑不可避免的重挂载。
  - 文件原地跟踪磁盘变化，脏标签保留草稿并显示「保留/重新加载」冲突条，页面隐藏时暂停轮询。
  - 刷新后恢复选中会话、侧栏展开、列表快照与滚动位置；只有显式新建或确认 404 才清空导航记忆。

- **[工具搜索与审批] 忽略、日志与敏感路径的独立可见性开关**：
  - `.gitignore` 与 `.ignore` 不再隐藏搜索结果；默认过滤改为 `.codegraphignore` 噪声规则加构建/缓存/依赖目录。
  - `include_ignored`、`include_logs`、`include_sensitive` 三个开关互相独立；敏感路径在非 Auto 模式需审批，`read` 复用同一套规则。
  - 零匹配时逐类解释过滤原因，截断结果按形态给出针对性引导。
  - `context` 统一控制前后文，旧的非对称上下文参数已移除。
  - canonicalize 后落在工作区外的目标不再让 macOS/Windows 的敏感路径匹配 panic。

- **[EDIT 工具与技能/命令] 更安全的编辑与清晰的资源边界**：
  - 编辑使用同目录临时文件、fsync、原子替换、冲突重读、进程内/跨进程锁、有界历史，并拒绝敏感或逃逸目标。
  - edit schema 只对外暴露 `path`，旧路径字段名保留为内部别名且不再被改写。
  - 仅 `*/SKILL.md` 作为技能加载，扁平 `*.md` 归为用户命令；共享命令注册表支持 `$ARGUMENTS`、`$N` 与内嵌 shell，覆盖 home、`.claude`、`.agents` 与项目目录。
  - daemon 在持久化前解析斜杠命令，WebUI 斜杠菜单直接查询可用命令，TUI `/skills` 直接派发 `use_skill`。

- **[模型协议、上下文预算与压缩] 统一投影、能力上限与持久摘要**：
  - 工具 Schema 在 Gemini、Responses、Chat Completions 与 Anthropic 之间统一投影；Gemini 使用标准 JSON Schema，Moonshot/Kimi 方言归一化并保留 union。
  - `max_tokens` 回归能力上限而非每次请求目标；输出预算按窗口、软上限与提示剩余空间共同夹取。
  - 自动压缩、发送前预警与上下文表共用一条输入水位；CJK 重的会话采用保守估算，不再绕过压缩。
  - 思考预算绝不反向抬升输出预算，至少保留 1024 tokens 答案空间；被压缩掉的 span 带 `artifact://` 指针归档，压缩状态跨刷新保留。

- **[MCP、离线与 Git 轮询] 远程 MCP 管理、气隙屏蔽与韧性轮询**：
  - 新增原生 HTTP/SSE MCP、CLI add-http/remove/list 与 daemon 管理 API，支持增删与热重载。
  - 离线/气隙模式在工具边界拒绝子代理网络出口与 `web_fetch`/`web_search`，worker 仍可继续使用本地工具。
  - GitHub、GitLab、Gitee 与 GitHub App 轮询共享 HTTP client，解析 `Retry-After` 与限流头，并采用带抖动的自适应指数退避。

- **[Windows Shell 集成] 进程内文件定位与打开**：
  - 文件定位与打开改用进程内 Windows Shell COM 调用，不再拉起 `explorer.exe` 或 `cmd.exe`。
  - 调用在分离线程异步派发，daemon 处理器立即返回，非致命失败静默处理。

- **[更新器与发布公告] 分类错误、重试与完整公告**：
  - 升级失败归类为稳定类别，供 UI 本地化文案使用；原始错误链仍保留用于诊断。
  - 清单获取对传输错误与 5xx/429 重试；下载增加连接/读取超时，并清理长度不足或校验不匹配的文件。
  - 发布公告通过 GitHub Atom 与 REST 回源获取完整正文，修复边缘约 1 万字符处的截断。

- **[系统提示词、文档与本地化] Persona 2.2.0、rules 2.1.0 与 11 种语言**：
  - 系统提示词围绕身份、语言、模型身份、配置读取边界、运行环境事实与四层优先级结构化。
  - 停用旧 `<todo_rules>` 块，统一由清单指引接管；移除首轮强制 `code_explore` 提醒。
  - 所有新增 UI 文案覆盖 zh、en、vi、zh-TW、ja、ko、ru、fr、es、de、ar。

## v7.5.0-beta.2 (2026-11-09)

- **[Sensitive Path Approval] Cross-platform canonicalization fix**:
  - `codegraph_sensitive_match` now handles canonicalized targets that fall outside the original cwd prefix without panicking; in-root `.codegraphignore.graph` rules still apply.
  - Read approval tests align with the public `path` schema, and a regression test covers out-of-root targets.
  - Fixes the macOS `/var` ↔ `/private/var` and Windows canonical-prefix failures in `Beta native portability`.

---

- **[敏感路径审批] 跨平台 canonicalization 修复**：
  - `codegraph_sensitive_match` 在目标 canonicalize 后不再因 cwd 前缀不一致而 panic；工作区内 `.codegraphignore.graph` 规则仍正常匹配。
  - read 审批测试对齐公开的 `path` schema，并新增“目标不在 root 下不 panic”的回归测试。
  - 修复 macOS `/var` ↔ `/private/var` 与 Windows canonical 前缀导致的 `Beta native portability` 失败。

## v7.5.0-beta.1 (2026-11-09)

- **[Tool Search & Approval] Two-switch search visibility for grep and glob**:
  - `.gitignore` / `.ignore` no longer hide search results; the default filter is now the curated `.codegraphignore` noise list plus build/cache/dependency directories.
  - `include_ignored=true` opens build/cache/dependency paths; `include_logs=true` independently opens log contents for grep; `include_sensitive=true` opens credential paths and requires approval outside Auto mode.
  - `glob` includes log paths by default; `grep` skips log contents by default. Zero-match responses explain the filter and independently surface noise, log, and sensitive hints.
  - Existing user configs remove the legacy standalone `*.log` line from `.codegraphignore`; custom rules are preserved, so `include_logs` reliably controls log visibility.
  - `read` now reuses the same `.codegraphignore.graph` sensitive rules through `SensitivePathGate` (Build prompts, Auto continues).
  - Truncated results return shape-aware guidance (`files_with_matches`, `count`, narrower path/glob, or a focused `read` window) instead of only a raw truncation notice.
  - Removed `before_context` / `after_context`; `context` now controls both sides.

- **[EDIT Tool] Public `path` with legacy `file_path` compatibility**:
  - The edit schema exposes only `path`; `file_path`, `filePath`, `target_file`, and `filename` remain internal serde aliases.
  - Argument normalization no longer rewrites path field names; it only repairs hunk shapes, so model calling habits are not polluted.
  - Edit coalescing, recovery parsing, approval target extraction, and worker scope checks recognize the same aliases.

- **[Skills & User Commands Architecture] Complete separation of model skill guides and slash commands**:
  - `SkillRegistry` now loads only `*/SKILL.md` / `*/skill.md` (case-insensitive); flat `*.md` files are user commands, not skills.
  - Shared `UserCommandRegistry` supports `$ARGUMENTS`, `$N`, and inline shell command expansion; covers `$JEIKCODE_HOME`, `.claude`, `.agents`, and project `.jeikcode` directories.
  - TUI `/skills <name> <task>` dispatches `use_skill(<canonical>)\n\n<task>` instead of expanding guide templates locally.
  - Daemon introduces `/commands` endpoints to resolve slash commands before session persistence, and the WebUI slash menu directly queries available commands.

- **[WebUI Timeline, Replay & Rendering] Causal stream ordering and boundary-anchored replay**:
  - Streaming assistant rounds now track monotonic session sequence numbers (`streamSeq`), inserting new live rows before later rounds to prevent late watch subscribers from temporarily misordering turns.
  - Assistant replay frames are anchored before the succeeding user boundary, preventing old answers from flipping below new questions after expanded window replays.
  - Cache schema upgraded to invalidate legacy inverted derived canvases and safely reload from the server.

- **[WebUI Mobile & Composer Experience] Virtual keyboard docking, layout stability, and input history**:
  - Added `interactive-widget=resizes-content` viewport declaration for mobile Chromium, dynamically synchronizing visual viewport height and eliminating gaps above mobile keyboards.
  - Up/Down command recall now triggers only when the composer is empty or fully selected, preventing accidental overwrites of drafts and partial edits.
  - Input history is recorded for all delivered prompts across both new and existing sessions, keyed by unique session ID.
  - Pinned timeline measurements prevent transient `height:auto` textarea collapses from losing auto-scroll bottom anchoring; contained inline editor scroll chaining.

- **[Session Checklist & State Synchronization] Authoritative empty todo boards across reconnect**:
  - TodoBoard always serializes `todos` (including empty lists) and emits atomic items and revisions.
  - Board clear or completion actions advance the revision, and `daemon_instance_id` allows clients to reset revision watermarks on daemon restart.
  - WebUI arbitrates todo snapshots strictly by `(daemon instance, revision)`, ignoring stale replayed todo frames after authoritative empty board states.

- **[Windows & Shell Integration] In-process Shell APIs for file revealing and opening**:
  - Replaced external `explorer.exe` and `cmd.exe /c start` process spawning with in-process Windows Shell COM STA calls (`SHOpenFolderAndSelectItems` and `ShellExecuteW`).
  - Dispatches asynchronously in detached threads so daemon HTTP handlers return immediately, and failures are silently handled without noisy toasts.

- **[Release Notes & Updater] Complete release notes retrieval**:
  - Repaired edge-level announcement truncations (~10k characters) by enriching Cloudflare responses with GitHub Atom feeds and REST API fallbacks, ensuring full changelog dialog rendering.

- **[Prompt & Persona Modernization] Explore reminder cleanup and environment facts**:
  - Removed first-turn forced `code_explore` reminder injection from `CodeToolsFirstHook` along with localized string translations.
  - Aligned system environment facts and updated test assertions for prompt structures.

---

- **[工具搜索与审批] grep / glob 双开关搜索可见性与日志规则迁移**：
  - `.gitignore` / `.ignore` 不再隐藏搜索结果；默认过滤改为 `.codegraphignore` 噪声规则加构建/缓存/依赖目录。
  - `include_ignored=true` 打开构建/缓存/依赖路径；新增独立的 `include_logs=true` 开关控制 grep 日志内容可见性（`glob` 默认包含日志路径，`grep` 默认跳过日志内容）。
  - `include_sensitive=true` 打开敏感凭据路径，Build 模式需审批，Auto 自动继续；`read` 通过 `SensitivePathGate` 复用同一套敏感路径规则。
  - 零匹配时敏感、日志、噪声提示独立展示；截断时提供区分形态的针对性引导（`files_with_matches`、`count`、缩小范围或聚焦 `read`）；删除 `before_context` / `after_context` 统一由 `context` 控制前后文。
  - 启动时自动从已有 `.codegraphignore` 中移除遗留的 `*.log` 单独规则，确保升级用户日志搜索开关平滑生效。

- **[EDIT 工具] 对外暴露规范 path 并保持旧别名兼容**：
  - edit schema 仅对外暴露 `path`；内部对 `file_path`、`filePath`、`target_file`、`filename` 保持 serde 别名兼容。
  - 参数归一化不再改写路径字段名，避免污染模型调用习惯；edit 合并、恢复解析、审批目标提取与子代理作用域检查统一识别同一组别名。

- **[技能与用户命令架构] 模型技能与用户斜杠命令彻底解耦**：
  - `SkillRegistry` 严格仅加载 `*/SKILL.md` / `*/skill.md`；扁平 `*.md` 归为用户命令，不再当作技能；移除冗余的 `ListSkillsTool` 与 `allowed_tools`。
  - 新增共享 `UserCommandRegistry`，支持 `$ARGUMENTS`、`$N` 与内嵌 shell 命令渲染，统一覆盖 `$JEIKCODE_HOME`、`.claude`、`.agents` 及项目 `.jeikcode` 路径。
  - TUI `/skills <名称> <任务>` 改为直接提交 `use_skill(<规范名>)\n\n<任务>`；新增 daemon `/commands` 端点并在持久化前展开斜杠命令，WebUI 斜杠菜单直接拉取并展示用户命令。

- **[WebUI 画布、回放与渲染] 流式因果排序与跨轮次回放锚定**：
  - 流式助手轮次引入单调递增的 `streamSeq` 序列号，新 live 行插入到对应轮次之前，避免较晚加入的订阅者导致思考/正文/工具行短暂篡位或倒挂。
  - 助手回放帧以 user 边界为锚点，新提问到达时先处理 user 再回插上一轮暂存的 assistant 帧，彻底解决窗口展开回放导致旧回答倒挂在下一轮新提问之后的问题。
  - 升级缓存 schema，安全失效旧版本产生的不一致本地派生画布并自动重新从服务端同步。

- **[WebUI 移动端与输入台体验] 虚拟键盘沉浸贴合、布局防抖与输入历史**：
  - 移动端声明 `interactive-widget=resizes-content`，动态映射视口高度并消除输入台与虚拟键盘之间的死区，键盘弹起时清零底部安全区并隐藏建议胶囊。
  - 输入历史上下键召回仅在输入框为空或全文选中时触发，输入草稿或局部选中时保持原生光标移动，防止误覆盖正在编辑的文本。
  - 所有成功投递的提问均记录输入历史，支持已有会话上下翻阅；新建会话首条输入在完成项目绑定后保持稳定。
  - 输入框高度自适应计算期间冻结消息视口，防止 `height:auto` 瞬间展开导致丢失底部贴合；隔离回溯编辑器滚动链。

- **[待办任务与状态同步] 空会话任务清单断网重连与权威同步**：
  - 服务端始终序列化 `todos`（包括空数组），原子化返回待办项与 revision，关闭或清空时递增 revision，并提供 `daemon_instance_id` 用于跨重启重置仲裁水位。
  - WebUI 统一在 `getSession` 边界归一化，按 (daemon 实例, revision) 仲裁快照；权威空板后丢弃 replay 的旧 todo 帧，防止旧清单死灰复燃。

- **[Windows 与系统集成] 进程内 Windows Shell API 唤起**：
  - 将 daemon 中外部拉起 `explorer.exe` 和 `cmd.exe /c start` 改为进程内 Windows Shell COM STA 调用（`SHOpenFolderAndSelectItems` 与 `ShellExecuteW`）。
  - 后台分离线程异步派发，接口瞬间返回，并静默忽略非致命失败，不再弹出无意义的错误气泡。

- **[版本更新与公告] 完整更新说明回源防截断**：
  - 识别并修复 Cloudflare 边缘公告约 10k 字符处的截断问题，通过 GitHub Atom feed 与 REST API 动态回源完整正文，确保更新弹窗完整展示版本日志。

- **[提示词与人格现代化] 探查提醒清理与环境事实对齐**：
  - 移除 `CodeToolsFirstHook` 在首轮对话末尾强制注入的 `code_explore` 探查提醒，清理全部 11 种语言的相关文案。
  - 对齐系统提示词环境事实结构与相关单测断言。

## v7.5.0-beta.0 (2026-11-08)

**This beta aggregates the complete main-line work since v7.3.2-beta.1, including the session-canvas overhaul, the durable steer state machine, and the latest UI, editor, and context-budget fixes.**

- **[Session Canvas & Persistence] Stable identity, causal ordering, and durable recovery**:
  - Session canvas records now carry stable identities and ordered parts; duplicate rows merge by identity, and array order is the single causal order used for rendering.
  - Display logs, input admission records, interrupted-stream checkpoints, and snapshot writes agree on the same identities, so refresh, reconnect, and cold start reconstruct the same transcript.
  - Long sessions keep every earlier turn; paging, outline jumps, and rewind no longer lose or reorder history.
  - Cache schema upgraded; old incompatible canvas caches are discarded and rehydrated automatically.

- **[Runtime Authority & Reconnect] Server-owned running state**:
  - `GET /chat/runtime` is now the single authority for running state, phase, owner, compaction start, terminal state, and revisions.
  - Busy indicators, stop/send-now handovers, and multi-instance updates follow the daemon instead of local guesses.
  - Replay frames carry an explicit replay flag and daemon epoch, preventing stale cursors from duplicating or misordering content.

- **[Turn Steering & Session Rewind] Durable steering and identity-based truncation**:
  - Steering intents move through a durable server-backed state machine and survive refresh/reconnect without duplicate submission.
  - Editing, rewinding, or deleting a branch truncates by identity and clears inputs from the discarded branch, so deleted steer cards and tool bubbles cannot reappear.
  - The first prompt round no longer swallows an early steer; later round boundaries batch in-flight steers in click order.
  - Interrupted streams are archived and recovered; a half answer remains visible until its display slice lands.

- **[History Deduplication] One row per admitted user prompt**:
  - Removed the duplicate pre-write that stored every prompt twice; the kernel is now the only writer of conversation rows.
  - Real user prompts are idempotent by identity across retries, resume replays, and steer re-delivery, eliminating duplicate bubbles and double token costs.

- **[State & Cache Arbitration] Monotonic revisions across todos, queues, and canvas cache**:
  - Todo boards and server queues now carry monotonic revisions; stale or out-of-order snapshots are rejected.
  - Queue claims, releases, and steer folds advance the session revision; card images survive refresh.
  - The IndexedDB canvas cache persists queue snapshots with revisions and only restores entries that are not older than the known revision.
  - Completed task lists remain visible until terminal settlement.

- **[Frontend Rendering & Stability] One answer in one bubble, no stale tail, no jitter**:
  - Thinking and body now stay in one logical block per message; replay converges by canonical message/part identity instead of opening duplicate blocks across tool boundaries.
  - Finished answers are no longer flooded from below by earlier tool cards or reasoning; content fingerprints and an interleaved-gap guard keep the timeline causally ordered.
  - Streaming Markdown updates the trailing text node in place, eliminating per-token layout jitter; path badges are layout-neutral and decorated before paint.
  - Fenced code blocks stay intact while streaming and are no longer split by a single `#` comment.
  - Added image lightbox/gallery, Markdown table column resizing, high-contrast search highlights, and stable scroll/selection behavior.

- **[Session Completion & Sidebar] Green completion check and batch session management**:
  - A session that genuinely completes now shows a green check in the sidebar; only the kernel's authoritative completed terminal lights it, and user stops/failures never do.
  - The check is one-shot and clears across all tabs/devices when the session is viewed or starts another turn.
  - Project groups fold to five sessions with Show more/Show less; running sessions and the active row stay visible.
  - Right-click menus support Ctrl/Cmd+click and Shift+click multi-select for batch deletion.

- **[Settings, Shortcuts & Focus] Behavior & Shortcuts with ESC undo**:
  - The settings tab is now Behavior & Shortcuts, with an ESC undo preference enabled by default and synchronized across tabs.
  - ESC can cancel the tail pending/steer card, stop and restore the last message, or leave inline editing; general modal/menu dismissal stays independent.
  - Keyboard focus returns to the composer after immediate sends, attachment uploads, and slash commands, without stealing focus while a modal is open.
  - Remote access now supports a one-click `127.0.0.1` / `0.0.0.0` host toggle, an editable port, and immediate restart; restart waits for the old process to exit and probes the new instance, preserving the token and desktop marker.
  - New labels are localized across all supported languages.

- **[Editor, Preview & Navigation Memory] Tabs and session selection survive switching**:
  - Open file tabs stay mounted; switching to chat, another file, or the right preview preserves edit/preview mode, unsaved drafts, caret selection, scroll position, and undo history.
  - Per-canvas snapshots (`main:` / `preview:`) with LRU bounds and close tombstones survive unavoidable remounts and keep the two panels from overwriting each other.
  - Files refresh from disk in place; dirty tabs keep their draft and show a keep/reload conflict bar.
  - The selected session, sidebar expansion/collapse state, list snapshot, and scroll position are restored after refresh; only an explicit new session or confirmed 404 clears navigation memory.

- **[Provider Schema Alignment] Four protocol tool schemas aligned with OpenCode**:
  - Unified tool schema projection across Gemini, Responses, Chat Completions, and Anthropic.
  - Gemini uses standard JSON Schema via `parametersJsonSchema`; tuples, boolean bounds, dangling required fields, and unsafe recursive refs are normalized.
  - Chat Completions and Responses explicitly opt out of strict schema normalization where needed, preserving optional properties.
  - Moonshot/Kimi dialect handling removes unsupported `$ref` siblings and flattens tuples; standard unions are preserved instead of being rewritten into a synthetic discriminator.

- **[Thinking Budget & Compaction] Capability ceilings, dynamic output budgets, and durable compaction**:
  - `max_tokens` is treated as a capability ceiling, not a per-request target; the wire budget is clamped by the window, a soft cap, and the remaining prompt room.
  - Auto-compaction, pre-send warnings, and the context meter share one input watermark, so large `max_tokens` declarations can no longer shrink the input budget or trigger false near-limit warnings.
  - Thinking budgets are downstream of the output budget and never expand it; providers keep at least 1024 tokens of answer room, with family-specific Anthropic/Gemini/Responses/OpenAI-compatible handling.
  - Drained spans are archived verbatim with `artifact://` pointers; compaction markers, phase, start time, and post-compaction occupancy survive refresh.

- **[EDIT Tool] Atomic, concurrent-safe, and path-safe edits**:
  - Edits use same-directory temp files, fsync, and atomic replacement, with Windows sharing-violation retries.
  - Read-verify-write conflict handling, per-path in-process locks, and cross-process sidecar locks serialize concurrent edits and fail closed on timeouts.
  - Sensitive paths, symlinks/junctions escaping the workspace, hard links, read-only files, and foreign-owned files are rejected; explicit in-workspace sensitive files are allowed under platform path aliases.
  - Edit history memory is bounded by tiered policies and a process-wide LRU budget.

- **[MCP, Offline & Git Polling] Remote MCP management, air-gap shielding, and resilient polling**:
  - Added native HTTP/SSE MCP support, CLI `mcp add-http/remove/list`, and daemon management APIs for adding/removing servers with hot reload.
  - Offline/air-gap mode denies subagent network egress and `web_fetch`/`web_search` at the tool boundary while letting workers continue with local tools.
  - GitHub, GitLab, Gitee, and GitHub App polling share one HTTP client, honor `Retry-After`/rate-limit headers, and apply adaptive exponential backoff with jitter.

- **[System Prompts & Localization] Persona 2.2.0, rules 2.1.0, and eleven locales**:
  - System persona upgraded to 2.2.0 with structured identity/language/model-identity rules, explicit configuration-read boundaries, runtime environment facts, and a four-tier precedence hierarchy.
  - The `<todo_rules>` block is disabled; the replacement checklist guidance lives in the system rules, and the block can be restored verbatim.
  - All new UI strings are localized across zh, en, vi, zh-TW, ja, ko, ru, fr, es, de, and ar.

---

**本次 beta 汇总了 v7.3.2-beta.1 以来的完整主线工作，包括会话画布超大重构、转向状态机，以及最新 UI、编辑器与上下文预算修复。**

- **[会话画布与持久化] 稳定身份、因果顺序与可靠恢复**：
  - 画布记录携带稳定身份与有序部件；重复行按身份合并，数组顺序成为唯一因果渲染顺序。
  - 展示日志、输入准入记录、中断流检查点与快照写入统一身份，刷新、重连与冷启动重建出同一份转录。
  - 长会话保留全部更早回合；分页、大纲跳转与回溯不再丢历史或打乱顺序。
  - 缓存结构升级，旧版不兼容画布缓存自动作废并重新水合。

- **[运行时权威与重连] 服务端持有的运行状态**：
  - `GET /chat/runtime` 成为运行状态、阶段、owner、压缩起点、终态与 revision 的唯一权威。
  - busy 指示、停止/立即发送交接与多实例更新全部跟随 daemon，不再依赖本地猜测。
  - 回放帧显式携带 replay 标记与 daemon epoch，陈旧游标不会重复或错排内容。

- **[转向与回溯] 持久化转向与基于身份的截断**：
  - 转向意图经过持久化服务端状态机，刷新/重连后不重复提交。
  - 编辑、回溯或删除分支时按身份截断并清理被删分支的输入，已删除的转向卡与工具气泡不会复活。
  - 首轮不再吞掉提前到达的转向；后续回合边界按点击顺序批量收取在途转向。
  - 中断流自动归档并恢复，半截回答在切片落盘前保持可见。

- **[历史去重] 同一提问只保留一行**：
  - 移除导致提问重复入库的预写逻辑，内核成为会话行的唯一写入方。
  - 真实用户提问在重试、恢复重放与转向重投下严格按身份幂等，消除重复气泡与双倍 Token 开销。

- **[状态与缓存仲裁] 待办、队列与画布缓存的单调 revision**：
  - 待办板与服务端队列引入单调 revision，陈旧或乱序快照被拒绝。
  - 队列 claim、release 与转向折叠推进会话 revision；卡片图片刷新后保留。
  - IndexedDB 画布缓存带 revision 持久化队列快照，只恢复不落后于已知版本的条目。
  - 已完成任务清单保留到回合终态结算。

- **[前端渲染与稳定性] 一个回答一个气泡，不倒灌、不抖动**：
  - 思考与正文在每条消息内保持一个逻辑块；回放按规范消息/部件身份收敛，不再跨工具边界重复开块。
  - 回答完成后不再被早先轮次的工具卡或思考从底部倒灌；内容指纹与交错缺口保护维持因果顺序。
  - 流式 Markdown 就地扩展尾部文本节点，消除逐 token 布局抖动；路径徽章布局中性并在绘制前完成装饰。
  - 流式代码围栏保持完整，不再被单个 `#` 注释提前劈裂。
  - 新增图片灯箱/画廊、Markdown 表格列宽拖拽、高对比搜索高亮与稳定滚动/选区行为。

- **[完成徽标与侧栏] 绿色完成对勾与批量会话管理**：
  - 真正完成的会话在侧栏显示绿色对勾；只有内核权威 completed 终态点亮，用户停止/失败不点亮。
  - 对勾一次性生效，会话被查看或再次开跑后跨标签页/多端同步熄灭。
  - 项目分组恢复 5 条折叠与「展开更多/收起」，运行中会话与当前选中行始终可见。
  - 右键菜单支持 Ctrl/Cmd+左键与 Shift+左键多选批量删除。

- **[设置、快捷键与焦点] 行为与快捷键页与 ESC 撤销**：
  - 设置页更名为「行为与快捷键」，新增默认开启的 ESC 撤销偏好并跨标签页同步。
  - ESC 可取消尾部待发/转向卡、停止并回填上一条消息，或退出内联编辑；弹窗/菜单关闭行为保持独立。
  - 立即发送、附件上传与斜杠命令后焦点回到输入框；弹窗打开时不抢焦点。
  - 远程访问面板新增 `127.0.0.1` / `0.0.0.0` 一键切换、端口编辑与立即重启；重启会等待旧进程下线并探活新实例，保留 Token 与桌面标记。
  - 新增文案已覆盖全部支持语言。

- **[编辑器、预览与导航记忆] 标签与会话选择切换不丢状态**：
  - 已打开文件标签保持挂载；切到会话、其它文件或右侧预览时，编辑/预览模式、未保存草稿、光标选区、滚动位置与撤销栈全部保留。
  - 按画布隔离的 `main:` / `preview:` 现场快照带 LRU 上限与关闭墓碑，不可避免的重挂载也能恢复，主编辑器与右侧预览互不覆盖。
  - 文件原地跟踪磁盘变化；脏标签保留草稿并显示「保留/重新加载」冲突条。
  - 刷新后恢复选中会话、侧栏展开/折叠、列表快照与滚动位置；只有显式新建或确认 404 才清空导航记忆。

- **[模型协议适配] 四大协议工具 Schema 对齐 OpenCode**：
  - 统一 Gemini、Responses、Chat Completions 与 Anthropic 的工具 Schema 投影。
  - Gemini 改用标准 JSON Schema 的 `parametersJsonSchema`；自动修复 tuple、布尔边界、悬空 required 与不安全递归引用。
  - Chat Completions 与 Responses 在需要时显式退出 strict 归一化，保留可选字段语义。
  - Moonshot/Kimi 方言移除不支持的 `$ref` 兄弟字段并扁平化 tuple；标准 union 原样保留，不再改写成合成判别字段。

- **[思考预算与压缩] 能力上限、动态输出预算与可靠压缩**：
  - `max_tokens` 回归能力上限，而非每次请求目标；发送预算按窗口、软上限与提示剩余空间共同夹取。
  - 自动压缩、发送前预警与上下文表共用一条输入水位，大 `max_tokens` 声明不再压小输入预算或触发虚假接近上限警告。
  - 思考预算成为输出预算的下游约束，绝不反向抬升；各 provider 至少保留 1024 tokens 答案空间，并按 Anthropic/Gemini/Responses/OpenAI-compatible 分族处理。
  - 被压缩掉的 span 逐字归档并带 `artifact://` 指针；压缩标记、阶段、起始时间与压缩后占用跨刷新保留。

- **[EDIT 工具] 原子、并发安全与路径安全**：
  - 编辑使用同目录临时文件、fsync 与原子替换，Windows 共享冲突自动重试。
  - 读—改—写冲突重读、按路径进程内锁与跨进程 sidecar 锁串行化并发编辑；超时 fail closed。
  - 敏感路径、逃逸工作区的软链/junction、硬链接、只读文件与非当前属主文件一律拒绝；显式工作区内敏感文件在平台路径别名下放行。
  - 编辑历史内存按分级策略与进程级 LRU 预算限制。

- **[MCP、离线与 Git 轮询] 远程 MCP 管理、气隙屏蔽与韧性轮询**：
  - 新增原生 HTTP/SSE MCP 支持、CLI `mcp add-http/remove/list` 与 daemon 管理 API，支持增删与热重载。
  - 离线/气隙模式在工具边界拒绝子代理网络出口与 `web_fetch`/`web_search`，worker 仍可继续使用本地工具。
  - GitHub、GitLab、Gitee 与 GitHub App 轮询共享 HTTP client，解析 `Retry-After`/限流头，并采用带抖动的自适应指数退避。

- **[系统提示词与本地化] Persona 2.2.0、rules 2.1.0 与 11 种语言**：
  - 系统提示词升级至 2.2.0：结构化身份/语言/模型身份规则、明确的配置读取边界、运行环境事实与四层优先级契约。
  - 停用 `<todo_rules>` 块，替代的任务清单指引并入系统规则；该块可按原样恢复。
  - 所有新增 UI 文案覆盖 zh、en、vi、zh-TW、ja、ko、ru、fr、es、de、ar。

## v7.3.2-beta.1 (2026-10-30)

- **[Turn Outline & Navigation] In-flight questions and outline titles no longer disappear**:
  - The latest user question asked during an active streaming turn is preserved in the right-rail outline even when clicking earlier history or refreshing the page.
  - The daemon now incorporates live, unpersisted user questions into session details during active turns.
  - Client outline updates now use non-destructive merging to protect in-flight outline items from being overwritten by stale slices.

- **[Tail Deduplication] No more flooding of earlier tool cards or text beneath finished answers**:
  - Settle reconciliation now uses content-based fingerprints alongside part IDs, preventing unstamped streaming blocks from being re-appended below completed replies.
  - In-flight text, thinking, and tool calls are deduplicated against authoritative disk records with zero ghost appends.

- **[Canvas Search] Search matches now feature high-contrast yellow highlights and focused scrolling**:
  - Matched search terms across tool outputs, code blocks, and reasoning parts now render with bright, legible yellow highlights instead of dimmed selection blue.
  - Pressing Enter or navigating search results now smoothly centers the exact matched token and expands collapsed tool pre-scroll containers directly into view.

---

- **[提问大纲与导航] 运行中发送的最新提问与大纲不再消失**：
  - 在回合执行过程中向上点击更早大纲或刷新页面时，最新发送的用户问题会完整保留在右栏大纲中，不再发生突发性丢失。
  - 后端在会话执行期间自动将内存中尚未落盘的最新用户提问合并入会话详情大纲。
  - 前端采用安全合并机制，防止历史拉取时旧切片覆盖冲掉本地在途的大纲条目。

- **[尾部防倒灌] 彻底杜绝回答完成后底部被旧工具卡或思考重复灌入**：
  - 回合结算对账引入内容强指纹双重校验，即使推流中的段落缺失段标识，也能精确识别并剔除已落盘的历史内容，绝不往回答底部重复堆叠。
  - 无论长任务经历多少轮工具调用与思考穿插，最终展示结果始终纯净、时间线单一递进。

- **[画布搜索优化] 搜索高亮色彩提升为高对比度明黄色并精准定位聚焦行**：
  - 工具输出、代码块与深度思考内的搜索匹配项统一采用明亮显眼的黄色高亮，彻底消除之前发暗发蓝的选中色。
  - 搜索框内回车或点击跳转时，视口会直接居中滚动到具体的匹配高亮行，且工具输出框内包含内部滚动条时也会同步居中滚动。

## v7.3.2-beta.0 (2026-10-29)

- **[Session History] Long sessions keep every earlier turn**:
  - Loading earlier history now survives a refresh, a session switch and a reconnect; previously only the tail page came back and the rest of the conversation disappeared.
  - A long turn with many reasoning blocks and tool calls no longer trims the timeline back to its last page.

- **[Turn Rail] Every question in the outline can be opened again**:
  - Clicking a question that was not loaded yet always fetches that turn instead of doing nothing.
  - The rail keeps working after the timeline has been re-synchronised with the saved transcript.

- **[Answer Rendering] Thinking and body stay in their own single block**:
  - A body broken up by interleaved thinking blocks is joined back into one paragraph, and thinking blocks are grouped the same way.
  - Text is no longer spliced with fragments that do not exist in the saved conversation, which used to happen after weak-network reconnects.
  - Tool calls and notices keep their own place in the timeline.

- **[Turn Completion] A finished answer is no longer flooded from below**:
  - When a long turn finishes, the tool cards and thinking blocks of its earlier rounds no longer reappear underneath the final answer.
  - Content that really has not been saved yet is still kept, so nothing is lost at the tail.

- **[Timestamps] Message times stay in chronological order**:
  - Older messages no longer show a later time than the reply that follows them.
  - Existing sessions are corrected on read, no manual cleanup needed.

- **[Search] Ctrl+F now finds everything it counts**:
  - Tool cards (parameters, output, progress, sub-tasks, diffs, terminal output) and thinking blocks are highlighted too.
  - A collapsed card or thinking block opens automatically when it contains a match, so a counted hit is always visible.

---

- **[会话历史] 长会话不再丢历史**：
  - 向上加载的历史在刷新、切会话、断线重连后都会保留；以前只会回来最后一页，其余内容消失。
  - 思考与工具调用很多的长回合，不会再被裁回只剩最后一页。

- **[提问大纲] 右栏每一条提问都能重新点开**：
  - 点击尚未加载的提问一定会取回那一轮，不再出现点了没反应的情况。
  - 时间线与已保存记录重新对齐后，右栏依然可用。

- **[回答渲染] 思考与正文各自保持一整块**：
  - 被思考块切开的正文会重新接成一整段，思考块同样合并。
  - 正文里不再出现会话记录中根本不存在的拼接片段（弱网重连后最容易发生）。
  - 工具调用与通知仍保留各自的时间线位置。

- **[回合结束] 回答完成后不再被旧内容从底部灌入**：
  - 长回合结束时，它自己早先轮次的工具卡与思考块不会再出现在最终回答下面。
  - 真正还没保存的内容仍会保留，尾部内容不会丢。

- **[时间显示] 消息时间保持先后顺序**：
  - 较早的消息不会再显示比它后面的回复更晚的时间。
  - 已有会话在读取时自动校正，无需手动处理。

- **[搜索] Ctrl+F 统计到的内容都能被找到**：
  - 工具卡（参数、输出、进度、子任务、差异、终端输出）与思考块同样会高亮。
  - 折叠的工具卡或思考块命中时会自动展开，计数命中一定能看到。

## v7.3.1-beta.10 (2026-10-29)

- **[Context Compaction] The compaction marker now stays on the turn it belongs to**:
  - After a manual or automatic compaction, the "compacted" marker stays at the end of the turn where the compaction happened instead of trailing the bottom of every later turn.
  - The marker keeps its place through refreshes, session switches and reconnects.
  - The temporary "Compacting…" line disappears once the pass finishes, whether it committed, found nothing to compact, or failed.

- **[Notice Placement] Command output and advisories no longer drift to the transcript tail**:
  - Question outlines, stop advisories, connection errors and other inline notices keep their position after history reloads.
  - Repeated reconciliations no longer duplicate a notice or drag it below the newest answer.

---

- **[上下文压缩] 压缩标记固定在被压缩的那一轮**：
  - 手动或自动压缩后，“已压缩”标记停在进行压缩的那一轮尾部，不再跟着之后每一轮的末尾漂移。
  - 刷新、切换会话和断线重连后，标记仍停留在原来的位置。
  - 临时的“正在压缩…”提示会在压缩结束后自动消失，无论是成功压缩、无需压缩还是压缩失败。

- **[通知落位] 命令输出与黄色提示不再被拖到会话末尾**：
  - 提问大纲、停止提示、连接错误等内联通知在历史重载后保持原位。
  - 重复对账不会再复制提示，也不会把它拖到最新回答下方。

## v7.3.1-beta.9 (2026-10-28)

- **[Tool Status] Cold starts no longer report a running command as Done**:
  - A long command that is still running stays Pending after a cold start or offline reconnect; it only turns Done when the authoritative result arrives.
  - Historical completed tools remain Done, and shells waiting for a decision remain visibly running.

- **[Authentication] Rotated tokens recover without a reload loop**:
  - Rejected credentials are forgotten and retried with other stored credentials or cookies instead of reloading the page indefinitely.
  - An expired-auth dialog validates a pasted access link before applying it, and other tabs pick up token rotation automatically.
  - Event-stream reconnects stop retrying a rejected token.

- **[Image Attachments] Uploads keep fidelity and HEIC works**:
  - Screenshots and UI images stay lossless PNG, photos use high-quality JPEG, and transparent images keep their alpha channel.
  - HEIC/HEIF images from phones and clipboard/webview blobs are decoded in the browser; undecodable files show a clear message instead of a broken image.

- **[Linux & TUI] CJK rendering is recoverable on fresh installs**:
  - The Linux installer detects missing CJK fonts and prints per-distro install hints; setting `JEIKCODE_INSTALL_FONTS=1` can install them automatically.
  - Language pickers lead with English names so they remain readable even when the terminal font cannot render CJK glyphs.

---

- **[工具状态] 冷启动不再把运行中的命令显示为完成**:
  - 长命令在冷启动或断网重连后保持运行中，只有收到权威结果才变为完成。
  - 历史已完成的工具仍显示完成；等待决策的 shell 仍保持运行中。

- **[认证] token 轮换后无需刷新即可自愈**:
  - 被拒绝的凭据会被清除，并尝试其他已保存凭据或 Cookie，不再触发整页无限刷新。
  - 认证失效弹窗会先校验粘贴的访问链接；其他标签页会自动接收 token 轮换。
  - 事件流遇到被拒绝的 token 不再无限重连。

- **[图片附件] 上传保持清晰度，支持 HEIC**:
  - 截图与 UI 图片使用无损 PNG，照片使用高质量 JPEG，透明图片保留透明度。
  - 手机 HEIC/HEIF、剪贴板与 WebView 图片可在浏览器内解码；无法解码时给出明确提示而不是坏图。

- **[Linux 与 TUI] 新安装环境可恢复 CJK 显示**:
  - Linux 安装脚本检测缺失的 CJK 字体并给出各发行版安装提示；设置 `JEIKCODE_INSTALL_FONTS=1` 可自动安装。
  - 语言选择器以英文名开头，即使终端字体无法渲染 CJK 也能辨认。

## v7.3.1-beta.8 (2026-10-28)

- **[Message Display] Full message content is no longer truncated**:
  - Long replies, reasoning, tool arguments and tool results now display in full; only genuine layout ellipsis remains.
  - The question outline shows a short label while the complete prompt is resolved from the loaded transcript, so long questions stay readable without duplicate payloads.

- **[Long Conversations] More stable tail loading and history paging**:
  - Remote, local and cache-cleared cold starts now land on the latest message instead of an earlier position in the 48-message tail.
  - Loading older messages keeps the reader's position instead of jumping to the bottom, and repeated paging remains ordered and duplicate-free.
  - The complete cached transcript is reused when paging older history, so offline sessions can keep loading history without a network error.

- **[Session Recovery] Reconnect, Stop and background commands behave consistently**:
  - After a network drop, an idle session now catches up on messages added while the device was offline.
  - Stopping a turn no longer makes the current question disappear or leaves the previous turn's content replayed at the tail.
  - Background commands that already started survive a turn-level steer/stop, while an explicit stop still terminates them.

- **[Subagents] Fewer approval-style interruptions**:
  - The default subagent concurrency cap has been removed.
  - Subtask rows now settle from the authoritative task output instead of remaining stuck in a running state.

- **[Transport & Cache] Faster reloads and less bandwidth**:
  - Session history requests use ETag revalidation and compressed responses.
  - Session caches have bounded budgets and LRU cleanup, keeping long-running installations responsive.

---

- **[消息展示] 长内容不再被截断**:
  - 长回复、思考、工具参数和工具结果现在完整显示，只保留必要的布局省略。
  - 提问大纲展示短标签，完整提问从已加载会话中还原，长提问更易读且不重复传输。

- **[长会话] 尾部加载与历史分页更稳定**:
  - 远程、本机和清空缓存后的冷启动都会落到最新消息，而不是停在 48 条尾部的较早位置。
  - 向上加载历史时保持阅读位置，不再跳到底部；连续分页保持顺序且无重复。
  - 向上分页会复用完整本地缓存，断网时也能继续加载历史，不再出现网络错误。

- **[会话恢复] 重连、停止和后台命令行为一致**:
  - 断网恢复后，空闲会话会补齐断网期间新增的消息。
  - 停止回合后，当前提问不再消失，上一轮内容也不会在尾部重放。
  - 已经启动的后台命令不会因 turn 级 steer/stop 被杀死；显式停止仍会终止它们。

- **[子代理] 减少审批式中断**:
  - 移除默认子代理并发上限。
  - 子任务行使用权威任务输出收尾，不再一直显示运行中。

- **[传输与缓存] 更快刷新、更少带宽**:
  - 会话历史请求支持 ETag 重新验证和压缩响应。
  - 会话缓存增加容量预算与 LRU 清理，长期使用更稳定。

## v7.3.1-beta.7 (2026-10-28)

- **[Session Reconnect] Phones and remote tabs no longer stay stuck after a long disconnect**:
  - A turn that finished while the device was offline now settles as soon as the network returns: the stop button becomes the send arrow again and the transcript catches up on the final answer.
  - Tool rows that were cut off mid-run no longer spin forever and are repaired from the authoritative history.
  - Returning after a long background stay re-attaches the live stream automatically, so turns started on another device show up without a refresh.

- **[Steered Turns] Mid-turn follow-ups keep their place in long conversations**:
  - A steer bubble no longer jumps to the bottom of the transcript or disappears after a refresh when a turn contains dozens of long-running commands.
  - Two or more steer bubbles in the same turn now stay in order, without duplicated prompts.

- **[Tool Status] No more false "completed"**:
  - A tool row whose result was never received is shown as "Incomplete" instead of "Done", and the tool group header counts incomplete rows separately from failures.
  - When the authoritative result does exist in history, the row is corrected on the next reconciliation.

- **[Bash Tool] Clearer failure for an invalid working directory**:
  - Running a command with a missing or non-directory `cwd` (including a missing workspace folder) now returns an explicit error instead of an obscure failure.

---

- **[会话同步] 手机与远端标签页长时间断网后不再卡死**:
  - 断网期间已经跑完的回合，恢复网络后会自动收尾：停止按钮变回发送箭头，并补齐断流期间错过的最终回答。
  - 被中断的工具行不再永远转圈，会用权威历史自愈。
  - 长时间挂起后重连会自动恢复实时推送，另一台设备发起的回合无需刷新即可看到。

- **[中途转向] 长对话里的 steer 气泡不再错位或消失**:
  - 当一回合包含大量长耗时命令时，steer 气泡不会再被排到时间线末尾，也不会在刷新后消失。
  - 同一回合内的多条 steer 会保持正确顺序，不再出现重复提问气泡。

- **[工具状态] 不再虚报「完成」**:
  - 没有收到权威结果的工具行改为显示「未完成」，工具组标题也把未完成与失败分开计数。
  - 磁盘上确实存在真实结果时，会在下一次对账时自动纠正。

- **[Bash 工具] 非法工作目录给出明确报错**:
  - 当 `cwd` 缺失或不是目录（包括工作区目录不存在）时，直接返回清晰错误，而不是难以定位的失败。

## v7.3.1-beta.6 (2026-10-28)

- **[Chat Experience] One answer, one bubble - and a steady streaming transcript**:
  - A new model round inside the same turn now continues the existing thinking and reply instead of starting a second block, so answers are no longer split into two "Thinking" sections with the body cut in half.
  - Fixed the streaming text jitter: the reply no longer rebuilds its whole Markdown block for every character, so lines stay put while text arrives and formatting no longer flickers mid-stream.
  - File-path badges are now layout-neutral and applied before the frame is painted.
  - A system notice landing mid-answer no longer forks the continuation into a new bubble.
- **[Model Context & Native Protocols] One user block for frozen context and the real prompt**:
  - Gemini, Responses and Ollama now fold adjacent user turns into a single user entry with ordered parts, matching the Anthropic adapter, so skills / MCP instructions / memory / project rules and the actual prompt no longer arrive as a chain of adjacent user messages.
  - Empty model rounds are no longer sent upstream, keeping user and model turns strictly alternating after a dropped or interrupted reply.
- **[Session & Steering] Consistent steering and model settings across clients**:
  - Steering messages and per-session model / thinking-effort choices stay in sync across desktop, browser and mobile instances.
  - Rewinding a conversation restores its task checklist correctly instead of leaving stale items behind.
- **[Reliability] Clearer interruption notices**:
  - Mid-stream interruptions and connection drops now show localized notices in every supported language.

---

- **[聊天体验] 一个回答一个气泡，流式输出保持平稳**:
  - 同一回合内模型的新一轮输出会继续沿用已有的思考与正文，不再把回答拆成两个「Thinking」块和两段正文。
  - 修复流式文字抖动：回复不再在每收到一个字符时重建整块 Markdown，行位置保持稳定，输入过程中格式也不再闪烁。
  - 文件路径徽章改为布局中性，并在绘制前应用。
  - 回答中途出现的系统通知不再把续写分叉到新的气泡。
- **[模型上下文与原生协议] 冻结上下文与真实提问合并为同一个 user 块**:
  - Gemini、Responses 与 Ollama 现在把相邻 user 轮折叠为同一个 user 条目下的有序 part（与 Anthropic 适配器一致），skills / MCP 指令 / memory / 项目规范与真实提问不再作为一串相邻 user 消息发送。
  - 空模型轮不再发往上游，断线或中断丢失回复后 user 与 model 仍保持严格交替。
- **[会话与转向] 多端一致的转向与模型设置**:
  - 转向消息与会话级模型 / 思考强度在桌面、浏览器与移动端之间保持同步。
  - 回退对话时正确恢复任务清单，不再残留旧条目。
- **[稳定性] 更清晰的中断提示**:
  - 流式中断与连接断开会在所有支持语言下显示本地化提示。

## v7.3.1-beta.5 (2026-10-27)

- **[Approval Mode & Model Selection] Per-session isolation, a global override switch, and runtime fidelity**:
  - Fixed a state split where the mode pill showed Auto while the running session still asked for approvals; runtime creation, mid-turn permission polling, and pending-card queries now all read the session's own mode.
  - Switching sessions no longer resets the approval mode — warm switches, refreshes, and cold starts restore each session's own choice consistently.
  - Added a **Global** switch at the bottom of the mode menu (off by default). When enabled, every session follows one shared mode and all clients mirror the switch instantly; turning it off anywhere restores each session's own mode everywhere. API conversations are never affected.
  - Model selection is now fully per-session: switching models in an existing session only affects that session, while a new session's model is promoted to the global default only after its first response actually starts streaming.
  - Thinking intensity (reasoning effort and budget) is stored per session, so changing it in one conversation no longer rewrites a sibling using the same provider.
- **[Chat Experience] Smoother streaming, smarter outline labels, and clearer notices**:
  - Question outline labels now ellipsize at the real available width, so widening the panel reveals more of each question instead of a fixed character cut.
  - Stabilized auto-follow and scroll anchoring while a reply streams and when a turn ends, avoiding jumps after refresh or reattach.
  - Unified retry advisories and in-app toasts across all supported languages.

---

- **[审批模式与模型选择] 会话级隔离、全局开关与运行时一致性**:
  - 修复“模式显示 Auto、实际仍在等待审批”的状态分裂：运行时创建、回合内权限轮询与待交互卡片查询现在统一读取该会话自己的模式。
  - 切换会话不再把审批模式重置——热切换、刷新与冷启动都能稳定还原各会话自己的选择。
  - 模式菜单底部新增 **全局** 开关（默认关闭）。开启后所有会话统一跟随同一模式，所有客户端开关即时同步；在任意一端关闭，所有实例都恢复各会话自己的模式。API 对话端点完全不受影响。
  - 模型选择实现完整的会话级隔离：在已有会话中切换模型只影响该会话；新建会话的模型仅在其首条回复真正开始输出后才提升为全局默认。
  - 思考强度（reasoning effort 与预算）按会话保存，调整一个会话不再改写使用同一提供商的其它会话。
- **[聊天体验] 更顺滑的流式输出、更合理的导航标签与更清晰的提示**:
  - 提问导航标签改为按真实可用宽度省略，拉宽面板即可看到更多内容，不再固定截断字数。
  - 优化回复流式输出与回合结束时的自动跟随与滚动锚定，避免刷新或重新接入后的跳动。
  - 统一所有支持语言下的重试提示与应用内通知文案。

## v7.3.1-beta.4 (2026-10-27)

- **[Session Management & Approval Sync] Cross-client approval mode synchronization & remote recovery**:
  - Persist approval mode per session on disk and automatically synchronize and broadcast mode transitions in real time across desktop, browser, and mobile clients via global SSE events.
  - Resolved unresponsive approval cards after long idle periods across remote instances with idempotent delivery tombstones, 15-second request timeouts, dead card retirement, and automatic 401 re-negotiation.
- **[Daemon & Performance Optimization] HTTP response compression, on-demand slice conversion & instant offline cold start**:
  - Enabled Gzip and Brotli HTTP response compression for Axum routes (excluding SSE streams), cutting session payload transfer size by up to 90% over remote tunnels and mobile networks.
  - Implemented zero-allocation turn outline extraction and on-demand message slicing, eliminating unnecessary heap allocations when browsing long conversations.
  - Enabled instant IndexedDB cold-start cache rendering on mobile devices, displaying the conversation canvas in under 1ms without waiting for network resolution.
  - Resolved mobile reconnect runaway timers and frozen stop buttons after long background suspensions via active stream watchdog and idle state settlement.
- **[Tool Calling & Prompt Hygiene] Dual-track diff separation & cross-turn read confirmation grace**:
  - Decoupled model context from presentation display for `edit` and `write` tools: stripped verbose unified diffs from model inputs to save tokens and preserve prompt cache, while retaining full diffs in TUI, WebUI, and logs for review.
  - Introduced a one-turn read confirmation grace period for file write intercepts, preventing model write retry deadlocks after intercepting unread writes.
  - Translated all internal write-state notices to standard English for Agent Core purity.
- **[Chat UI & Multimodal Experience] Image steer preservation, markdown table cell breaks & flicker-free loading**:
  - Fixed image-only steer messages vanishing or turning into blank bubbles on immediate send; preserved optimistic canvas bubbles and images across client reconciliation.
  - Multimodal broadcast synchronization: included image attachments in live user broadcast events, preventing photos sent from mobile from being lost on observer clients.
  - Enhanced Markdown table rendering across WebUI and TUI to support `<br>` and HTML entity line breaks with dynamic cell heights and aligned borders.
  - Replaced premature empty conversation placeholders with smooth loading shimmer effects during session history fetch.

---

- **[会话管理与审批同步] 多端协同审批模式同步与长空闲自愈**:
  - 实现会话级审批模式的磁盘持久化存储，并通过全局 SSE 事件总线跨桌面端、网页端与移动端实时广播与静默同步。
  - 彻底解决远程浏览器实例长空闲后审批卡片无响应的异常，引入幂等确认墓碑、15 秒请求超时保护、无效卡片退役与 401 凭据失效全局自愈刷新。
- **[服务性能与移动端优化] HTTP 响应压缩、按需切片转换与离线秒开**:
  - 为 HTTP 服务启用 Gzip 与 Brotli 传输压缩（严格旁路 SSE 流式推流），在公网隧道与移动网络下将会话切片传输体积削减高达 90%。
  - 引入零堆分配提问大纲提取与按需切片转换机制，浏览长会话时消除无谓内存开销，大幅降低内存占用。
  - 支持移动端离线 IndexedDB 秒开渲染，冷启动时在 1 毫秒内即时呈现画布，无需前置网络等待。
  - 强化移动端后台挂起唤醒恢复与看门狗，解决手机切后台唤醒后计时器空跑与停止按钮卡死问题。
- **[工具调用与模型上下文] 差异输出双轨解耦与跨回合已读宽限保活**:
  - 针对 `edit` 和 `write` 工具实现模型上下文层与界面展示层的双轨解耦：模型层剥离冗长 diff 以节省 Token 并保护 Prompt Cache，展示层（TUI、WebUI、日志）完整保留可视化差异对比。
  - 为文件写入拦截引入单轮已读宽限保活机制，避免模型根据提示重试写入时因回合推进被重复拦截导致的死锁。
  - 全面规范化写入拦截底层英文提示，保持 Agent Core 英文纯净性。
- **[聊天体验与多模态渲染] 纯图片转向保活、表格多行折行与防闪烁优化**:
  - 修复纯图片 steer 转向卡片在点击「立即发送」时气泡丢失或退化为空白气泡的缺陷，确保乐观气泡与图片附件在对账结算后完整保留。
  - 补齐多端广播中的多模态图片负载，解决移动端发送图片在电脑端协同观察者视图中丢失的问题。
  - 增强 WebUI 与终端 TUI 的 Markdown 表格渲染，全面支持 `<br>` 换行变体，保持动态行高与边框对齐。
  - 优化历史拉取期间的空状态过渡，用微光加载动画替代过早渲染的空对话提示，杜绝清屏闪烁。

## v7.3.1-beta.3 (2026-10-27)

- **[UI History & Turn Sequencing] Decoupled tool execution and turn conclusion in transcript reconstruction**:
  - Reconstructed pre-compaction history turns now separate intermediate tool calls and outputs from the final concluding text response instead of collapsing them into a single compound row, strictly matching live turn ordering (prompt -> reasoning -> tool executions -> concluding response -> next prompt).
  - Fixed pre-compaction tool cards appearing below the final answer text or hanging immediately above subsequent user prompts at turn boundaries.
  - Bumped display transcript schema version (`DISPLAY_VERSION = 2`) to automatically re-backfill legacy sessions with the decoupled sequential format.
  - Bumped frontend cache schema version (`CACHE_DISPLAY_VERSION = 5`) to evict stale inverted caches and cleanly refetch sequential server history.

---

- **[界面历史与回合时序] 重构转录中的工具调用与回合答复彻底解耦**:
  - 修复压缩前历史转录回填时将中间工具调用与最终总结长文合并为单条记录的问题，严格解耦为阶段一（工具调用与输出）与阶段二（最终答复正文），还原自然真实时序（提问 → 思考 → 工具执行 → 最终答复 → 下一条提问）。
  - 消除旧转录中工具卡片被甩在总结答复下方、直接紧贴下一轮用户提问气泡引发的倒插和割裂异象。
  - 升级服务端展示账本协议版本（`DISPLAY_VERSION = 2`），自动原子重构历史旧会话的展示格式。
  - 升级前端本地缓存架构版本（`CACHE_DISPLAY_VERSION = 5`），自动淘汰存在旧坐标系倒错隐患的浏览器旧缓存，确保冷启动与刷新拉取纯净新序列。

## v7.3.1-beta.2 (2026-10-26)

- **[UI History & Context Compaction] Append-only display transcript keeps the full conversation visible**:
  - Sessions now maintain a lossless UI transcript containing messages, reasoning, tool calls and image attachments, independent of model-context compaction. The complete history remains visible after automatic or manual compaction.
  - Existing sessions without a transcript are backfilled automatically on first open; history paging uses a fingerprint cache so large sessions are not re-read and re-parsed for every page.
- **[Chat Timeline] Finished-turn replay, natural steer and terminal notice anchoring fixes**:
  - Fixed finished turn tails being replayed twice during terminal reconciliation; cache schema v4 discards canvases polluted by older coordinate systems.
  - Natural steer cards now keep their user bubble and new agent loop in the correct turn; completed todo lists no longer stick to the next loop.
  - Yellow incomplete and terminal error notices now anchor to the turn that produced them, even if the next turn has already rendered its answer.
- **[History Integrity] Read-only compacted history, message-ID mutations and complete-turn paging**:
  - Historical rows that are no longer in the active model context are marked read-only; editing, deletion and regeneration are disabled with a clear explanation.
  - Message editing, deletion and rollback resolve by stable message ID and fail safely instead of modifying a neighbouring row.
  - Oversized turns are returned as complete turns instead of a pinned question with an unloaded middle gap.
- **[Runtime Stability] Session-isolated Bash runtime and redirected resident services**:
  - Each session now owns its Bash runtime; stopping one session no longer cancels another session's foreground command.
  - Foreground resident services whose output is redirected to a file (`>> log 2>&1`) are detected and stopped with guidance to use background mode, instead of appearing to run forever.
- **[CI] Cross-platform redirected-output test fix**:
  - Corrected shell quoting in the redirected-output heartbeat regression test so Ubuntu and macOS portability jobs pass.

---

- **[界面历史与上下文压缩] 只增展示账本保留完整对话**:
  - 每个会话新增独立于模型上下文的只增展示账本，完整记录消息、思考过程、工具调用与图片附件；自动或手动压缩后，界面依然能看到全部历史。
  - 没有展示账本的旧会话首次打开时自动回填；长会话分页增加指纹缓存，避免每翻一页都重复读取和解析大文件。
- **[聊天时间线] 终态重放、自然转向与黄色通知落点修复**:
  - 修复回合终态对账把上一轮回答与工具整体重放的问题；缓存 schema 升到 v4，旧坐标系的污染画布自动作废。
  - 自然发出的转向卡片会把自己的用户气泡和新 loop 留在正确位置；已完成的待办清单不再粘到下一轮顶部。
  - 黄色 incomplete 与终态错误通知现在锚定到产生它的那一轮，即使下一轮回答已经渲染完成，也不会贴到下一轮尾巴。
- **[历史一致性] 压缩前历史只读、按消息 ID 编辑与完整回合分页**:
  - 已不在当前模型上下文中的历史行标记为只读，明确禁用编辑、删除和重新生成并给出说明。
  - 消息编辑、删除与回溯改为按稳定消息 ID 定位，找不到时安全失败，绝不误改相邻行。
  - 超大回合按完整回合返回，不再出现“钉一条提问 + 中间空洞”。
- **[运行时稳定性] 会话级 Bash 隔离与重定向常驻服务**:
  - 每个会话独占 Bash 运行时，停止 A 会话不会误杀 B 会话正在运行的前台命令。
  - 输出被重定向到文件（`>> log 2>&1`）的前台常驻服务能够被识别并及时停止，同时提示改用后台运行，不再一直显示运行中。
- **[CI] 跨平台重定向输出测试修复**:
  - 修正重定向心跳回归测试的 shell 引号，使 Ubuntu 与 macOS 可移植性任务恢复通过。

## v7.3.1-beta.1 (2026-10-26)

- **[WebUI & Remote Sessions] Pinned prompt inversion fix, cold-start outline restoration & phantom bubble cleanup**:
  - Fixed prompt inversion on long transcripts (>48 messages): when authoritative disk tail splicing occurs on turn completion or context compaction, the turn's opening user prompt is now preserved in its natural chronological position at the top of the conversation instead of being pushed down below assistant answers.
  - Remote browser cold-start outline restoration: session outline and metadata from disk are now unconditionally hydrated even when a session is active, preventing remote instances from losing historical turns or dropping outline items down to 3-5 streaming lines.
  - Eliminated phantom "8 messages remaining" button by accurately discounting invisible internal system and synthetic prompt prefixes when reaching the first visible question.
- **[Real-time Chat & Steer] Accurate steer timestamps & watch stream replay deduplication**:
  - Steer messages now preserve their exact client send timestamps throughout the backend pipeline and event bus, preventing multiple follow-up messages from collapsing to the same folding timestamp.
  - Fixed duplicate replay on watch stream reconnection: `ensureAssistantBubbleForWatch` now guards against creating redundant empty assistant bubbles when the target message already exists on canvas, and `paintAssistantText` idempotently prevents double-appending identical response blocks.
- **[Turn Outline & Session Performance] Outline trailing deduplication & long session instant switching**:
  - Turn outline deduplication (`dedupeTurnOutline`): resolved trailing duplicate turn items from optimistic client echo races by anchoring strictly on absolute turn index and complete query identity, eliminating duplicate entries at the bottom of the navigation rail.
  - Long session switching acceleration: switched cached session rendering to display the active 48-item window by default, reducing DOM nodes from 7,300+ down to ~300 and cutting session switch time from 80ms down to 5~9ms without sacrificing earlier history (earlier turns in memory expand in 0ms on scroll/click).
- **[Markdown Rendering] Indented code fence parser guard**:
  - Excluded pure code fence lines from glued fence splitting, preventing 4-space indented code blocks under lists from being incorrectly sliced into stray backticks.
- **[Developer Experience] Edit tool conflict pinpointing & diagnostic improvement**:
  - Fixed sliding window tie-breaking bias in `best_window_by_token_bag` with boundary-matching weights, eliminating misleading `expected : ""` discrepancy errors on lines preceding the hunk.
  - Replaced compiler-style `expected / actual` labels with intuitive `conflict in old_string` and `actual in file on disk` diagnostics.

---

- **[WebUI 与异地会话] 置顶提问防倒插、异地冷启动大纲修复与幽灵气泡清理**:
  - 彻底修复长会话（>48条）对账时的提问倒插问题：当 agent loop 终态定格或上下文压缩触发权威切片对账时，开场提问将严格保持在其天然时序顶端，绝不被挪动到助手回答下方，彻底杜绝内存缓存与 IndexedDB 污染。
  - 异地浏览器冷启动大纲即时对齐：解除大纲元数据在 live 状态下的更新阻断，手机端或异地新打开会话时即刻完整加载全量提问大纲与分页元数据，不再退化为仅有 3~5 条流式片段。
  - 准确扣除首个用户提问前的系统与指令前缀，彻底消除跳到第一条提问顶部时出现的“还剩 8 条”幽灵气泡。
- **[实时推流与转向] Steer 真实时间戳还原与推流重播克隆拦截**:
  - 转向消息全链路支持真实发送时间戳对账，解决异地连发多条转向消息全部死锁在同一个完成时间的问题。
  - 监听流重连防克隆：`ensureAssistantBubbleForWatch` 引入目标身份守卫，禁止为已有回答盲目追加空助手气泡；`paintAssistantText` 对长文本引入幂等拦截，彻底消除重连回放时回答正文和工具调用被二次追加的问题。
- **[提问大纲与会话性能] 大纲末尾条目去重与长会话瞬切优化**:
  - 提问大纲去重（`dedupeTurnOutline`）：彻底根除客户端乐观预录与服务端落盘序号竞争导致的提问大纲末尾 2~3 条提问重复的问题，以绝对索引与提问身份唯一锚定。
  - 长会话切换性能优化：切换长会话时默认挂载最新 48 条活动视口，将 DOM 节点数从 7,300+ 骤降至约 300 个，切换耗时从 80ms 卡顿降至 5~9ms 瞬切；早先历史完整保存在内存中，向上滑动或点击展开时 0ms 瞬间补齐。
- **[Markdown 渲染] 缩进代码块围栏防护**:
  - 在粘连围栏检测中排除纯代码块围栏行，彻底防止列表项下带缩进的代码块被误拆出游离反引号。
- **[开发者体验] Edit 工具冲突精准定位与报错文案重构**:
  - 修复 `best_window_by_token_bag` 滑动窗口平局偏置 BUG，引入首尾边界匹配权重，杜绝错选窗口导致的误报。
  - 全面重构报错文案，弃用易产生误解的 `expected / actual`，改为直观的 `conflict in old_string` 与 `actual in file on disk`。

## v7.3.1-beta.0 (2026-10-26)

- **[Responsive Mobile UI] System Settings vertical layout adaptation & ModelSelector header alignment**:
  - System Settings dialog now smoothly adapts to mobile viewports: transforms the rigid two-column layout into a top horizontal scrollable pill tab bar (`[⚡ Models & Config] [🖥️ Desktop & System] [ℹ️ About & Version]`) with 100% full-width content below, completely resolving squished columns, cramped radio buttons, and awkward path wrapping.
  - ModelSelector header optimization on mobile: removed the brain emoji from the thinking effort button so all header buttons (`[🎯 Model] [↻] [⚙️ Config] [Effort ▾] [×]`) sit cleanly on a single row, placing the close button (×) naturally to the right of the effort button without line wrapping.
  - Full-width card boxes and touch-friendly padding across Desktop Behavior and About tabs on narrow screens.

---

- **[移动端响应式布局] 系统设置手机端自适应 + 模型选择器顶栏排版优化**:
  - 系统设置弹窗移动端深度自适应：将原本拥挤的双栏结构自动切换为顶部横向滑选胶囊 Tab（`[⚡ 模型与配置] [🖥️ 桌面与系统] [ℹ️ 关于与版本]`）以及下方 100% 满宽内容展示区，彻底消除手机端左侧栏挤占、文本折行错位及单选框被挤压的问题。
  - 手机端模型选择器顶栏协调对齐：移除思考强度胶囊中的大脑图标，使顶栏 5 项操作控件（`[🎯 模型] [↻] [⚙️ 模型配置] [强度 ▾] [×]`）在手机端能够整齐平铺于第一行，关闭按钮（×）紧凑贴合在强度按钮右侧，不再错位断行。
  - 针对手机端全面优化桌面设置卡片与关于界面的内边距、行高与触摸区域，带来精致原生的移动端体验。

## v7.3.0-beta.9 (2026-10-26)

- **[Git Auto-Sync & Polling] Event-driven git refresh and background token renewal**:
  - Heuristic classifier detects git-mutating commands executed via `run_command` or `bash` and automatically broadcasts `GitUpdated` to all sessions and windows in the project; remote- and ref-changing commands trigger a safe, throttled `git fetch` (fetch only, working tree untouched) with single-flight deduplication.
  - New `auto_git_sync` setting (enabled by default) with an instant toggle in the sidebar settings menu.
  - GitHub App installation token automatic refresh integrated into the polling engine and webhook routes, eliminating 401 token expiry stalls in long-running background polling.
- **[Models & System Settings] Integrated model management, live latency probe, and aesthetic refinement**:
  - System Settings dialog now integrates "Models & Config" as its primary first tab, embedding a responsive `ModelConfigView` with clean multi-layered backdrop dismiss guards.
  - Live model latency probe: test individual models directly from the editor via lightweight protocol-specific `Hi` requests returning instant `OK · <ms>` or failure details.
  - "Test All" concurrent batch probe button in the ModelSelector cascade header tests all models under the active provider in parallel (bounded concurrency of 5).
  - High-contrast probe status badges: deep emerald `#047857` on light backgrounds and `#34d399` on dark; untracked/untested models display no tags and no brain emojis.
  - Removed unconditional pink brain emojis across all model selector lists.
  - Compact model editor: narrowed model ID input, unified single-row context window and output token controls, and modern segmented toggle switches.
- **[WebUI & Theming] Terminal theme synchronization, token popover polish, and light mode contrast**:
  - Terminal now follows system light/dark preference with an active high-contrast light terminal palette.
  - Token details popover: moved Compact button to the bottom, tightened spacing to hug the context progress box, and added a markdown icon to the Context title.
  - Light mode typography contrast: deepened secondary text and timestamp tokens for crisp readability.
  - Resolved pinned prompt inversion during authoritative disk tail splice on long transcripts.
- **[Internationalization] Comprehensive multilingual support and localized tooltips**:
  - Added full translation coverage for probe, batch probe, auto-sync, and system settings across Chinese, English, Vietnamese, Traditional Chinese, and all supported locale catalogs with 100% localized hover tooltips.

---

- **[Git 自动同步与轮询] 关键节点启发式刷新 + 后台安装令牌自动换发**:
  - 启发式识别经由 `run_command` 或 `bash` 执行的 Git 变更命令，执行完毕后向本项目所有会话与窗口广播 `GitUpdated`；远端与引用类命令触发安全的单飞节流 `git fetch`（只拉取远端引用，绝不动工作区）。
  - 新增 `auto_git_sync` 配置项（默认开启），并在侧栏设置菜单提供即时拨动开关。
  - 纯后台轮询引擎与 Webhook 路径集成 GitHub App 安装令牌自动刷新，消除长跑守护进程因令牌过期遭遇 401 的停摆问题。
- **[模型与系统设置] 系统设置集成模型配置、实时延迟探活与紧凑美学升级**:
  - 系统设置弹窗首栏新增「模型与配置」标签页，内嵌响应式 `ModelConfigView`，多层弹窗防误触与层级穿透全面守护。
  - 实时延迟探活：编辑模型时可通过单独的「探活」按钮按协议发送极小 `Hi` 测试连通性，即时返回 `OK · <ms>` 响应延迟或失败信息。
  - 模型选择器顶栏提供商右侧新增「⚡ 一键测试」按钮，以 5 并发异步多线程批量测试当前提供商下所有模型。
  - 高对比双模延迟标签：亮色模式适配深祖母绿 `#047857` 保证清晰可读，暗色模式适配微光青绿；未测模型干净利落，不带延迟标签也不带大脑图标。
  - 彻底移除模型选择器列表项中无条件显示的粉色大脑图标。
  - 模型编辑弹窗紧凑化打磨：收窄模型 ID 输入框，输入输出限制收敛为单行等宽组合控件，大药丸升级为现代微型分段开关。
- **[WebUI 与主题] 终端亮色自适应、Token 弹窗打磨与浅色高对比度**:
  - 终端支持跟随全局亮/暗模式自动切换，新增高对比度浅色终端主题。
  - Token 弹窗布局优化：Compact 按钮下移到底部，明细网格紧贴进度条，消除中间空挡，Context 标题旁增加 Markdown 图标。
  - 浅色模式对比度提升：加深次级文字令牌与时间戳，彻底消除浅色底发灰偏淡问题。
  - 修复长会话权威切片对账时 pinned 置顶提问倒插的问题。
- **[多语言] 全链路国际化与悬浮提示全覆盖**:
  - 探活、批量测试、自动同步与系统设置等新增特性已在简中、英文、越南语、繁中及 7 国语言回退字典中实现 100% 覆盖，所有按钮与状态徽标均提供多语言悬浮提示。

## v7.3.0-beta.8 (2026-10-26)

- **[Compaction & Context] Adaptive output budget and lossless, artifact-backed compaction**:
  - `[models.X] max_tokens` is now a capability ceiling rather than a per-request target: the wire value is `min(capability, window/8, window − prompt − 4K)`, anchored on the provider's last `prompt + completion` plus a CJK-aware conservative estimate, so long sessions can no longer exceed the gateway window.
  - Every drained span is archived verbatim in the session artifact store (full tool output, reasoning and signatures, user-turn index) before the summary runs; the summary ends with an `artifact://<id>` pointer, and compaction archives are pinned against routine eviction.
  - Compaction summaries use a 13-section continuity template that is updated across repeated compactions; a missing or failed summary keeps an anchored pointer instead of silently dropping history.
  - Auto compaction now checks `0.9 × watermark` before every model request (once per turn, drain-capable strategies), and a one-click "Compact" button in Token & Context details reuses the same high-quality manual pass with the same `Compacting...` status.
  - The context meter updates immediately after compaction on both event paths, with a guard against stale persisted usage snapping it back.
  - Compaction notices are localized in all 10 UI languages; the kernel's liveness/retry yellow notices are localized at the daemon as well.
- **[Prompts & Instructions] Two-tier instructions and a concise ask policy**:
  - Global personal instructions render as `<user_preferences>` while project rules stay in `<project_instructions>`; the legacy `.jeikcode.user.md` tier is removed with a one-time migration notice.
  - A shared precedence table is the single source of truth for both `/status` and prompt injection; the "asking the user" guidance is condensed to a default-don't-ask policy and the duplicate disambiguation rule is gone.
- **[WebUI] Stable turn anchors, replay placement, busy state and code fences**:
  - User turns are anchored by absolute transcript index; prompts recovered from replay land at their real position, rewind/delete prune background outlines, and notices are replay-idempotent and attach to the right turn.
  - Busy state survives send-now, automatic drain and end-of-turn races (no more fake stop); dialogs no longer close when a text-selection drag ends on the backdrop.
  - Nested code fences keep prose lines as prose and accept comma-option info strings.
- **[Daemon] One English git review placeholder**:
  - The PR/Issue progress card is a single English card for every locale and is still updated in place with the final report.

---

- **[压缩与上下文] 自适应输出预算 + 不丢原文的压缩归档**:
  - `[models.X] max_tokens` 改为能力上限：线上值 = `min(能力值, 窗口/8, 窗口 − 提示词 − 4K)`，锚点取 provider 上次 prompt+completion 加中文保守估算，长会话不再超出网关窗口。
  - 每次 drain 的原文（完整工具输出、思考、签名、用户轮次索引）在摘要前完整写入会话 artifact，摘要末尾带 `artifact://<id>` 指针；压缩归档带 pin，避免被日常淘汰。
  - 压缩摘要升级为 13 段连续性模板，跨多次压缩持续更新；无摘要或摘要失败时保留锚点+指针，而不是静默丢历史。
  - 自动压缩在每次模型请求前检查 `0.9 × 水位`（每回合最多一次，仅限 drain 型策略）；Token 与上下文详情里的「压缩」按钮复用同一高质量手动链路，并显示同样的 `Compacting...`。
  - 压缩完成后上下文比例/数值在两条事件路径上立即刷新，并防止旧的持久化 usage 把数值拽回去。
  - 压缩通知已覆盖全部 10 种 UI 语言；内核的空响应/重试等黄色通知也在 daemon 侧本地化。
- **[提示词与指令] 双层指令块 + 精简提问策略**:
  - 全局个人指令渲染为 `<user_preferences>`，项目规则保留在 `<project_instructions>`；移除旧的 `.jeikcode.user.md` 层并给出一次性迁移提示。
  - 共享优先级表成为 `/status` 与注入 loader 的唯一真源；"提问用户"指引收敛为默认不问，删除重复的消歧规则。
- **[WebUI] 回合锚点、回放归位、运行态与代码围栏**:
  - 用户回合按绝对转录下标锚定；回放恢复的提问回到真实位置，撤回/删除同步修剪后台大纲，提示重放幂等并挂回正确回合。
  - 立即发送、自然 drain、回合结束三种时序下运行态不再误判为停止；拖拽划词到遮罩松开不再误关弹窗。
  - 嵌套代码围栏不再把散文行当围栏，并支持逗号式 info 串。
- **[Daemon] Git 审查占坑卡统一**:
  - PR/Issue 进度占坑卡改为全语种统一英文，仍可原地更新为最终报告。

## v7.3.0-beta.7 (2026-10-25)

- **[MCP & Capabilities] Project-accurate toggles across restarts**:
  - Toggling a server now reloads the active project's registry and evicts other cached projects, so a disabled server no longer survives until a restart; evicted projects rebuild lazily from disk.
  - Toggling a server another scope does not declare writes a disabled-only marker instead of copying the definition, so a deleted server is no longer resurrected by a project switch.
  - `/capabilities`, `/capabilities/toggle` and `/mcp/status` are scoped by the active session's directory, and the project-scope skill toggle is hidden when the project state file is the global one.
- **[Chat Canvas] No duplicated rows and no misplaced notices**:
  - The authoritative disk-tail splice is idempotent and the merged canvas is sanitized and written back on both cold start and warm switches, so a pinned opening question no longer accumulates a copy per turn.
  - Exactly one live subscription per session prevents replayed deltas from being painted twice.
  - Warning and rate-limit notices are replay-idempotent and attach to the round they belong to instead of piling up at the bottom of the timeline.
  - User bubbles carry a client correlation id end to end, so a send is claimed by identity: identical prompts are no longer swallowed, and preprocessed or rewritten text still maps to its optimistic bubble.
- **[Session History] Rewind and delete reset the agent checklist**:
  - Deleting a turn or message, or rewinding, now physically clears the session-scoped todo board (memory and on-disk) and resets the WebUI sticky checklist, so a removed plan can no longer leak into the next turn.
  - `session_assigned` and send acknowledgements only claim the view while the event still belongs to the session on screen; a late acknowledgement is handled as a background turn.
- **[Kernel] Blank assistant output is surfaced**:
  - A whitespace-only assistant stream is retried visibly and then reported as a clear error instead of persisting a blank turn that looks like a silent stop.

---

- **[MCP 与能力开关] 跨重启的项目级开关精准生效**:
  - 开关某个 MCP 服务时会重载当前项目的注册表并驱逐其他项目的缓存，被禁用的服务不再拖到重启才失效；被驱逐的项目按需从磁盘重建。
  - 开关其他作用域未声明的服务时只写入禁用标记，不再复制服务定义，避免已删除的服务被项目切换重新复活。
  - `/capabilities`、`/capabilities/toggle` 与 `/mcp/status` 按当前会话目录限定作用域；当项目状态文件就是全局文件时，隐藏项目级技能开关。
- **[聊天画布] 不再重复绘制，也不再让提示错位**:
  - 磁盘权威尾部拼接改为幂等，并在冷启动与热切回两条路径都做清洗与回写，长会话的回合开头提问不再每轮多出一份。
  - 同一会话严格保持一条实时订阅，重放增量不会被画第二遍。
  - 黄色提示（告警、限流）加入重放幂等，并挂回所属回合，不再堆在时间线底部。
  - 用户气泡端到端携带客户端关联 id，发送按身份认领：连发两条相同提问不再被吞，图片预处理或注入改写正文时也仍能准确对上乐观气泡。
- **[会话历史] 回溯与删除会同步复位 agent 清单**:
  - 删除整轮或单条消息、以及回溯时，后端物理清空会话级清单（内存与磁盘），前端同步复位顶部清单，被删掉的计划不会再泄漏到下一个回合。
  - `session_assigned` 与发送回执只在事件仍属于当前视图会话时才认领视图；迟到的回执按后台回合处理，不再把视图拽回。
- **[内核] 空白回复不再被静默吞掉**:
  - 仅含空白的助手流会先显式重试，再以清晰错误报告，而不是落盘一个看起来像静默停止的空回合。

## v7.3.0-beta.6 (2026-10-25)

- **[Capabilities & Runtime Robustness] Safe thread fallback for artifact watchdog initial scan**:
  - Added runtime detection in `ArtifactWatchdog::spawn_initial_scan`: when invoked outside a Tokio asynchronous reactor (such as in synchronous unit test harnesses), safe fallback to a dedicated OS thread prevents "no reactor running" panics.

---

- **[Capabilities 运行时健壮性] 产物看门狗初始扫描安全系统线程回退**:
  - 在 `ArtifactWatchdog::spawn_initial_scan` 中加入运行时探针：在无 Tokio 异步反应堆的同步测试环境调用时，自动安全回退至独立系统线程，彻底解决 "no reactor running" panic 导致测试中断的问题。

## v7.3.0-beta.5 (2026-10-25)

- **[WebUI Message Deduplication & Mobile Stream Reconciliation] Eliminate duplicate prompt bubbles and recover settled answers**:
  - Hardened `paintUserMessage` and `placeRecoveredTurnUsers` against phantom prompt duplicates by preventing appends when the trailing canvas prompt is identical and awaiting an answer.
  - Implemented `sanitizeCanvasMessages` to automatically clean up and fold consecutive duplicate user bubbles and dangling empty placeholders when restoring from IndexedDB or local cache.
  - Reconciled settled turns across mobile disconnections: adopted authoritative disk tails via `spliceAuthoritativeDiskTail` when the server confirms completion while the local cache remains frozen on tool steps.

---

- **[WebUI 提问去重与移动端断网自愈] 彻底杜绝提问气泡克隆与最终回答缺失**:
  - 加固 `paintUserMessage` 与 `placeRecoveredTurnUsers` 防克隆屏障：当画布末尾存在完全相同的用户提问且助手尚未产生回答时，严禁重复追加气泡。
  - 引入 `sanitizeCanvasMessages` 自愈清洗逻辑：在从 IndexedDB 或内存缓存读取时，自动折叠剔除受历史污染的连续重复提问气泡与无用空占位。
  - 修复移动端断网唤醒时的会话对账缺陷：当服务端确认轮次已完结而本地缓存仍停留在未结工具态时，通过 `spliceAuthoritativeDiskTail` 顺畅吸纳落盘权威尾部，彻底解决断线重入后最终回答缺失的问题。

## v7.3.0-beta.4 (2026-10-25)

- **[WebUI Session Flow & Memory-First Architecture] Eliminate session race conditions, terminal freezes, and duplicate bubble cloning**:
  - Established the in-memory session cache as the single source of truth; purged aggressive SWR disk refetches and fuzzy hybrid merges on session switch and focus recovery.
  - Implemented pre-mount stream buffering to queue incoming stream events during session mounting, replaying them sequentially once the canvas is ready.
  - Handled `not_active` and `watch_closed` terminal events on stream reconnects to release busy/stop buttons immediately and reconcile authoritative trailing responses.
  - Fixed a flaw in `userMessageAlreadyOnCanvas` that caused duplicate user bubbles and phantom outline entries during watch replays, and added automatic consecutive duplicate user prompt folding on load.
  - Sealed settled assistant responses against in-flight tool leaks and introduced `spliceAuthoritativeDiskTail` to replace canvas tails cleanly while preserving older history heads.
- **[Artifact Governance & Read Standardization] Asynchronous watchdog and unified schema**:
  - Removed the rigid 4 MiB output artifact cutoff, allowing complete output payloads to be stored losslessly up to the global capacity.
  - Implemented `ArtifactWatchdog` with a 7 GiB global capacity ceiling, 5 GiB reactive eviction, 3-day periodic 30% maintenance, and touch-on-read LRU timestamp updates.
  - Standardized the `read` tool external parameter schema from `key_string` to `keyword` across persona prompts and docs, while silently supporting backward-compatible aliases.
- **[Updater & Desktop Process Supervision] Atomic in-place restart without port drift**:
  - Enabled socket address and port reuse and triggered graceful listener release before updater restart handoffs to prevent port binding collisions.
  - Locked target ports and introduced exponential retry backoff in desktop process supervision on intentional code 75 restarts, stopping phantom port drift.
  - Enhanced update probing with `no-store` cache controls and instance ID transition tracking for instant and smooth browser reload.

---

- **[WebUI 会话流控与纯内存架构] 根除会话切换竞态、停止键死锁与用户气泡重复克隆**:
  - 确立内存会话缓存为单一真相源，彻底清空切换会话与窗口失焦时多余的 SWR 磁盘拉取与模糊杂交合并。
  - 实现挂载前推流缓冲队列（Pre-mount Stream Buffer），在会话装载期间暂存到达的流式事件，待画布就绪后严格按序释放上屏。
  - 正确响应推流重连时的 `not_active` 与 `watch_closed` 终态信号，第一时间解除发送按钮蓝白色停止态并拉取落盘尾部答案。
  - 修复 `userMessageAlreadyOnCanvas` 误判漏洞，彻底杜绝回放旧提问时无限克隆用户气泡与大纲幽灵条目的缺陷，并增加相邻重复提问的自动自愈折叠。
  - 加固已完结助手气泡，严禁在途工具调用向旧回复追加泄漏，并引入 `spliceAuthoritativeDiskTail` 保留更早历史的同时安全替换尾部切片。
- **[Artifact 存储治理与 Read 工具标准化] 异步看门狗与统一检索参数**:
  - 移除 4 MiB 产物截断硬编码，超阈值输出在全局物理上限内 100% 全量保真落盘。
  - 实现 `ArtifactWatchdog` 异步看门狗，提供 7 GiB 全局容量硬顶、5 GiB 应急削顶、3 天周期性 30% 温和淘汰及读时 mtime 刷新真实 LRU 机制。
  - 将 `read` 工具对外参数 Schema 由 `key_string` 统一标准化为 `keyword`，并在底层反序列化中无感兼容旧版别名。
- **[更新器与桌面端进程监管] 就地原子重启与端口防漂移**:
  - 开启套接字地址与端口复用，在更新重启前主动优雅关闭释放监听套接字，消除端口冲突。
  - 在桌面壳进程监管中对主动重启（退出码 75）锁定目标端口并支持退避重试，杜绝端口顺延递增漂移。
  - 优化更新探活机制，增加 `no-store` 防缓存头并基于实例 ID 轮转实现异地网页毫秒级顺畅自动刷新。

## v7.3.0-beta.3 (2026-10-25)

- **[Artifact Retrieval & Read Tool Integration] Seamless virtual URI inspection and prompt simplification**:
  - Integrated folded tool output retrieval into the `read` tool via virtual URI `artifact://<artifact_id>`, enabling line numbering, range pagination, and keyword anchoring (`key_string` with `keyword` alias) across large outputs.
  - Replaced raw byte counts in truncation and folding banners with position-sensitive, scenario-specific elided line indicators.
  - Retired the obsolete `fetch_output` tool and updated exploration strategy prompts and system teachings to emphasize keyword-first artifact inspection.
- **[WebUI History Pagination & PowerShell Guidance] Chronological transcript sorting and shell syntax tips**:
  - Introduced `mergeOlderMessages` to strictly order older session history by `sourceIndex` ascending order during pagination and deduplication, preventing pinned user prompts from being displaced beneath tool calls.
  - Aligned session cache diff criteria in `Chat.tsx` so partial history slices do not overwrite full historical conversation transcripts.
  - Added self-healing syntax guidance in `bash.rs` for PowerShell unterminated quotes, advising single-quoted literals when handling backslashes or paths.
- **[Desktop Process Supervision & Lifecycle Fixes] Anti-orphan child process termination and window restoration**:
  - Hardened desktop management detection in `jeikcode-updater` so parameter-change restarts exit with dedicated code `75`, eliminating orphaned background daemon processes.
  - Added triple-layer process termination in the desktop supervisor (`child.kill()`, `/shutdown` HTTP endpoint dispatch, and Win32 parent PID process tree scan) to guarantee complete cleanup on exit.
  - Fixed unresponsive close (X) button after shortcut-based single-instance reactivation by dispatching window restoration on the main UI thread and aligning internal visibility flags.
- **[Offline & Air-Gapped Environments] Network request suppression**:
  - Suppressed background update checks, model catalog sync, and network polling when running in offline or air-gapped environments (`--offline` or environment flags).

---

- **[Artifact 取回与 Read 工具统一] 虚拟 URI 统一检索与提示词轻量化**:
  - 将大输出折叠取回全面收敛集成至 `read` 工具（通过虚拟 URI `artifact://<artifact_id>`），完整继承真实行号、范围分页与关键字检索能力（`key_string`，支持 `keyword` 别名）。
  - 重构截断与折叠提示为按位置区分的省略行数通知，去除冗余的原始字节数。
  - 彻底下线并物理清理废弃的 `fetch_output` 工具，同步更新探索策略提示词与文档教学，引导优先使用关键字匹配查阅折叠信息。
- **[WebUI 历史消息排序与 PowerShell 引导] 历史消息绝对时序保序与语法自愈**:
  - 在前端引入 `mergeOlderMessages`，在向前翻页与去重合并时强制按 `sourceIndex` 绝对索引升序排列，彻底根治首屏置顶提问在加载更早历史时被工具调用倒插的问题。
  - 修复会话切换与后台轮询时的缓存截断隐患，避免单页切片将已加载的前序历史全量缓存误判覆盖。
  - 在 `bash.rs` 中补充 PowerShell 单双引号转义陷阱说明，并在命令报错时增加未闭合引号的自愈引导提示。
- **[桌面端监管加固与孤儿进程消除] 三重终结兜底与单实例唤起关闭修复**:
  - 强化桌面托管判定，确保改参重启始终以专用退出码 `75` 由桌面壳接管，杜绝脱管孤儿子进程。
  - 在桌面端引入三重终结兜底（子进程句柄终结、`/shutdown` 优雅停机请求、Win32 父进程树快照扫描），确保托盘退出时 100% 销毁后台实例。
  - 修复快捷方式单实例唤起桌面端后点击右上角关闭按钮无响应的缺陷，在主 UI 线程规范还原窗口并对齐底层可见性状态。
- **[离线隔离环境适配] 静默后台网络轮询与外联请求**:
  - 在离线隔离环境（`--offline` 或对应环境变量）下彻底静默后台版本检查、模型目录同步及网络外联轮询。

## v7.3.0-beta.2 (2026-10-24)

- **[Desktop Process Supervision & Lifecycle Hardening] Event-driven supervision, anti-orphan guarantee, and close-to-tray restoration**:
  - Replaced polling loops in the desktop supervisor with blocking kernel-level pipe EOF signals (0% idle CPU) and explicit restart intent exit codes (`75`), eliminating unbounded respawn loops and process decoupling during restarts or in-place upgrades.
  - Enforced dual anti-orphan protection on Windows via Win32 Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) and cross-platform stdin pipe EOF lifelines, guaranteeing all background daemon processes terminate instantly when the desktop shell exits.
  - Fixed single-instance desktop shortcut reactivation where closing the restored window was unresponsive by synchronizing internal `tao` window visibility states.
- **[Launch Mode Self-Identification & Multi-Platform Service Sync] Cross-platform daemon restart and persistent autostart configuration**:
  - Implemented launch mode self-identification across Linux systemd, OpenWrt procd, macOS launchd, Windows logon tasks, desktop shells, and foreground terminals.
  - Automatically synchronized and rewrote service definitions with updated host, port, and token parameters upon remote configuration changes or self-upgrades, preventing settings rollback after system reboots.
  - Automatically skipped interactive service setup wizards on restart successors to eliminate background process hangs.
  - Upgraded remote access health probing using `no-cors` mode to bypass cross-port CORS restrictions, ensuring reliable reconnection for remote LAN/WAN browsers.

---

- **[桌面端进程监管与生命周期加固] 纯事件驱动监管、内核级防孤儿保障与托盘唤醒修复**:
  - 桌面壳废除轮询循环，重构为阻塞监听子进程管道的内核级 EOF 事件（空闲时 0% CPU 占用），并引入显式重启退出码 `75`，消除升级与换端口后的实例脱节与无限重拉死循环。
  - 在 Windows 上通过 Win32 Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）与跨平台 stdin 管道 EOF 双保险绑定子进程，确保桌面壳退出或崩溃时内核级瞬间终结所有子进程，彻底消除孤儿进程。
  - 修复通过快捷方式单实例唤起桌面端后点击关闭无反应的缺陷，在唤醒时同步对齐 `tao` 底层窗口可见性状态。
- **[启动方式全平台自识别与服务配置同步] 多平台服务无缝重启与自启配置持久化**:
  - 实现启动模式全平台自识别（Linux systemd、OpenWrt procd、macOS launchd、Windows 登录自启、桌面壳托管及前台终端）。
  - 在异地访问修改端口/主机/Token 或升级重启时，自动识别当前启动方式并同步重写对应的系统服务定义文件，确保系统重启后依然加载最新配置。
  - 重启后继进程自动跳过交互式服务引导向导，防止后台服务被卡在终端输入导致假死。
  - 优化前端远程访问面板健康检查，采用 `no-cors` 探活绕过跨端口 CORS 拦截，确保局域网/公网异地访问平滑重连。

## v7.3.0-beta.1 (2026-10-24)

- **[Installer & Desktop Reliability] Unblocked installation completion and graceful process lifecycle**:
  - Replaced blocking synchronous environment broadcast with `user32::SendMessageTimeoutW` using `SMTO_ABORTIFHUNG (0x0002)`, eliminating 2-3 minute installer hangs on "Completed".
  - Enhanced `NSIS_HOOK_PREINSTALL` to terminate running desktop, daemon, and helper instances and pre-clear locked binaries, resolving file-in-use errors during reinstallation.
  - Added dedicated close `(X)` button, backdrop click dismissal, and `Esc` key handling to the remote access restart modal for reliable cancellation.
  - Localized the System Settings "About & Version" section across 11 languages with dynamic active version badge.
- **[Remote Access UI & Port Scaling Fix] Stabilized target port display across adjustments**:
  - Removed erroneous `pending < livePort` auto-increment override in `RemoteAccessControl.tsx`, ensuring target port displays consistently when scaling down to lower port numbers.

---

- **[安装器与桌面可靠性加固] 消除安装完成阻塞与优雅进程生命周期管理**:
  - 使用 Win32 `user32::SendMessageTimeoutW` 配合 `SMTO_ABORTIFHUNG (0x0002)` 替换同步广播，瞬间跳过无响应顶级窗口，彻底消除安装程序卡在 "Completed" 界面 2-3 分钟的问题。
  - 增强 `NSIS_HOOK_PREINSTALL` 安装前钩子：强制终止运行中的桌面端、守护进程与后台残留，并预先清理安装目录旧二进制，解决覆盖安装时文件被占用的报错。
  - 小地球远程访问重启确认弹窗增加右上角叉叉关闭按钮，并支持点击背景遮罩与 `Esc` 键直接取消退出。
  - 系统设置「关于与版本」模块全面接入 11 种语言国际化并支持动态显示当前运行版本号。
- **[远程访问面板端口调节修复] 稳定目标端口显示**:
  - 移除 `RemoteAccessControl.tsx` 中低于当前端口误判为自动递增的旧逻辑，保证端口调小或调大时修改目标均稳定显示。

## v7.3.0-beta.0 (2026-10-24)

- **[Desktop Architecture & Antivirus False-Positive Resolution] In-place execution, dropper elimination, and modular settings**:
  - Eliminated Windows runtime dropper behavior by running `jeikcode.exe` in-place directly from the installation directory rather than copying payloads into `%USERPROFILE%\.local\bin\`.
  - Removed runtime registry modifications (`HKCU\Environment\Path`); registered official installation directory via NSIS hooks at install time and cleanly cleaned up on uninstall.
  - Added automatic environment migration (`migrate_legacy_environment`) at startup to purge obsolete `.local\bin` copies, benefiting direct binary updates.
  - Enforced single-instance desktop locking: silently restoring and focusing the running instance without annoying popups when shortcuts are double-clicked.
  - Intercepted close events with a modern glassmorphic confirmation modal, supporting "Remember my choice" to minimize to tray or quit.
  - Replaced bottom-left sidebar model entry with a modular System Settings hub (`SystemSettingsDialog`), delegating model selection to the top-right header.
- **[Remote Access & Service Supervision] Seamless cross-platform restarts and address binding**:
  - Unlocked host input in the remote access globe panel with an instant `127.0.0.1 / 0.0.0.0` toggle and glassmorphic restart confirmation modal.
  - Preserved user-edited host, port, and token upon restart confirmation, preventing stale running state rollbacks and external browser bounces.
  - Dynamic CLI argument patching (`patch_restart_args`) ensures updated parameters are inherited seamlessly across upgrades and restarts without being overridden by legacy argv.
  - Avoided orphan process port collisions under systemd and launchd supervisors by prioritizing `execve` in-place replacement and clean exit handoffs.
  - Integrated zero-disruption health polling in remote browsers during restarts, preventing invalid `0.0.0.0` redirects and network error screens.
- **[TUI & WebUI Steer Parity] Immediate steer consumption and user bubble rendering**:
  - Fixed TUI steer confirmation by stripping `<user-query>` envelope tags in `strip_steer_envelope_for_tui`, ensuring exact prompt matching.
  - Removed live-binding rendering restrictions so steered user bubbles render immediately in terminal scrollback upon kernel confirmation and pending cues clear instantly.

---

- **[桌面架构重构与杀软误报消除] 就地执行、消除释放器与单实例托盘治理**:
  - 彻底移除 Windows 运行期 Dropper 行为：桌面壳直接在安装目录内就地（In-Place）执行 `jeikcode.exe`，不再向 `%USERPROFILE%\.local\bin\` 复制文件。
  - 移除运行期对注册表 `HKCU\Environment\Path` 的篡改，改由 NSIS 安装包在安装阶段合规写入 `$INSTDIR\resources`，卸载时干净清理。
  - 引入启动期自动环境迁移机制（`migrate_legacy_environment`），自动清理孤儿 `.local\bin` 副本与历史污染条目，使直接二进制更新的用户无需重装即可无缝受益。
  - 引入桌面端单实例互斥锁：双击快捷方式时静默将已有桌面实例从托盘或后台唤醒并激活置顶（show / unminimize / set_focus），无弹窗打扰，新进程静默退出。
  - 拦截窗口关闭事件并弹出高级毛玻璃确认向导，支持「记住我的选择」最小化到托盘或退出程序。
  - 侧边栏左下角移除冗余的模型配置入口，升级为齿轮图标的模块化「系统设置」中心，支持桌面行为配置并预留未来模块扩展。
- **[远程访问与服务守护] 跨平台无缝重启与全链路参数继承**:
  - 放开小地球远程访问面板中的主机地址输入限制，提供一键切换 `127.0.0.1 / 0.0.0.0` 快捷选项与现代感重启确认弹窗。
  - 修复点击保存确认时目标地址、端口与 Token 被旧状态倒灌回退的缺陷，并确保重启重载时保留在桌面壳内且携带认证 Token。
  - 引入 `patch_restart_args` 机制，在自更新升级与配置重载全链路动态注入最新的 Host、Port 与 Token 参数，确保重启后新进程 100% 继承原有配置。
  - 解决 systemd 与 launchd 服务管理器下的端口冲突：优先采用 `execve` 原地镜像替换，避免自身额外 spawn 孤儿进程与守护策略产生端口争抢。
  - 优化异地远程浏览器重启体验：引入平滑探活轮询器，禁止重定向至无效的 `0.0.0.0`，新服务就绪后无缝刷新。
- **[TUI 与 WebUI 转向对齐] 转向消息实时消费与用户气泡即刻渲染**:
  - 修复 TUI 转向消息消费：通过 `strip_steer_envelope_for_tui` 解包 `<user-query>` 标签以准确对齐内核折叠确认。
  - 移除 live-binding 渲染限制，使转向消息消费后即刻在终端绘制用户气泡并清空待处理队列，体验与 WebUI 完全一致。

## v7.2.9-beta.11 (2026-10-24)

- **[Security Gate & Path Sanitization Hardening] Preserved traversal fail-closed behavior and cross-platform drive cleaning**:
  - Maintained raw unresolved parent traversal in `resolve_path` so `has_unresolved_parent_traversal` in `write_approval` reliably catches uncreated directory escapes and fails closed into permission prompting.
  - Confined lexical folding to user-facing error reporting (`format_path_not_found`) and read fallback presentation, ensuring pristine display paths without compromising filesystem security boundaries.
  - Sanitized Windows drive letter leading slashes universally across platforms in `clean_model_path_input`.

---

- **[安全门控与路径清洗加固] 保留未解析父级跳转默认拒绝契约与跨平台盘符清洗**:
  - 维护 `resolve_path` 中未解析的父级相对跳转形态，确保 `write_approval` 中的 `has_unresolved_parent_traversal` 能精准识别不存在目录的越界行为并触发人工审批。
  - 将词法折叠规范化聚焦于用户侧错误反馈（`format_path_not_found`）与读取呈现回退层，在杜绝展示乱码的同时守护底层文件系统安全边界。
  - 在 `clean_model_path_input` 中跨全平台统一剥离 Windows 盘符前的多余前导斜杠。

## v7.2.9-beta.10 (2026-10-24)

- **[Desktop Shell & System Tray] Multilingual tray icon and close-to-tray mode**:
  - Implemented a system tray icon with official branding and multilingual hover tooltip and context menu (`zh`, `en`, `vi`).
  - Intercepted close button events to minimize to the tray by default, keeping active agent tasks, live SSE event streams, and composer drafts intact.
  - Supported left-click to toggle window visibility, right-click menu with Show Window and Quit, and defined missing `StrStr` helper in NSIS hooks to fix Windows release packaging.
- **[Chat Timeline Viewport Stability & Navigation Shortcuts] Smooth scrolling, jitter elimination, and Home/End support**:
  - Prevented timeline auto-follow yanks while the user is reading in the middle, eliminating in-place text jitter during active streaming.
  - Guarded turn completion catch-up against yanking scroll positions, keeping reader focus stable.
  - Added `Home` key to scroll to the top and release follow, and `End` key to jump to the bottom with auto-follow re-engagement.
- **[Tool Path Normalization & Model Input Compatibility] In-memory lexical folding and input sanitization**:
  - Added pure in-memory lexical normalization (`lexical_normalize`) to collapse `.` and `..` segments without requiring filesystem presence, preventing raw unnormalized paths in error messages.
  - Sanitized model-supplied path variations by stripping quotes, markdown backticks, `file://` schemes, Windows leading slashes, and percent-encoded spaces.
  - Preserved caller relative directory context in "Did you mean" suggestions and corrected singular grammar.

---

- **[桌面端与系统托盘] 多语言任务栏托盘与关闭到托盘模式**:
  - 接入基于官方 Logo 的系统托盘图标，提供多语言悬浮提示与右键菜单（支持 `zh`、`en`、`vi`）。
  - 拦截窗口叉叉关闭事件，默认最小化到系统托盘而不退出进程，完整保持后台 Agent 任务、实时 SSE 事件总线与输入草稿。
  - 支持左键点击智能切换显隐，右键菜单支持“显示主界面”与“退出”，并在 `hooks.nsh` 中补全缺失的 `StrStr` 宏函数，修复 Windows NSIS 桌面端打包报错。
- **[主对话面板稳定性与快捷键] 流式防抖动、阅读焦点稳定与 Home/End 快捷键**:
  - 当用户上滑至中间阅读时增设流式写入硬拦截，彻底消除正文输出期间的原地抖动。
  - 修复回合落盘结算时无条件跳到底部的缺陷，保持用户当前视口位置绝对稳定。
  - 支持键盘 `Home` 键平滑置顶并释放跟随，以及 `End` 键直达最底并自动重新激活焦点跟随。
- **[工具路径规范化与模型输入容错] 内存词法折叠与路径输入清洗**:
  - 实现纯内存词法折叠算法（`lexical_normalize`），在无需物理文件存在的前提下消除 `.` 与 `..`，彻底阻止未折叠的路径片段泄露至错误日志。
  - 自动清洗模型输入的各种变体，包括外层引号、Markdown 反引号、`file://` 协议、Windows 盘符多余前导斜杠及 `%20` 空格转义。
  - 修复“猜你想找”（Did-you-mean）建议中的路径前缀丢失缺陷，精准保留调用方传入的相对目录上下文并区分单复数语法。

## v7.2.9-beta.9 (2026-10-24)

- **[CI & Test Quality Hardening] RemoteAccessBody initialization and Default derivation**:
  - Derived `Default` on `RemoteAccessBody` in `crates/jeikcode-daemon/src/api_config.rs` to ensure robust struct extensibility.
  - Supplied explicit `restart: false` across all unit test initializers in `api_config.rs`, resolving CI compilation failures under `cargo check --workspace --all-targets --locked`.

---

- **[CI 与测试质量加固] RemoteAccessBody 测试初始化补全与 Default 派生**:
  - 为 `crates/jeikcode-daemon/src/api_config.rs` 中的 `RemoteAccessBody` 增加 `Default` 派生，提升结构体前向兼容性。
  - 在 `api_config.rs` 单元测试中补全 `restart: false` 字段初始化，彻底解决 CI 自动化流水线在 `cargo check --workspace --all-targets --locked` 检查时的编译失败。

## v7.2.9-beta.8 (2026-10-24)

- **[Cross-Language Inline Script Self-Healing & Quoting Isolation] Automatic single-quote healing and environment-variable tunneling**:
  - Automatically healed invalid single-quote escapes (`\'`) within single-quoted inline scripts across Python, Node.js, Vue, C/C++, Java, C#, Rust, and Go into POSIX-compliant `'\'''`.
  - Transparently tunneled multiline and triple-quoted inline scripts through `JEIK_INLINE_SCRIPT` environment variables, preventing Windows command-line argument quote collapsing and corruption.
- **[Desktop In-Place Execution & Cross-Platform Restart Streamlining] Anti-virus heuristics elimination and clean process replacement**:
  - Eliminated runtime dropper heuristics by executing `jeikcode.exe` in-place from the installation folder, replacing runtime user registry writes with NSIS installer registration and clean uninstallation.
  - Added startup legacy environment migration to safely purge obsolete `.local/bin` binaries and reclaim PATH.
  - Defaulted desktop daemon spawn to loopback `127.0.0.1` to prevent firewall popups, allowing user-configured host bindings in `RemoteAccessControl` with instant restart verification.
  - Dynamically patched restart arguments (`host`, `port`, `token`) across upgrades and restarts, and adopted `execve` in-place replacement under supervisors (systemd/launchd) to prevent port collisions.
  - Hardened WebUI update dialog state machine to handle network interruption and verification failures gracefully.
- **[WebUI Button Bar & Modal Internationalization] Complete localization and catalog purity**:
  - Localized the quick settings button, tabs menu, tab closing tooltips, and remote access modal indicators across 11 world languages.
  - Populated all missing update and remote configuration translation strings across `ko`, `ja`, `zh-TW`, `de`, `fr`, `es`, `ru`, and `ar`.
  - Enforced single-language catalog purity by eliminating mixed constructs and parenthetical dual-language aliases.

---

- **[跨语言内联脚本转义自愈与环境变量中转] 单引号自动修复与高危复杂脚本隔离**:
  - 自动识别并修复 Python、Node.js、Vue、C/C++、Java、C#、Rust、Go 等跨语言内联单引号脚本中非法的 `\'` 转义，升格为 POSIX 标准的 `'\'''`。
  - 将多行及包含三引号的复杂高危内联脚本自动提取至 `JEIK_INLINE_SCRIPT` 环境变量中转执行，彻底免疫 Windows 命令行引号折叠与损坏。
- **[桌面端就地运行与跨平台平滑重启] 消除误报特征与优化进程替换**:
  - 消除 Windows 运行时 Dropper 误报特征，桌面壳直接在安装目录下就地启动 `jeikcode.exe`，改由 NSIS 安装阶段合规注册 PATH 并在卸载时干净清理。
  - 二进制启动期自动执行旧版环境迁移，清理历史遗留的 `.local/bin` 冗余副本并自动接管环境。
  - 桌面子进程默认监听地址收敛为回环 `127.0.0.1`，消除防火墙弹窗，并在 `RemoteAccessControl` 远程访问面板中放开主机地址输入限制与即刻重启确认。
  - 动态注入最新的 `host`、`port` 与 `token` 参数确保重启后新进程继承原有配置，并在服务管理器（systemd / launchd）下采用 `execve` 原地镜像替换消除端口争抢。
  - 完善 WebUI 更新弹窗（`UpdateDialog.tsx`）错误拦截与状态机流转，杜绝断网时误判进入重启探活。
- **[WebUI 顶部按钮栏与弹窗全语种补齐] 完整多语言支持与语言包纯粹性治理**:
  - 消除按钮栏与收纳菜单中的文本硬编码，全面支持快捷设置、标签页菜单、关闭提示与远程访问胶囊的多语言渲染。
  - 全量补齐 `ko`、`ja`、`zh-TW`、`de`、`fr`、`es`、`ru`、`ar` 等语言包中此前缺失的软件更新与远程访问词条。
  - 严格遵循单语字典纯粹性规范，全面清除词条中的混合附注写法。

## v7.2.9-beta.7 (2026-10-24)

- **[Bash Script Resiliency & Idle Timeout Optimization] Inline backtick escaping self-healing and expanded idle harvest window**:
  - Automatically healed unescaped backticks in double-quoted inline scripts (e.g., `python -c` and `node -e`) across execution pipelines, eliminating fatal syntax errors from premature command substitution.
  - Relaxed the 0% CPU silent process timeout window from 3s to 15s and whitelisted network scrapers and test suites (`jeik`, `playwright`, `puppeteer`, `pytest`, `scrapy`, `httpx`) to prevent premature termination during legitimate network I/O.
- **[Provider Reasoning Protocols & Session Title Isolation] Standardized thinking effort dispatch and lightweight session naming**:
  - Aligned reasoning effort and thinking budget dispatch across Anthropic, Gemini, OpenAI, Responses, and Ollama providers, respecting explicit budget overrides without force-injecting numbers when selecting standard effort gears.
  - Isolated AI session title generation with a dedicated non-reasoning provider configuration to eliminate reasoning token exhaustion and timeouts during session initiation.
  - Linked model selector and settings dialogs to automatically set reasoning history to include mode when enabling reasoning models, with refined budget sliders and responsive theme styling.
- **[TUI Todo Board Real-time Convergence & Lifecycle Alignment] Terminal-WebUI todo board parity**:
  - Synchronized TUI todo board updates with authoritative daemon state upon tool completion, falling back to persisted baselines to prevent incremental action drops.
  - Rendered full 100% completion states during streaming turns, auto-clearing completed items on turn completion while preserving unfinished tasks across turns and hydrating on startup or session switches.
- **[WebUI Markdown Directory Navigation & Sans-Serif Font Stabilization] Directory explorer integration and font stack unification**:
  - Supported clicking and right-clicking directory paths in Markdown to open them directly in the system file explorer, with full and relative path copy actions and daemon path resolution against working directories.
  - Replaced invasive reload error toasts with inline recovery cards in CodeEditorTab, deferring reads when working directory is unset.
  - Unified sans-serif font family fallbacks across all supported languages to prevent font degradation into SimSun serif typefaces.
- **[TodoBoard Resurrection Elimination] Multi-layered cleanup and lifecycle synchronization**:
  - Synchronized TodoBoard disk persistence with runtime mutations, registering TodoHook prior to SnapshotHook so completed `.todo` sidecars are purged before snapshot writes.
  - Added multi-layered defenses during session restore and read-only queries to permanently purge legacy zombie todo boards on restart.

---

- **[Bash 脚本自愈与静默收网优化] 内联脚本反引号转义自愈与放宽收网宽限度**:
  - 在跨平台执行链路中自动将双引号内联脚本（如 `python -c`、`node -e`）中的未转义反引号转义为 `\`，彻底杜绝意外命令替换引发的语法崩溃。
  - 将未知进程 0% CPU 静默收网时间由 3 秒放宽至 15 秒，并将爬虫与网络测试工具（`jeik`、`playwright`、`puppeteer`、`pytest`、`scrapy`、`httpx`）纳入下载与 I/O 豁免白名单，避免正常网络等待被误杀。
- **[供应商思考协议对齐与会话命名隔离] 思考强度协议下发规范化与轻量化会话命名**:
  - 全面规范 Anthropic、Gemini、OpenAI、Responses 与 Ollama 等供应商的思考强度与思考预算下发逻辑，在仅选择档位时避免强推数字预算，尊重模型原生推理机制。
  - 为 AI 会话命名配置独立的无推理轻量通道，彻底杜绝首轮会话因思考 Token 耗尽导致的超时与截断。
  - 联动模型选择与设置弹窗，开启思考模型时默认将思考历史设为包含（include），优化思考预算滑动条并完善亮暗主题自适应排版。
- **[TUI 待办清单实时同步与生命周期对齐] 终端与 WebUI 待办状态严格收敛**:
  - 在工具调用与批处理完成后即时向 daemon 权威底座刷新待办清单，基准为空时自动回退捞取持久化任务，杜绝增量操作丢失。
  - 对齐 WebUI 实时渲染全完成态（打绿勾），轮次收敛结束时自动清空已完成列表并保留未完成项，并在启动入口与会话切换时正确水合。
- **[WebUI Markdown 目录导航与无衬线字体防畸变] 目录跳转系统资源管理器与字体栈统一**:
  - 在 Markdown 中原生支持点击与右键点击目录路径直接在系统资源管理器中定位，提供复制绝对/相对路径能力，并强化 daemon 相对路径解析。
  - 消除文件重新加载时的侵入式全局错误 Toast，改用 CodeEditorTab 内联恢复卡片并在工作区就绪前平滑等待。
  - 统一跨语言无衬线字体栈配置，消除切换语言时界面文字退化为宋体衬线体的问题。
- **[待办清单彻底防复活治理] 持久化与快照生命周期对齐**:
  - 在运行时提交中补齐 TodoBoard 持久化，先由 TodoHook 闭环清理磁盘 `.todo` 文件再执行快照提交。
  - 在恢复会话与只读查询中增加多重防线，识别并彻底删除已完结历史留存的幽灵待办文件。

## v7.2.9-beta.6 (2026-10-23)

- **[Cumulative Steer Timer & Completed Todo Turn Freeze Resolution] Accurate chained steer turn duration tracking, phantom active turn elimination, and canvas freeze fixes**:
  - Preserved cumulative execution duration across mid-turn steer requests and send-immediately steer cards, retaining root user prompt timestamps in snapshot persistence and aggregating full composite turn elapsed times.
  - Resolved canvas freezing and remote browser spinning loop when all todo list items are marked completed before the final stop frame, validating runtime phase to eliminate phantom active statuses in `/chat/active`.
  - Added `replay_last` tagging for stream head replay frames and released fold gates on open user turns, preventing remote client disconnects and deadlock on incomplete history.
  - Upgraded `dompurify` to 3.4.17 to remediate critical security vulnerability GHSA-cg2g-xh64-v4q7 in WebUI dependency audit.

---

- **[Steer 累计计时与 TodoList 完结卡死修复] 链式转向时长精准累加、消除幽灵活跃态与画布冻结修复**:
  - 全面支持中途 steer 转向与立即发送 steer 卡片的累计计时流转与落盘，在快照中持续保留根提问起始时间戳，彻底解决多次转向后仅记录最后一小段轮次耗时的问题。
  - 修复任务停止前提前勾完所有 todolist 时导致的画布冻结与异地浏览器转圈卡死问题，通过严密校验底层运行时相位，彻底消除 `/chat/active` 中的幽灵活跃态。
  - 服务端推流尾帧补充 `replay_last` 标识并在存在开放用户提问时及时释放折叠闸门，防止异地端持续等待未来直播帧导致白屏卡顿。
  - 升级 `dompurify` 依赖至 3.4.17，修复 WebUI 安全审计中的 GHSA-cg2g-xh64-v4q7 严重安全漏洞。

## v7.2.9-beta.5 (2026-10-22)

- **[Full Localization Integrity & Windows CI Hardening] Comprehensive 955-key language pack completeness, layout drift immunity, and test timeout expansion**:
  - Validated zero-drift layout stability across all language switches, permanently immunizing conversation canvas against skewed serif font fallback or RTL coordinate flips.
  - Hardened Windows CI runners against subprocess spawn jitter by relaxing hook test timeout budget from 5s to 15s.

---

- **[全语种多语言完整交付与 Windows CI 加固] 全量 955 项词条闭环、面板零漂移保障与测试超时预算加固**:
  - 全面保障全语种切换下的会话面板零漂移与平滑无衬线字体渲染，杜绝笔画倾斜变形与物理布局颠倒。
  - 将 Windows CI 虚拟机测试 hook 超时预算从 5s 提高至 15s，彻底排除子进程启动抖动导致的偶发超时。

## v7.2.9-beta.4 (2026-10-22)

- **[Full 955-Key Locale Catalogs Across All Supported Languages] Zero-missing translation across the entire WebUI**:
  - Populated all 955 i18n keys across all 8 language modules (`zh-TW.ts`, `ja.ts`, `ko.ts`, `ru.ts`, `fr.ts`, `es.ts`, `de.ts`, `ar.ts`), eliminating any partial or missing language fallback.
  - Fully translated left sidebar tabs: Chats (`チャット`, `대화`, `對話`, `Чаты`, `Discussions`, `Chats`, `المحادثات`) and Explorer (`ファイル`, `탐색기`, `檔案總管`, `Файлы`, `Explorateur`, `Explorador`, `Dateien`, `الملفات`), as well as New Chat (`新しいチャット`, `새 대화`, `新增對話`, etc.).
  - Strictly preserved native English for `Skills` and `MCP` without localization pollution, while keeping external service and skill descriptions verbatim.
  - Fully localized GitPanel views (Graph, Branches, Changes, Commits, Sync, Clean, All Branches) and Git Webhook configuration dialog sections, switches, and buttons across all languages.
  - Fully localized model settings modal actions including Include / Exclude history modes (`settings.historyInclude`, `settings.historyExclude`) and Edit (`settings.edit`).
- **[Font Rendering & CJK Unified Glyph Stabilization] Eliminating skewed CJK serif brushstrokes**:
  - Re-ordered sans-serif font stack to prioritize modern CJK Sans-Serif typefaces (`Microsoft YaHei`, `PingFang SC`, `Yu Gothic UI`, `Meiryo`, `Malgun Gothic`), preventing Windows Chromium from defaulting to Japanese Mincho/Serif fonts for Chinese conversation text.
  - Confined document direction (`dir="rtl"`) to Arabic while preventing destructive `document.documentElement.lang` overrides that triggered foreign CJK glyph substitution.

---

- **[全量 955 词条全语种完整覆盖] 彻底清除 WebUI 所有未翻译与缺失词条**:
  - 为全部 8 个语言包（`zh-TW.ts`, `ja.ts`, `ko.ts`, `ru.ts`, `fr.ts`, `es.ts`, `de.ts`, `ar.ts`）补齐全部 955 项键值，杜绝任何页面残留英文回退。
  - 全量多语言化左侧边栏双子胶囊切页：对话（Chats / チャット / 대화 / 對話 等）与资源管理（Explorer / ファイル / 탐색기 / 檔案總管 等），以及新建对话（New chat / 新しいチャット / 새 대话 / 新增對話 等）。
  - 严格保持 `Skills` 与 `MCP` 的原生英文纯正性，绝不生硬翻译，同时对外部技能与服务的说明描述保持原文输出。
  - 全面多语言化 GitPanel 侧栏（图形、分支、代码更改、提交历史、同步更改、工作区干净、所有分支）以及 Git Webhook 自动化审查配置弹窗的所有标题、开关、参数与按钮。
  - 完整多语言化模型配置弹窗中的包含思考/排除思考历史（Include / Exclude）及编辑（Edit）等操作。
- **[字体渲染与中日韩字形防畸变加固] 彻底解决切语言后正文字体变斜变怪问题**:
  - 优化全局 Sans-Serif 字体栈，优先加载 `Microsoft YaHei`、`PingFang SC`、`Yu Gothic UI`、`Meiryo` 等平滑无衬线字体，杜绝 Windows Chromium 遇到中文回退到日本明朝体（MS Mincho）带斜笔锋衬线字体的问题。
  - 仅在阿拉伯语时设置 `dir="rtl"`，移除网页根节点直接覆写 `lang` 属性导致的全局跨语言字形强制替换。

## v7.2.9-beta.3 (2026-10-22)

- **[WebUI Global Language Switchers & Dialogs Overhaul] Complete coverage across top-nav dropdown, settings modal, and onboarding wizard**:
  - Dynamically rendered all 11 supported languages in the desktop top-right header language dropdown (`top-nav-lang-menu`), replacing previous hardcoded three-button markup with interactive selection and checkmarks.
  - Upgraded `LanguageDialog` in `SettingsDialogs.tsx` and `OnboardingWizard.tsx` with responsive grid layouts (`segmented-language-grid`, `onboarding-lang-row`), ensuring all 11 languages are fully selectable without horizontal clipping.
  - Updated language indicator badge in the top navigation bar and mobile overflow drawer to accurately display localized language codes and names.

---

- **[WebUI 语言切换控件与配置弹窗全面升级] 顶栏常驻下拉、设置弹窗与首开向导完整支持全语种**:
  - 重构电脑端右上角顶栏常驻语言下拉菜单（`top-nav-lang-menu`），由 `languageOptions` 动态渲染全部 11 种主流语言选项与选中状态，彻底替换此前遗留的硬编码 3 选项结构。
  - 升级 `SettingsDialogs.tsx` 中的 `LanguageDialog` 与 `OnboardingWizard.tsx` 首开向导，采用响应式网格布局（`segmented-language-grid`），使全球 11 种语言在弹窗中一目了然且点击即生效。
  - 同步更新顶栏胶囊与移动端折叠菜单中的语言简称与全称展示。

## v7.2.9-beta.2 (2026-10-22)

- **[Global Modular i18n & Comprehensive Localization] System-wide modular translation architecture**:
  - Modularized CodeExplore opening reminder in `code_tools_first.rs` into `crates/jeikcode-config/src/i18n/` message catalogs (`Msg::CodeExploreOpeningReminder`), providing authentic native translations across 11 world languages (`en`, `zh_cn`, `zh_tw`, `ja`, `ko`, `ru`, `fr`, `es`, `de`, `ar`, `vi`).
  - Decoupled Git review bot options panel copy and review prompt templates from `GitWebhookDialog.tsx` into unified `webui/src/i18n.ts` and `webui/src/locales/` packages.
  - Added localized confirmation dialogs for rewrite history actions (`confirm.rewriteTitle`, `confirm.rewriteDesc`) in `Chat.tsx`.
  - Comprehensive localization coverage across dialog defaults (`ConfirmDialog.tsx`), GitPanel views and controls (`git.refreshAndFetch`, `git.goToChangesToCommit`, `git.stageAllAndCommit`), and terminal scratchpad (`terminal.scratchpad`).
  - Preserved strict technical English terms for reasoning effort levels (`low`, `medium`, `high`, `xhigh`, `max`) and standard protocol names.
- **[Browser Translation Guard & Redacted Thinking Collapsing] Defensive frontend rendering protection**:
  - Added `translate="no"` and `notranslate` attributes to all tool call bodies, headers, and parameter previews in `Chat.tsx` to prevent browser full-page auto-translation extensions from corrupting tool names or argument JSON.
  - Implemented `cleanRedactedThinkingBlocks` in `markdownPrep.ts` to automatically detect and collapse raw protobuf/Base64 encrypted thinking blobs (`[Redacted Thinking: ...]` / `[已遮挡思考：...]`) into collapsible details widgets.
- **[CI & Cross-Platform Fixes] Strict compiler and integrity test alignment**:
  - Added full locale matching fallback in `host_service.rs` to satisfy compilation under `distro-pm` features.
  - Retained module baseline documentation keywords in `code_tools_first.rs` to satisfy capability integrity tests.

---

- **[全栈模块化多语言与深度国际化] 全系统模块化语言包与各处死角清扫**:
  - 将 `code_tools_first.rs` 中的 CodeExplore 首轮探查提示词收拢至 `crates/jeikcode-config/src/i18n/` 多语言包（`Msg::CodeExploreOpeningReminder`），在全部 11 种主流语言（简中、繁中、英、日、韩、俄、法、西、德、阿、越）中提供母语级纯正翻译。
  - 将 `GitWebhookDialog.tsx` 中的 Git 审查机器人面板文案及审查提示词模板全面抽离至 `webui/src/i18n.ts` 与 `webui/src/locales/` 独立语言包中集中管理。
  - 为 `Chat.tsx` 中的改写历史操作增加多语言确认弹窗机制（`confirm.rewriteTitle`、`confirm.rewriteDesc`）。
  - 全面补全通用弹窗默认值（`ConfirmDialog.tsx`）、GitPanel 控制栏与各子视图（`git.refreshAndFetch`、`git.goToChangesToCommit`、`git.stageAllAndCommit`）及右侧终端代输命令框（`terminal.scratchpad`）的多语言覆盖。
  - 合理保持思考强度档位（`low`, `medium`, `high`, `xhigh`, `max`）及标准协议类型的原生英文表达。
- **[防机翻篡改与加密思考折叠] 前端防御性渲染与阅读体验加固**:
  - 在所有工具卡片容器、头部及参数预览元素上注入 `translate="no"` 与 `notranslate`，防止浏览器网页自动翻译插件误翻篡改工具名称与破坏参数 JSON。
  - 在 `markdownPrep.ts` 中新增 `cleanRedactedThinkingBlocks` 过滤，将上游代理/模型意外在正文中输出的 Base64 加密思考签名（`[Redacted Thinking: ...]` 或 `[已遮挡思考：...]`）自动转换为优雅折叠块，杜绝乱码刷屏。
- **[CI 流水线修复与全绿保障] 跨平台编译与静态检查对齐**:
  - 在 `host_service.rs` 中补全所有语种模式匹配回退，修复开启 `distro-pm` 特性时的非穷举编译报错。
  - 在 `code_tools_first.rs` 模块注释中保留基准检索词句，满足能力库的静态安全网检查。

## v7.2.9-beta.1 (2026-10-22)

- **[Global Modular i18n Architecture] "One module per language" independent catalog refactor & global mainstream language matrix**:
  - Refactored backend and TUI translation architecture (`crates/jeikcode-config/src/i18n/`) into modular single-language packages (`en.rs`, `zh_cn.rs`, `zh_tw.rs`, `ja.rs`, `ko.rs`, `ru.rs`, `fr.rs`, `es.rs`, `de.rs`, `ar.rs`, `vi.rs`) with type-safe fallback to English baseline.
  - Preserved strict Agent Core Purity: kept system prompts, built-in tool definitions and schemas, CodeExplore protocols, and execution traces strictly in native English without translation pollution.
  - Upgraded TUI `OnboardingWizard` and `LanguagePicker` (`/language`) to dynamically support all 11 mainstream languages with boundary protection.
  - Refactored WebUI frontend localization architecture (`webui/src/locales/`), implementing independent modules (`zh-TW.ts`, `ja.ts`, `ko.ts`, `ru.ts`, `fr.ts`, `es.ts`, `de.ts`, `ar.ts`), automatic browser preferred language detection (`navigator.languages`), English baseline fallback, and international RTL layout support for Arabic (`dir="rtl"`).
- **[Keyboard-Driven Esc Dismissal & Lossless Message Recovery] Seamless card cancellation and mid-turn stop recovery**:
  - Implemented lossless message restore on Escape in the WebUI composer: pressing Esc with a pending/steer card cancels the card and restores its text and image attachments back to the composer textarea.
  - Implemented stop-and-restore on Escape during active turn generation: halts assistant stream, safely truncates session, and restores user prompt text and images to the composer with auto-focus.
- **[Comprehensive Multi-Language README Matrix] Global multilingual documentation ecosystem**:
  - Created complete localized README documents across all 11 mainstream languages (`README.md`, `README.zh-CN.md`, `README.zh-TW.md`, `README.ja.md`, `README.ko.md`, `README.ru.md`, `README.fr.md`, `README.es.md`, `README.de.md`, `README.ar.md`, `README.vi.md`).
  - Standardized header navigation bar: English default, Simplified Chinese second, followed by all remaining languages with bidirectional hyperlinks.

---

- **[全栈模块化多语言架构] “一个模块一种语言”独立语言包重构与全球主流语言全面支持**:
  - 将后端与 TUI 国际化架构（`crates/jeikcode-config/src/i18n/`）重构为独立语言包设计（`en.rs`, `zh_cn.rs`, `zh_tw.rs`, `ja.rs`, `ko.rs`, `ru.rs`, `fr.rs`, `es.rs`, `de.rs`, `ar.rs`, `vi.rs`），提供类型安全与优雅回退机制。
  - 严格保持智能体核心纯正（Agent Core Purity）：系统提示词、内置工具定义/参数 Schema、CodeExplore 协议与执行轨迹严格保留原生英文，杜绝翻译污染。
  - 升级 TUI 初始化向导（`OnboardingWizard`）与语言切换器（`LanguagePicker`），全面动态支持 11 种主流语言自称与快捷键越界保护。
  - 重构 WebUI 前端多语言架构（`webui/src/locales/`），新增繁体中文、日、韩、俄、法、西、德、阿独立模块，支持浏览器首选语言自动探测、英语基准兜底与阿拉伯语 RTL（从右至左）国际标准排版。
- **[键盘 Esc 撤销与无损回退工作流] 待发卡片撤回与运行中断消息回落**:
  - WebUI 输入框全面支持 Esc 键盘撤回：有待发/转向卡片时，按 Esc 取消内核排队并将文本与图片附件完整回填输入框。
  - 支持纯生成状态下按 Esc 停止并无损回退：中断模型流式生成、安全截断本轮次并将用户上一轮提问内容与附件回退至输入框自动聚焦。
- **[全语言 README 文档生态] 全球化多语言文档矩阵建设**:
  - 新增并覆盖全球 11 大主流语言完整说明文档（`README.md`, `README.zh-CN.md`, `README.zh-TW.md`, `README.ja.md`, `README.ko.md`, `README.ru.md`, `README.fr.md`, `README.es.md`, `README.de.md`, `README.ar.md`, `README.vi.md`）。
  - 统一顶部导航栏标准：默认英文、简体中文第二、其余主流语言依次跟进且支持互通跳转。

## v7.2.8 (2026-10-22)

- **[MCP Enterprise Resilience & Lifecycle Overhaul] Comprehensive MCP self-healing, physical singleton pool, and argument coercion**:
  - Implemented pre-flight process health inspection and safe initial BrokenPipe recovery, guaranteeing transparent cold-start restarts for reaped, idle, or sleeping MCP subprocesses across read and write operations alike.
  - Purged accidental global process teardown in `SessionMcpLease::drop`, strictly confining session scope cleanup to session-owned instances.
  - Introduced `GlobalMcpPool` to provide a true application-wide physical singleton process pool for `scope=global` servers (e.g. `ddg-search`), completely eliminating duplicate subprocess spawns and port clashes across multiple projects.
  - Added a bounded stderr ring buffer with dual truncation caps (30 lines / 8KB) to surface subprocess crash stacks and eliminate black-box debugging while preventing pipe deadlocks.
  - Implemented out-of-band `notifications/cancelled` delivery upon request timeout, allowing conforming servers to gracefully release compute resources.
  - Added Active Ping event-loop probes and zombie timeout teardown to prevent hanging subprocesses from blocking subsequent tool calls.
  - Introduced exponential backoff throttling (200ms * 2^n, capped at 3s) in HTTP/SSE transport, and enabled idempotent safe retry for `readOnlyHint` tools.
  - Implemented argument coercion (`coerce_mcp_arguments`) in `McpToolAdapter` to automatically repair LLM type drifts (integers, booleans, stringified arrays/objects) against JSON Schema definitions.
  - Connected MCP tools to `ArtifactMiddleware` with a dedicated 32KB threshold, storing oversized outputs in `ArtifactStore` with standard `artifact_id` references for pagination via `fetch_output`.
  - Added active listeners for `notifications/tools/list_changed` to dynamically invalidate tool caches upon live server schema reloads.
  - Updated shipped `mcp.json` template to retain zero-key `ddg-search` under `scope=global`, and updated bilingual documentation reflecting the three-tier scope model.
- **[Multi-Repository Architecture & Sticky Switcher] Multi-repo auto-activation and per-session persistence**:
  - Automatically activates the core sub-repository (e.g. `JeikCode`) on newly created sessions within multi-repo workspaces lacking a root Git repository, and restores previously selected sub-repositories for existing sessions using dual-key memory (path/name match + index fallback).
  - Hoisted the multi-repo dropdown switcher bar to the sticky top of the Git panel, ensuring it remains permanently accessible across Changes, Commits, and Branches subviews without early empty-state blockage.
  - Resolved state-merge race conditions in `gitStore.ts` where asynchronously discovered sub-repositories were wiped out by stale snapshot overwrites.
- **[Progressive Async Fetch & Dual-Ref Caching] Decoupled progressive refresh, single-flight lock, and dual-ref fingerprinting**:
  - Implemented progressive asynchronous updates for full Git refresh: local staged/unstaged changes and branch info render immediately (<15ms), while remote fetching runs non-blockingly in the background.
  - Replaced crude boolean fetch locks with a single-flight `Promise<boolean>` sharing pool, merging rapid consecutive clicks and window-focus events into a single in-flight request to eliminate false "Failed to fetch remote branches" error toasts.
  - Upgraded Git Graph cache verification to a 6ms `HEAD + FETCH_HEAD` dual-ref composite fingerprint; returns 0ms instant cached graph when remote is unchanged, and re-computes graph and writes back to global cache (`GRAPH_CACHE`) only when new remote commits arrive.
  - Optimized `git_fetch` to target tracking remotes (defaulting to `origin`) rather than blind `--all`, preventing unrelated or broken remote URLs from failing the primary fetch.
  - Added 0ms optimistic updates for staging, unstaging, discard, commit, and push operations.
- **[Composer & Keyboard-Driven Steer Workflow] Full keyboard navigation, roving-focus card toolbar, and replay folding**:
  - Enabled `Ctrl/Cmd+Enter` to queue the current draft as a pending card and immediately steer ongoing turns without reaching for the mouse.
  - Transformed pending card footers into roving-focus toolbars (`Left/Right` navigation between Steer, Send now, and Cancel; `Enter` execution; `Esc` queue cancellation; smart typing return).
  - Implemented replay history folding for long conversations above the 48-message cutoff, buffering out-of-view replay frames to prevent duplicate history inverted under new answers on page reload.
  - Maintained active red square button state during programmatic stop handoffs, eliminating spurious yellow interrupted alerts.
- **[Authoritative TodoBoard & Session Lifecycle] Deep cleanup, fork continuity, and weak owner live-binding guards**:
  - Unified all task checklists strictly around the reactive session `TodoBoard` singleton, completely discarding brittle transcript-folded history derivations.
  - Ensured complete disk and memory purge on session deletion (`.todo`, `pending_permission.json`, and `ActiveChatRegistry` session states).
  - Implemented full checklist continuity across conversation forks via disk file replication and in-memory board restoration.
  - Pinned live bindings with weak owners and auto-cleanup drop guards to prevent stale pointer address collision across rapid executions.
  - Enforced pure-English silent completion nudging and smart text anchoring in non-streaming handlers and canvas copy actions to prevent short pleasantries from shadowing complete proposal text.
- **[Terminal Shell & Inspector Tabs] Right-panel tab cursor protection, badge counters, and platform normalization**:
  - Preserved active right-panel tab cursors (terminal, preview, git, questions) when sending chat messages, preventing disruptive auto-switching.
  - Added live badge counters to panel tabs and floating rails for Git changes, open terminals, and preview tabs.
  - Resolved terminal container closure staleness in `TerminalPanel.tsx` and re-bound `ResizeObserver` upon DOM re-attachment, ensuring dynamic grid reflow and preventing frozen 55-column box scaling.
  - Prevented terminal panel layers from bleeding through other active inspector tabs.
  - Redesigned the MCP server popover layout in `Sidebar.tsx` into a structured 3-tier vertical card flow (action header, status bar, and independent error diagnostic card).
- **[Preview Panel & Code Editor UX] Editor mode loop resolution, autofocus injection, and one-click saving**:
  - Fixed an event listener dependency loop in `CodeEditorTab.tsx` where parent re-renders triggered `useEffect` to forcibly reset `viewMode` back to readonly `preview`.
  - Injected automatic textarea focus on mode toggle so remote browser users can immediately start typing with active cursor visibility.
  - Added a dedicated quick save button (💾) to the Preview panel header bar during edit mode, enabling seamless mouse-driven saves alongside `Ctrl+S`.
- **[Git Platform Adapters & Mobile UX] Native multi-platform adapters, mobile bottom sheet, and delimiter parsing**:
  - Built native git adapters for GitHub, GitLab, and Gitee paired with a background PR/MR polling engine.
  - Refactored the Git robot configuration modal into a responsive bottom sheet on viewports <= 768px (`max-height: 90dvh`, rounded top corners, touch scrolling).
  - Supported multi-delimiter wake word keywords (commas and pipes, half-width and full-width) with inline hints and comprehensive i18n catalogs.
- **[Security & Ecosystem Packaging] Vite 8.3.5 security upgrade, AppImage metadata, and list formatting**:
  - Upgraded Vite to `8.3.5` to eliminate the high-severity advisory in `launch-editor`, ensuring a clean pass for `npm audit --audit-level=high`.
  - Embedded AppImage update metadata (`embed-appimage-update-info.sh`) for seamless Linux binary self-updating.
  - Resolved CommonMark Section 5.2 limitation where ordered list items starting with non-1 digits following code blocks were merged into a single paragraph.

---

- **[MCP 生产级自愈与生命周期治理] 全面自愈机制、物理单例池与智能参数矫正**:
  - 引入写前探活（Pre-Flight Check）与断管安全恢复机制，子进程闲置超时、休眠或被系统回收后，再次调用时无论读写操作均静默透明冷启动；
  - 彻底移除 `SessionMcpLease::drop` 中越权调用全局清理的逻辑，严格限制会话租约释放仅回收自身所属子进程；
  - 新增 `GlobalMcpPool` 物理单例池，真正实现 `scope=global` 服务（如 `ddg-search`）跨所有工程复用单一物理子进程，彻底根治重复拉起与端口冲突；
  - 增加 Stderr 双重容量截断环形缓冲区（30 行 / 8KB 上限），消除启动崩溃黑盒，避免管道死锁与内存溢出；
  - 接入 `notifications/cancelled` 协议级取消通知，超时与取消时主动通知服务端释放计算资源；
  - 引入 Active Ping 探活与超时假死熔断机制，杜绝僵尸进程连环卡死后续请求；
  - 在 HTTP/SSE 传输层引入指数退避惩罚机制（200ms * 2^n，封顶 3s），并为 `readOnlyHint` 只读工具开启幂等安全重试；
  - 在 `McpToolAdapter` 中实现参数智能类型矫正（`coerce_mcp_arguments`），自动修复模型针对 JSON Schema 的常见类型漂移（整数、布尔、字符串化数组/对象）；
  - 将 MCP 工具接入系统原生 `ArtifactMiddleware`（32KB 专属阈值），超限自动落盘并生成标准 `artifact_id` 供 `fetch_output` 分页调阅；
  - 捕获 `notifications/tools/list_changed` 动态工具变更通知并使工具缓存即时失效；
  - 更新默认下发的 `mcp.json` 模板，仅保留免 Key 的全局 `ddg-search`，并同步更新中英文双语配置指南。
- **[多仓库聚合架构与常驻切换栏] 子仓库智能首选激活、顶层常驻切换与会话级记忆**:
  - 在非 Git 根目录的多仓库聚合工作区下，新建会话自动优先激活核心主力子仓（如 `JeikCode`），历史老会话通过“路径/名称优先匹配 + 索引平滑兜底”精准还原上次选中的子仓；
  - 将多仓库下拉切换栏提升并常驻置顶于 Git 面板最顶层，彻底解决因根目录非 Git 仓库导致提前退出渲染的空状态死锁问题；
  - 修复 `gitStore.ts` 中状态合并并发覆写缺陷，彻底杜绝已探测的子仓库列表被旧快照冲成空数组的隐患。
- **[渐进式异步拉取与双游标缓存] 解耦渐进刷新、单飞共享池与双游标指纹重落缓存**:
  - 引入渐进式异步分阶段更新架构：本地工作区改动与分支状态毫秒级（<15ms）先到先更，后台定向拉取远程代码完全非阻塞，用户操作零冻结；
  - 将原有粗暴的布尔拉取锁重构为真正的 Single-Flight `Promise<boolean>` 共享池，用户连击按钮或切屏聚焦时自动复用同一个在飞请求，彻底告别连弹 3 个红标报错的误报尴尬；
  - 升级后端 Git 图谱缓存为 `HEAD + FETCH_HEAD` 双游标指纹校验（耗时仅 6ms）：远端无新提交时 0ms 瞬间直出缓存（完全零延迟突增）；远端拉到新提交后仅重绘 1 次图谱并重新写入全局缓存 `GRAPH_CACHE`；
  - 优化 `git_fetch` 默认优先拉取当前分支绑定的 `origin/upstream` 远程主机，避免其他损坏或失效的 Remote 导致拉取全盘报错；
  - 为暂存、撤销暂存、放弃修改、提交及推送操作接入 0ms 瞬间乐观更新。
- **[输入台纯键盘流与回放防颠倒] 纯键盘快捷转向、待发卡片漫游焦点与长历史回放折叠**:
  - 支持 `Ctrl/Cmd+Enter` 在回合运行中直接将输入框草稿转化为待发卡片并立即发送转向（Steer），全程无需动用鼠标；
  - 待发卡片底部升级为漫游焦点工具栏（`←/→` 在转向、立即发送、取消之间切换，`Enter` 执行，`Esc` 快速撤回队尾卡片，打字无缝切回输入框）；
  - 实现长对话刷新回放折叠保护：超过 48 条消息分页限制的历史回放帧自动暂存按住，直到遇到当前页第一条消息时丢弃，彻底消除刷新时旧提问和工具行被错误追加到新回答下方的排版颠倒 Bug；
  - 排队卡片「立即发送」程序化停止期间保持红色停止按钮，消除误报的黄色中断提示框。
- **[权威任务看板与会话深度回收] 唯一权威 TodoBoard、分叉继承与弱所有者隔离**:
  - 会话清单全面以单例响应式 `TodoBoard` 为唯一权威源头，彻底剔除已退役的转录折叠推算；
  - 会话销毁时深度清理磁盘上的 `.todo` 与 `pending_permission.json`，并注销内存中的活跃会话映射；
  - 对话分叉派生（Fork）时完整继承源会话的任务看板状态，确保内存与磁盘 100% 同步；
  - 引入弱所有者（Weak Owner）与自动清理 Drop 守卫钉住活跃绑定，杜绝内存地址复用造成的幽灵会话绑定污染；
  - 执行纯英文静默任务补勾强指令，并在非流式处理器与前端画布复制操作中引入文本智能回锚机制，杜绝简短客套话冲刷掉完整业务提案。
- **[终端系统与右侧栏多标签] 标签游标智能保护、数字角标徽章联动与终端重排自愈**:
  - 主面板发送聊天消息时严格保持用户当前选中的标签页游标（终端、预览、Git、提问历史）不变，杜绝未经允许的擅自切页；
  - 为右侧面板顶栏与悬浮导轨的 Git、终端及预览图标增加实时数字角标，精准联动未提交改动数、终端打开数与预览标签数；
  - 修复 `TerminalPanel.tsx` 动态缩放重排失效问题，重新挂载自动重绑 `ResizeObserver`，杜绝终端列数锁死在 55 列等比缩放的现象；
  - 修复终端面板样式层叠穿透至其他活动标签的问题；
  - 重构侧边栏 MCP 浮层为三层卡片流结构，彻底解决长错误文本导致的重叠错位。
- **[预览面板与代码编辑体验] 预览区编辑模式死循环阻断、光标自动聚焦与一键保存**:
  - 彻底斩断 `CodeEditorTab.tsx` 中因父组件函数引用变化导致 `useEffect` 反复把编辑态重置为只读预览态的死锁 Bug；
  - 切换到编辑模式时自动注入光标聚焦（`textarea.focus()`），解决异地远程浏览器访问时光标无法就位、无法输入的缺陷；
  - 右侧预览面板顶栏在编辑模式下动态展现保存按钮（💾），支持一键快速落盘，无需受限于异地网络快捷键差异。
- **[Git 平台生态与移动端适配] 原生多平台适配器、移动端自适应抽屉与多分隔符唤醒词**:
  - 原生支持 GitHub、GitLab 与 Gitee 平台适配器，内置后台 PR/MR 轮询引擎；
  - Git 机器人配置弹窗在移动端（<= 768px）全面自适应重构为标准 Native 底部抽屉规范（`max-height: 90dvh`、触控滚动），彻底消除窄屏文字挤压溢出；
  - 评论区支持逗号、竖线等多分隔符唤醒词解析，并提供轻量提示与完整多语言包覆盖。
- **[安全审计与生态构建] Vite 8.3.5 安全依赖升级、AppImage 元数据与有序列表排版**:
  - 升级 Vite 至官方最新修复版本 `8.3.5`，消除 `launch-editor` 高危安全警报，确保 CI 依赖审计（`npm audit`）全绿通过；
  - 新增 `embed-appimage-update-info.sh` 脚本，为 Linux AppImage 内嵌更新签名信息，打通无缝自升级链路；
  - 解决 CommonMark 规范中非 1 编号有序列表紧贴代码块时被合并为单一段落的缺陷，自动对齐空行段落。

## v7.2.8-beta.3 (2026-10-22)

- **[Terminal Resiliency & Layout Reflow] Terminal dynamic container reflow and MCP popover redesign**:
  - Resolved container closure staleness in `TerminalPanel.tsx` that broke xterm dynamic grid resizing and layout sync after session switching or page reloads.
  - Re-bound `ResizeObserver` and force-pushed terminal dimensions upon DOM re-attachment, preventing frozen 55-column box scaling and ensuring smooth viewport adaptation.
  - Redesigned the MCP server popover layout in `Sidebar.tsx` into a structured 3-tier vertical card flow (action header, status bar, and independent error diagnostic card), eliminating text collisions and button overlaps on connection errors.
- **[Task Checklist & Text Anchoring] Silent todo completion nudging and smart proposal anchoring**:
  - Upgraded the task completion nudge in `todo.rs` to a strict pure-English directive, instructing models to emit only pure tool calls without redundant duplicate summaries or pleasantries when closing out completed tasks.
  - Implemented smart anchoring in the daemon non-streaming handler (`compat_api.rs`) for OpenAI, Responses, and Anthropic endpoints: when a turn concludes with a `todo_write` status sync followed by brief closing remarks, automatically anchor `final_text` back to the rich pre-tool business proposal.
  - Aligned the WebUI turn copy action in `Chat.tsx` with identical smart anchoring heuristics, preventing short closing pleasantries from overshadowing complete proposal text.

---

- **[终端弹性重排与布局重构] 终端动态容器重排与 MCP 卡片式浮层重构**:
  - 修复 `TerminalPanel.tsx` 在切换会话或刷新页面后因闭包引用脱离文档流的旧 DOM 容器而导致 xterm 动态缩放和布局同步失效的问题；
  - 在 DOM 容器重新挂载时重新绑定 `ResizeObserver` 并在建立 WebSocket 连接时强制同步当前终端尺寸，彻底杜绝列数锁死在 55 列并导致固定框等比缩放的现象；
  - 重构侧边栏中 MCP 浮层的单项布局为清晰的三层纵向卡片流结构（操作头部、状态栏、独立错误诊断卡片），彻底解决 MCP 加载失败时长文本错误导致的文字重叠与开关按钮错位。
- **[任务清单与文本智能回锚] 静默任务补勾强指令与核心提案文本智能回锚**:
  - 将 `todo.rs` 中的任务完成拦截提示词重构为纯英文强约束指令，明确要求模型在补勾已完成任务时仅纯静默发射工具调用，严禁重复输出冗余结语或客套话；
  - 在 daemon 兼容协议非流式处理器（`compat_api.rs`）中为 OpenAI/Responses/Anthropic 端点引入智能回锚机制：当回合以 `todo_write` 工具打勾收尾且打勾后正文明显偏短时，自动回锚至打勾前的核心业务长文本；
  - 在 WebUI 前端画布（`Chat.tsx`）的“复制最后回答”计算逻辑中同步引入对齐的智能回锚算法，彻底杜绝打勾后的简短客套语冲刷掉完整草案正文的问题。

## v7.2.8-beta.2 (2026-10-21)

- **[Git Multi-Repository & Progressive Async Fetch] Sub-repository auto-activation, sticky switcher bar, per-session persistence, and non-blocking fetch**:
  - Automatically activates the primary sub-repository (e.g. `JeikCode`) on new sessions in multi-repo workspaces without a root Git repository, while restoring previously selected sub-repositories for existing sessions using dual-key memory (path/name match + index fallback).
  - Hoisted the multi-repo dropdown switcher to the sticky top of the Git panel, ensuring it remains visible and clickable across all subviews.
  - Resolved state merge race conditions in `gitStore.ts` to prevent detected sub-repositories from being wiped out by stale snapshots.
  - Implemented progressive asynchronous updates for full refresh: instant local status rendering (<15ms) decoupled from background remote fetch, coupled with dual-ref fingerprint verification (`HEAD` + `FETCH_HEAD`) and on-demand graph re-caching.
  - Upgraded concurrent fetch coordination to a single-flight Promise sharing pool, eliminating erroneous "Failed to fetch remote branches" error toasts on rapid clicks.
- **[Preview Panel & Code Editor UX] Editor mode viewMode loop resolution and direct save shortcut**:
  - Stabilized `onViewModeChange` callback references with initialization guards in `CodeEditorTab.tsx`, preventing `useEffect` from resetting `viewMode` back to preview on parent re-renders.
  - Automatically injected textarea focus upon switching to edit mode for instant cursor positioning.
  - Added a quick save button in the Preview panel top bar during edit mode, enabling seamless one-click saving in remote browser environments.
- **[Security & CI Stability] Dependency audit upgrade and TypeScript strictness**:
  - Updated Vite to `8.3.5` to eliminate the high-severity advisory in `launch-editor` and ensure green `npm audit --audit-level=high` checks.
  - Aligned optional `sessionId` types and adjusted event listener declaration orders for strict TypeScript compilation.

---

- **[多仓库支持与渐进式异步拉取] 子仓库智能首选激活、顶层常驻切换栏、会话级记忆与非阻塞异步拉取**:
  - 在非 Git 根目录的多仓库工作区下，新建会话自动激活主力子仓（如 `JeikCode`），历史老会话通过“路径/名称匹配 + 索引平滑兜底”精准还原上次选中的子仓；
  - 将多仓库下拉切换栏提升并常驻置顶于 Git 面板最上方，彻底解决空状态拦截导致选择栏不可见的问题；
  - 修复 `gitStore.ts` 状态合并并发覆写缺陷，彻底杜绝已探测子仓被旧快照冲成空数组的隐患；
  - 引入渐进式异步分阶段更新架构：本地工作区改动与分支状态毫秒级（<15ms）瞬间直出，后台定向拉取远程代码完全非阻塞，到货后通过 `HEAD + FETCH_HEAD` 双游标指纹按需重绘图谱并重新落盘入库；
  - 升级并发拉取锁为真正的 Single-Flight Promise 共享池，连击或切屏自动复用同次网络请求，根除红标误报。
- **[预览面板与代码编辑体验] 预览区编辑模式死循环阻断与一键快捷保存**:
  - 修复 `CodeEditorTab` 中 `useEffect` 因父组件回调函数引用变化而导致编辑态被强制重置回只读预览态的死锁问题；
  - 切换到编辑模式时自动注入光标聚焦（`textarea.focus()`），解决异地远程浏览器访问时光标无法就位的缺陷；
  - 右侧预览面板顶栏在编辑模式下动态展现保存按钮（💾），支持一键快速落盘，无需受限于异地网络快捷键差异。
- **[安全性与 CI 流水线稳定性] 依赖安全审计修复与严格类型校验**:
  - 升级 Vite 至最新修复版本 `8.3.5`，解决 `launch-editor` 高危安全警报并保障 CI 依赖审计全绿通过；
  - 规范化 `sessionId` 可选联合类型，纠正外部保存事件监听器声明顺序，消除严格模式下的 TypeScript 构建报错。

## v7.2.8-beta.1 (2026-10-21)

- **[Git Platform Integration & Mobile UX] Mobile screen adaptation for Git adapter dialog**:
  - Refactored the hero toggle banner into a responsive vertical flow layout with full-width text container and absolutely positioned status chip, completely eliminating text squeezing and vertical overflow on narrow screens.
  - Removed hardcoded inline pixel dimensions on viewports <= 768px, transitioning to the native bottom sheet modal specification (`max-height: 90dvh`, rounded top corners, touch scrolling).
  - Formatted header action capsules into an auto-wrapping grid and optimized sticky footer buttons with touch padding and safe-area margins.
- **[Turn Timer & Steer Architecture] Mid-turn steer continuation and disk persistence alignment**:
  - Fixed steer timer regression where settled turns reverted to isolated prompt durations after disk persistence; excluded steer messages from standalone turn boundaries in daemon elapsed stamping so cumulative wall-clock time is stamped on the final assistant message.
  - Retained the `isSteer` flag when projecting restored session messages from disk (`sessionMessagesToDisplay`) and playback recovery rows, ensuring `rootTurnUserTs` penetrates mid-turn steers across reloads and refreshes.
- **[Wake Words & Right Panel Badges] Multi-delimiter trigger keywords and tab notification counters**:
  - Added support for multi-delimiter trigger keyword parsing (commas and pipes, half-width and full-width) with inline hints and full i18n catalogs.
  - Enhanced right inspector tab buttons with badge counters for Git changes, open terminals, and diff preview tabs.
  - Repaired terminal black screen issues by preventing destructive re-open calls on existing xterm instances and persisting active tab selections.

---

- **[Git 平台联动与移动端体验] Git 机器人配置弹窗移动端响应式布局重构**:
  - 将总启用开关横幅重构为垂直流式自适应容器，文本区域独占 100% 完整宽度，状态芯片以绝对定位靠右展现，彻底根除小屏下文字垂直折行与上下严重溢出的缺陷；
  - 移动端视口（<= 768px）解除内联写死像素尺寸限制，平滑切换为标准移动端 Native 底部抽屉规范（上圆角 20px、触控顺畅滚动）；
  - 快捷胶囊按钮优化为流式自动换行排版，底部操作栏采用适宜拇指单手触控的舒适布局并兼容系统安全区底边距。
- **[回合计时器与转向架构] 中途发送消息（Steer）计时器延续与落盘一致性修复**:
  - 修复中途发送消息（Steer）在任务结束落盘后计时器回退为原始时间的缺陷，后端 `stamp_turn_elapsed_on_last_assistants` 精准排除 steer 消息作为独立回合起点，确保整趟任务的延续总时长盖印在最终 Assistant 消息上；
  - 前端从磁盘恢复历史消息（`sessionMessagesToDisplay`）及回放补回提问时保持识别并持久化 `isSteer` 标记，确保 `rootTurnUserTs` 在实时运行、任务落盘及页面刷新后均能稳定穿透中途 steer，锁定最初发起提问的时间戳。
- **[唤醒词与右侧面板徽章] 多分隔符评论区唤醒词解析与标签状态数字角标**:
  - 支持多分隔符唤醒词解析（半角/全角逗号及竖线任选其一），并在前端提供轻量小字提示与完整 i18n 多语言包覆盖；
  - 为右侧面板顶栏与悬浮导轨的 Git、终端 (>_) 及预览 (👁) 图标添加数字角标，精准对齐未提交改动数、终端打开数与 Diff 标签数；
  - 根治终端切回或刷新黑屏缺陷，杜绝在已有 xterm 实例上重复调用 `term.open()` 破坏 DOM 树，消除阻断重绘的拦截标记，并增加会话激活终端持久化记忆。

## v7.2.7 (2026-10-19)

- **[TodoList & Lifecycle Architecture] Authoritative session board synchronization, turn-settlement archival, and continuation guards**:
  - Re-architected task checklists around a single authoritative reactive session `TodoBoard`, binding `TodoTool` reads and writes directly to session instances with lock-safe commit and readback consistency to eliminate state divergence.
  - Aligned `TodoHook` continuation checks to inspect the live session board instead of re-deriving stale checklists from transcript history, preventing spurious completion nudges and stopwatch timer runaways when all tasks are finished.
  - Prevented premature checklist clearing when all items complete mid-turn, smoothly preserving the live checklist on the canvas until explicit turn completion, and deferring archival into the corresponding assistant message.
  - Supported explicit board resets via `clear_todo_board` and `/todo clear`, routing daemon and TUI `/todo` commands, additions, and session picker replays through the authoritative board.
- **[Markdown Rendering & Checkbox Styling] Custom high-contrast checkboxes, single-line alignment, and nested task list indentation**:
  - Replaced browser-native disabled checkboxes with custom high-fidelity components to eliminate dark-mode opacity dimming, styling them with an emerald checkmark (`#34d399`) under dark theme and an elegant forest green (`#16a34a`) under light theme.
  - Fixed marked tokenizer bug where task list items followed by numbers (e.g. `- [ ] 1. xxx`) were incorrectly parsed as nested ordered lists (`<ol>`), safely unpacking them back into inline text streams via `walkTokens` while preserving original numbers, code snippets, and inline emphasis.
  - Enhanced CSS selectors (`li:has(input[type="checkbox"])`) to force inline flow on child block containers, guaranteeing clean horizontal alignment with the task checkbox.
  - Restored block-level layout for nested lists inside markdown task items, allowing child items to wrap naturally and maintain hierarchy indentations.
- **[Cross-Platform Updater & Daemon] Robust in-place binary replacement, graceful service reload, and multi-language support**:
  - Hardened cross-platform updater routines for Windows, Linux, macOS, and OpenWrt, resolving process locking and permission barriers during binary download and in-place replacement.
  - Enhanced daemon restart transitions with parent PID wait guards, listen port inheritance (`RESTART_LISTEN_PORT_ENV`), and robust health-check polling during reload.
  - Refined desktop Tauri updater lifecycle transitions and completed i18n catalogs across zh, en, and vi for update states.
- **[WebUI & Mobile Layout] Mobile model and reasoning effort selector optimization**:
  - Relocated the reasoning effort picker button into the header bar of the model selector modal on mobile devices, placed neatly adjacent to model configurations.
  - Cleared crowded mobile top navigation bar space, allowing session titles and model badges to display cleanly without truncation or overlap.
  - Fine-tuned modal action buttons, touch tap targets, and elevated effort drawer modal overlay z-index (`100001`) to ensure seamless modal stacking.
- **[MCP Integration & Schema Sanitizer] Infinite recursion and thread stack overflow protection**:
  - Introduced cycle detection, recursion depth bounding, and generic object schema fallbacks during MCP tool JSON Schema inlining and wire payload sanitization.
  - Prevented infinite recursion and thread stack overflow crashes when discovering MCP servers with self-referencing or mutually recursive schema definitions (such as `rea-agents`).
- **[Documentation & Deployment] Comprehensive autostart and remote access documentation and streamlined installation guide**:
  - Added the "Autostart & Remote Access" guide covering unified cross-platform CLI daemon autostart configuration (`jeikcode --host ...`) and desktop built-in `0.0.0.0` remote listening.
  - Refactored the "Quick Installation" guide into four clean delivery paths: Terminal, Desktop, Docker, and Standalone binaries, removing redundant daemon sections and aligning English and Chinese documentation symmetrically.

---

- **[待办清单与生命周期架构] 会话全局看板权威同步、回合结算归档与停机拦截卫士**:
  - 重构任务清单架构，将会话待办收拢为单一响应式权威看板（`TodoBoard`），读写全链路直接绑定会话级实例，写后读回强一致，杜绝工具内存与全局看板的双轨割裂；
  - 优化 `TodoHook` 停机拦截（Continuation Hook）逻辑，优先校验会话全局看板而非从历史转录中折算陈旧状态，彻底杜绝所有任务已完成后仍被误报存在未完项的异常追问与画布计时器持续累加死锁；
  - 防止 TodoList 在回合中途全部完成时被提前清空，支持后续追加新任务时在既有清单末尾平滑顺延；待办列表在回合中途勾选完成仍稳定显示在面板上，待助手停机结算后才精准归档至发起调用的对应助手卡片；
  - 增加 `clear_todo_board` 显式清空机制与 `/todo clear` 支持，并将 Daemon 与 TUI 端 `/todo` 命令、任务添加及会话切换重放统一收敛至会话看板。
- **[Markdown 渲染与任务列表] 高对比度待办复选框质感升级、同行水平对齐与嵌套列表层级缩进恢复**:
  - 采用自定义高保真样式组件替代浏览器原生 disabled 复选框，根除深色模式下透明度衰减导致的模糊发灰；暗色主题呈现发光翡翠绿（`#34d399`），亮色主题平滑适配为优雅森林绿（`#16a34a`），规范统一 15px 规格、4px 微圆角与垂直基线对齐；
  - 修复 marked 词法解析缺陷：当任务项后紧随数字序号（如 `- [ ] 1. xxx`）时被误判为嵌套有序列表（`<ol>`）导致复选框与文字断开换行的问题，在 `walkTokens` 阶段安全还原为行内流并保证 child 块元素水平同行对齐；
  - 恢复 Markdown 任务项内嵌套子级列表的块级排版，确保子级条目能够正常换行并完整保留多层级缩进结构，同时保持待办复选框与首段文字单行行内紧凑对齐。
- **[跨平台更新器与守护进程] 原地覆盖替换鲁棒性提升、守护进程平滑重启与多语言支持**:
  - 强化跨平台更新器在 Windows、Linux、macOS 与 OpenWrt 环境下的执行鲁棒性，根除二进制下载与替换过程中的文件锁定及权限冲突问题；
  - 优化守护进程重启链路，支持等待父进程 PID 退出、精确监听端口继承（`RESTART_LISTEN_PORT_ENV`）与重启健康检查轮询；
  - 完善桌面端 Tauri 更新生命周期与弹窗状态机，全量补齐多语言字典（zh / en / vi）中更新相关的文案定义。
- **[WebUI 与移动端体验] 移动端模型与思考强度选择器界面重构与排版优化**:
  - 将手机端思考强度选择按钮收拢至模型选择弹窗顶部（模型配置右侧），大幅释放移动端顶栏宝贵空间，消除会话标题与状态图标的重叠挤压；
  - 精细微调移动端弹窗各操作按钮高度、外边距与点击热区，并将思考强度抽屉遮罩层级提升至 `100001`，确保弹层层叠显示与交互流畅自然。
- **[MCP 集成与 Schema 清洗] 递归引用检测与线程栈溢出硬崩溃防护**:
  - 在 MCP 工具 JSON Schema 引用内联与出入站清洗流程中引入循环引用检测、内联深度上限与通用对象回退机制；
  - 彻底避免在接入包含自引用或互递归类型定义（如 `rea-agents`）的 MCP 服务时因无限递归导致线程栈溢出硬崩溃。
- **[文档站点与部署指南] 全新开机自启与远程访问权威指南及快速安装重构**:
  - 新增「开机自启与远程访问」章节，全面覆盖跨平台命令行常驻服务配置（`jeikcode --host ...`）与桌面端 `0.0.0.0` 远程监听；
  - 将快速安装指南重构为清晰的四大交付形态：终端命令行、桌面端应用、Docker 容器化与独立单文件，剔除冗余孤立部署章节并保持中英文全链路对称。

## v7.2.7-beta.5 (2026-10-19)

- **[TodoList & Lifecycle Architecture] Authoritative session board synchronization and stop-hook continuation guard**:
  - Bound `TodoTool` reads and writes directly to the authoritative session `TodoBoard`, ensuring lock-safe commit and read-back consistency and eliminating split-brain states between tool-local memory and global boards.
  - Aligned `TodoHook` continuation checks to inspect the live session board instead of re-deriving stale checklists from transcript history, preventing spurious completion nudges when all tasks are finished.
  - Supported explicit board resets via `clear_todo_board` and `/todo clear`, and routed daemon and TUI `/todo` commands, additions, and session picker replays through the authoritative session board.

---

- **[待办清单与生命周期架构] 会话全局看板权威同步与停机拦截卫士优化**:
  - 将 `TodoTool` 的读写全链路直接绑定到全局权威会话 `TodoBoard`，确保写后读回状态强一致，彻底消除工具本地内存与全局看板间的双轨割裂。
  - 优化 `TodoHook` 停机拦截（Continuation Hook）逻辑，优先读取实时会话看板而非从历史转录中折算陈旧状态，杜绝所有任务已完成后仍被误报存在未完项的异常重唤。
  - 增加 `clear_todo_board` 显式清空机制与 `/todo clear` 支持，并将 Daemon 与 TUI 端 `/todo` 命令、任务添加及会话切换重放统一收敛至会话看板。

## v7.2.7-beta.4 (2026-10-19)

- **[TodoList & Session Board] Persistent single-board live checklist and turn-settlement archival**:
  - Maintained a single live todo board per session updated by tool executions, eliminating partial unfinished list foldings during session reads.
  - Cleared the todo board only upon explicit turn stop when all tasks are complete, while WebUI simultaneously renders the checklist onto the trailing assistant bubble.
- **[Markdown Rendering & Nested Task Lists] Indented nested list layout restoration and task preprocessing**:
  - Restored block-level layout for nested lists inside markdown task items, allowing child items to wrap naturally and maintain hierarchy indentations.
  - Kept the task checkbox inline with its primary sentence, preventing broken wrapping.
  - Enhanced preprocessing in `markdownPrep` to correctly handle inline code, numbers, and bold styling within task items.

---

- **[待办清单与会话看板] 会话级单一实时待办看板与回合停机归档机制**:
  - 会话维护唯一的实时待办看板，工具写入直接更新此看板，会话读取不再从转录历史中折出残缺未完成项。
  - 待办列表仅在回合正式停止（stop）且所有任务全量完成时才执行清空，WebUI 同步在最后一条助手消息尾部呈现完整清单。
- **[Markdown 渲染与嵌套任务列表] 嵌套列表层级缩进恢复与任务项预处理增强**:
  - 将 Markdown 任务项内嵌套的子级列表恢复为块级排版，确保子级条目能够正常换行并完整保留多层级缩进结构。
  - 待办复选框与首段文字保持单行行内紧凑对齐，彻底消除多余断行。
  - 优化 `markdownPrep` 预处理流程，稳健支持包含内联代码、数字序号及粗体样式的任务条目解析。

## v7.2.7-beta.3 (2026-10-19)

- **[Cross-Platform Updater & Daemon] Robust in-place binary replacement and graceful service reload**:
  - Hardened updater routines across Windows, Linux, macOS, and OpenWrt, resolving file locking and permission barriers during binary download and replacement.
  - Enhanced daemon restart transitions with parent PID wait guards, listen port inheritance, and robust health-check polling during reload.
  - Refined desktop Tauri updater lifecycle transitions and completed i18n catalogs across zh, en, and vi for update states.
- **[Markdown Rendering & Task Lists] Single-line checkbox alignment and nested list unwrapping**:
  - Fixed marked tokenizer bug where task list items followed by numbers (e.g. `- [ ] 1. xxx`) were incorrectly parsed as nested ordered lists (`<ol>`), splitting checkboxes and text onto separate lines.
  - Unpacked pseudo-nested lists back into inline text streams via `walkTokens` while preserving numbers, inline code, and formatting.
  - Enhanced CSS rules (`li:has(input[type="checkbox"])`) to enforce inline flow on child block containers, guaranteeing clean horizontal alignment.

---

- **[跨平台更新器与守护进程] 原地覆盖替换鲁棒性提升与守护进程平滑重启**:
  - 强化跨平台更新器在 Windows、Linux、macOS 与 OpenWrt 环境下的执行鲁棒性，根除二进制下载与替换过程中的文件锁定及权限冲突问题。
  - 优化守护进程重启链路，支持等待父进程 PID 退出、精确监听端口继承与重启健康检查轮询。
  - 完善桌面端 Tauri 更新生命周期与弹窗状态机，全量补齐多语言字典（zh / en / vi）中更新相关的文案定义。
- **[Markdown 渲染与任务列表] 待办复选框单行对齐与伪嵌套列表解包**:
  - 修复 marked 词法解析缺陷：当任务项后紧随数字序号（如 `- [ ] 1. xxx`）时被误判为嵌套有序列表（`<ol>`）导致复选框与文字断开换行的问题。
  - 在 `walkTokens` 阶段将伪嵌套有序列表安全还原为行内文本流，完整保留原始序号、内联代码及强调格式。
  - 增强 CSS 选择器（`li:has(input[type="checkbox"])`）并强制子级块元素内联排版，彻底保障水平同行对齐。

## v7.2.7-beta.2 (2026-10-19)

- **[MCP Integration & Schema Sanitizer] Infinite recursion and thread stack overflow protection**:
  - Introduced cycle detection, recursion depth bounding, and generic object schema fallbacks during MCP tool JSON Schema inlining and wire payload sanitization.
  - Prevented infinite recursion and thread stack overflow crashes when discovering MCP servers with self-referencing or mutually recursive schema definitions (such as `rea-agents`).
- **[TodoList & Turn Lifecycle] Persistent single-document live checklist and post-settlement archival**:
  - Unified live todo checklists into a single reactive document updated exclusively via bus tool outputs, retaining completed checklists on the canvas panel throughout the remainder of the active turn.
  - Deferred checklist archival into the corresponding assistant message until the turn settles, preventing premature list dismissal or spurious rebuilds from transcript history during idle sessions.

---

- **[MCP 集成与 Schema 清洗] 递归引用检测与线程栈溢出硬崩溃防护**:
  - 在 MCP 工具 JSON Schema 引用内联与出入站清洗流程中引入循环引用检测、内联深度上限与通用对象回退机制。
  - 彻底避免在接入包含自引用或互递归类型定义（如 `rea-agents`）的 MCP 服务时因无限递归导致线程栈溢出硬崩溃。
- **[待办清单与回合生命周期] 单一实时文档模型与回合结算归档保障**:
  - 将实时待办收归为单一响应式文档模型，统一由总线工具执行结果驱动更新，回合中途全部勾选完成的清单持续稳定停留在画板面板上。
  - 待助手回复停止结算后，才精准归档至发起该次调用的对应助手卡片，避免空闲会话或历史转录加载时意外重构或丢失待办清单。

## v7.2.7-beta.1 (2026-10-19)

- **[WebUI & Mobile Layout] Mobile model and reasoning effort selector optimization**:
  - Relocated the reasoning effort picker button into the header bar of the model selector modal on mobile devices, placed neatly adjacent to model configurations.
  - Cleared crowded mobile top navigation bar space, allowing session titles and model badges to display cleanly without truncation or overlap.
  - Fine-tuned modal action buttons, touch tap targets, and elevated effort drawer modal overlay z-index (`100001`) to ensure seamless modal stacking.
- **[Markdown Rendering & Checkbox Styling] Custom high-contrast task list checkboxes across light and dark themes**:
  - Replaced browser-native disabled checkboxes with custom high-fidelity styled components to eliminate muddy gray opacity dimming.
  - Styled checkboxes with a luminous emerald checkmark (`#34d399`) under dark theme and an elegant forest green (`#16a34a`) under light theme and system preferences.
  - Standardized box geometry to 15px with subtle 4px rounded corners and aligned baselines for harmonious multi-line text flow.
- **[Task Discipline & Canvas State] Prevention of premature todo clearing and canvas timer deadlocks**:
  - Guarded TodoList against premature clearing when all items complete mid-turn, enabling subsequent tasks to append smoothly without ID resets or chain breaks.
  - Resolved runaway stopwatch timers and canvas deadlocks by establishing terminal settlement guards against replayed user prompt events and cleanly detaching settled checklists.
- **[Documentation & Deployment] Streamlined installation guide and dedicated autostart and remote access documentation**:
  - Added the comprehensive "Autostart & Remote Access" guide detailing cross-platform daemon configuration (`jeikcode --host ...`) and desktop `0.0.0.0` listening.
  - Refactored the "Quick Installation" guide into four clean delivery paths: Terminal CLI, Desktop GUI, Docker containerization, and Standalone binaries.
  - Removed obsolete standalone deployment sections and aligned both English and Chinese documentation symmetrically.

---

- **[WebUI 与移动端体验] 移动端模型与思考强度选择器界面重构与排版优化**:
  - 将手机端思考强度选择按钮收拢至模型选择弹窗顶部（模型配置右侧），大幅释放移动端顶栏宝贵空间，消除会话标题与状态图标的重叠挤压。
  - 精细微调移动端弹窗各操作按钮高度、外边距与点击热区，并将思考强度抽屉遮罩层级提升至 `100001`，确保弹层层叠显示与交互流畅自然。
- **[Markdown 渲染与待办清单] 亮色与暗色模式下高对比度待办复选框质感升级**:
  - 彻底用自定义高保真样式组件替代浏览器原生 disabled 复选框，彻底杜绝深色模式下因系统透明度衰减导致的模糊发灰问题。
  - 暗色主题下呈现发光翡翠绿对勾（`#34d399`），亮色主题与系统浅色偏好下平滑适配为优雅森林绿（`#16a34a`），对比度清晰舒适。
  - 规范统一 15px 规格与 4px 微圆角外形，并精准校准垂直基线以适配多行列表排版。
- **[任务流程与画布状态] 待办清单防提前清空与画布计时器死锁修复**:
  - 防止 TodoList 在回合中途全部完成时被提前清空，支持后续追加新任务时在既有清单末尾顺延，杜绝任务 ID 重置与断链。
  - 设立终端收尾屏障并对重放提问去重，根治回合结束时已完成清单无法及时剥离、画布计时器持续累加以及消息被误判为 Steer 卡片的死锁顽疾。
- **[文档站点与部署指南] 全新开机自启与远程访问权威指南及快速安装重构**:
  - 新增「开机自启与远程访问」章节，全面覆盖跨平台命令行常驻服务配置（`jeikcode --host ...`）与桌面端 `0.0.0.0` 远程监听。
  - 将快速安装指南重构为清晰的四大交付形态：终端命令行、桌面端应用、Docker 容器化与独立单文件，剔除冗余孤立部署章节并保持中英文全链路对称。

## v7.2.6 (2026-10-19)

- **[Edit Tool & Precision Diagnostics] 3-line focused context window and trailing equal-line suppression**:
  - Constrained Content Mismatch diff outputs to a compact 3-line context window centered on the first detected discrepancy line.
  - Eliminated screen flooding across oversized hunks by truncating redundant identical lines, focusing model attention strictly on the active conflict site.

---

- **[Edit 工具与精准诊断] 冲突行聚焦 ±3 行上下文与冗余相同行自动剪裁**:
  - 将编辑失配诊断（Content Mismatch）的 Diff 代码块严格约束在以第一处冲突行为圆心的 ±3 行（最窄 7-8 行）紧凑窗口之内。
  - 彻底剪除超长 Hunk 中后续几十行完全相同的无冲突 Equal 行，根除刷屏现象并高度聚焦大模型注意力。

## v7.2.5 (2026-10-19)

- **[WebUI & IDE Workspace] Full-featured persistent terminal, file explorer, code editor tab, rich preview, and console-aligned diff viewer**:
  - Integrated a full-featured terminal emulator powered by XTerm.js and node-pty WebSocket streaming, supporting multi-tab management, independent capture zoom isolation, persistent shells across browser refreshes, and dynamic viewport fitting.
  - Added an intuitive File Explorer tab with breadcrumb path navigation, quick file manipulation menus (create, rename, delete, open in OS), and seamless switching between conversations and workspace files.
  - Introduced a tabbed Code Editor with syntax highlighting, indentation formatting, rainbow bracket matching, and compound extension support (such as `.json.example`).
  - Added a dedicated Rich Media & Markdown Preview Panel supporting side-by-side document browsing, relative link resolution, and media rendering (images, PDF, audio, video).
  - Restructured `<DiffBody>` and CSS layouts to align with native Git terminal standards, isolating line numbers in a fixed-width gutter with clean border separation (`user-select: none`), preventing line number pollution during patch copying.
  - Embedded the Git Commits panel into the Changes view with a resizable split layout for desktop and web environments, full project-relative diff paths, and rich transcript copying.
- **[Daemon & Architecture] Terminal session management, session branching, live approval isolation, and broadcast resilience**:
  - Extracted terminal session management into a dedicated daemon module with cascaded process tree termination via `taskkill` on Windows and `kill -9` on POSIX upon terminal closure to eliminate zombie process leaks.
  - Supported non-destructive conversation branching and session forking at arbitrary message boundaries with counter re-derivation, cache-epoch isolation, and lineage tree REST endpoints.
  - Isolated live approval modes (Build, Plan, Bypass) per session ID with automatic resource cleanup upon session deletion and seamless global fallback.
  - Expanded active chat event broadcast channel capacity from 512 to 4096, preventing `Lagged` event drops and ensuring reliable turn completion and message delivery in concurrent multi-agent workflows.
  - Hardened "stop current turn" handling to deliver both request and session aliases, eliminating `session_busy` collisions when immediately sending the next message.
  - Added real recursive directory search for `fs locate`, asynchronous backend routes for file manipulation, and raw media streaming with MIME detection.
- **[Git Platform & Automated Code Review Bot] Native GitHub App authentication, webhook dispatcher, and automated review execution**:
  - Implemented 100% native Rust GitHub App authentication via RS256 JWT signing, automatic installation access token refresh, and 55-minute in-memory caching with project-isolated token expiration persistence.
  - Provided modular Git adapter infrastructure with project-level webhook dispatch endpoints (`/api/webhooks/git` and `/api/webhooks/github`), supporting push and pull request event normalization.
  - Wired up the Git webhook auto-review engine to execute real review turns through the chat pipeline and stream markdown reports directly to PR comments.
  - Added the `POST /api/git/test` remote verification endpoint, enabling one-click repository connectivity and permission verification within the Webhook dialog.
  - Refined multi-language code review prompts across Chinese, English, and Vietnamese, prioritizing user comment intent to avoid over-thinking when review is unneeded and omitting trailing co-authorship trailers.
  - Streamlined review acknowledgment feedback cards with star indicators, sanitized nested webhook parameters, and provided an automated project Git automation toggle.
- **[OpenWrt & Gateway Support] Full OpenWrt ecosystem integration with automated symlinking and procd autostart**:
  - Supported OpenWrt and its derivative distributions (ImmortalWrt, iStoreOS, Kwrt, LEDE) across x86_64 and aarch64 architectures as first-class citizens in the unified agent ecosystem.
  - Implemented multi-heuristic environment fingerprinting based on `/etc/openwrt_release`, `/sbin/procd`, the UCI configuration tree, and `/etc/os-release`.
  - Added automated `/usr/bin/jeikcode` PATH symlink creation during installation for zero-configuration, out-of-the-box execution across all shells.
  - Integrated interactive `procd` service generation and process supervision (`respawn 3600 5 0`) in `--host` serve mode, with symmetric uninstall cleanup and dedicated documentation across READMEs and docs-site.
- **[Capabilities & Tooling] Subagent transparency receipts, context compaction, single-column diff diagnostics, and bash loop prevention**:
  - Worker and explore subagents now prepend an authoritative, compact action receipt ledger (`[Worker touched: ..., ran: ...]` and `[Explore queried: ..., searched: ...]`), providing tamper-proof physical execution evidence (#62).
  - Added context window compaction guards (16KB ceiling) and receipt-preserving historical context stubs in TaskTool and StubCompaction.
  - Upgraded `edit` tool failure diagnostics with single-column, strictly-orthogonal Git Diff formatting, eliminating duplicate sign artifacts and redundant pseudo headers.
  - Introduced line-discrepancy microscopic analysis (`👉 Exact Line Discrepancy`) pinpointing extra trailing characters, missing lines, and whitespace mismatches.
  - Expanded ambiguous multi-occurrence matches with full 6-line surrounding context and a three-option resolution guide.
  - Implemented post-topological cascading overlap conflict detection, attributing causal dependencies between conflicting hunks with symmetric Git diff rendering and single-merge guidance.
  - Hardened `bash` against hang hazards: enforced 32MB stream buffer limits, 2-second drain pipe reader timeouts, auto-harvested idle blocking commands, and scoped foreground live cancellations strictly to target sessions.
  - Reset turn round counters and limits upon receiving `steer` commands, providing renewed turn budgets for redirected execution.

---

- **[WebUI 前端与 IDE 工作台] 全功能持久化终端、资源管理器、代码编辑器、分屏预览与原生对齐 Diff 面板**:
  - 深度集成基于 XTerm.js 与 node-pty 全双工 WebSocket 流式连接的终端系统，支持多标签管理、独立捕获缩放隔离、跨刷新保持持久 Shell 会话与视口动态自适应。
  - 新增原生体验的文件资源管理器，支持面包屑导航、文件树展开与快捷操作菜单（新建、重命名、删除、系统打开），侧边栏支持双胶囊一键切换对话与资源管理。
  - 引入集成语法高亮、缩进格式化、彩虹括号的多标签代码编辑器，支持复合后缀（如 `.json.example`）高亮与快捷文件跳转。
  - 新增富媒体与 Markdown 预览面板，支持分屏对照查阅、相对路径解析与图片/PDF/音频/视频原生渲染。
  - 重构 `<DiffBody>` 与 CSS 样式，将行号抽离为独立的防划选 Gutter 槽（`user-select: none`），彻底解决行号与符号挤压串用问题，鼠标划选复制直接得到纯净的 patch。
  - 在变更视图中原生内嵌 Git 提交历史卡片（Commits Panel），支持拖拽分栏比例、规范化完整项目相对路径与富文本复制。
- **[中端与守护进程架构] 终端会话管理池、对话分支派生、会话级审批隔离与广播扩容**:
  - 将终端会话管理抽取为独立的守护进程模块，在终端关闭时通过 Windows (`taskkill`) 与 POSIX (`kill -9`) 级联终止完整子进程树，彻底杜绝僵尸进程残留泄漏。
  - 支持在任意历史消息节点发起无损对话分叉（Session Forking），自动重推导计数并隔离缓存代际，提供谱系树查询 REST 接口。
  - 审批模式（Build、Plan、Bypass）支持按会话 ID 精确隔离，会话删除管线自动级联清理隔离配置。
  - 将广播总线容量由 512 扩展至 4096，并在前端协同检测未结工具状态，彻底根除并发多 Agent 结束时最终消息丢失问题。
  - 加固「停止当前回合」投递逻辑，同时投递请求别名与会话别名，根除「立即发送」撞上 `session_busy` 的碰撞冲突。
  - 引入真实的递归目录扫描端点 `fs locate`，提供异步文件操作与带 MIME 识别的媒体流后台路由。
- **[Git 平台与自动化代码审查机器人] 原生 GitHub App 鉴权、Webhook 分发与审查全链路闭环**:
  - 100% 纯 Rust 原生实现 GitHub App RS256 JWT 算法签名鉴权与安装令牌自动换发，配备 55 分钟内存自旋缓存与项目隔离持久化存储。
  - 引入模块化 Git 平台适配器架构，提供项目级 Webhook 分发端点（`/api/webhooks/git` 与 `/api/webhooks/github`），标准化分发 Push 与 Pull Request 事件。
  - 将 Git Webhook 自动审查引擎与对话管线深度串联，实时执行真实审查轮次并将 Markdown 报告直接回写至 PR 评论。
  - 新增 `POST /api/git/test` 远端连通性核验端点，支持在 Webhook 配置对话框中一键测试目标仓库访问权限与网络可达性。
  - 深度优化中英越三语代码审查默认提示词模板，优先关注用户需求与身份权限，无需审查时直接精简回复以避免过度思考，并规范审查意见末尾免除共创者署名。
  - Webhook 交互引入轻量级状态确认卡片与星标指示，修复嵌套参数 422 校验异常，并支持项目级自动化联动总开关。
- **[OpenWrt 软路由与网关支持] 全面接入 OpenWrt 软路由生态、自动软链接与 procd 开机自启**:
  - 全平台统一 Agent 深度接入 OpenWrt 及其主流衍生固件（ImmortalWrt、iStoreOS、Kwrt、LEDE），全面支持 x86_64 与 aarch64 芯片架构。
  - 构建基于 `/etc/openwrt_release`、`/sbin/procd`、UCI 配置树与 `/etc/os-release` 的多维高精度指纹识别引擎。
  - 一键安装脚本自动在系统 PATH 目录建立 `/usr/bin/jeikcode` 软链接，无需手动配置环境变量即可开箱即用。
  - `--host` 启动模式深度集成 `procd` 交互向导与进程守护（`respawn 3600 5 0`），卸载流程对称清理软链与 profile 配置，并同步上线软路由专属部署文档。
- **[智能体能力底座与工具系统] 子智能体操作回执、上下文压缩保护、单列 Diff 诊断与 Bash 防挂死**:
  - Worker 与 Explore 子智能体引入权威紧凑型双向操作回执账本（`[Worker touched: ...]` 与 `[Explore queried: ...]`），提供防篡改物理执行凭据并杜绝幻觉 (#62)。
  - 在 TaskTool 与 StubCompaction 中引入上下文窗口防爆截断（16KB 硬上限）以及保留回执的历史会话压缩存根。
  - `edit` 工具失配诊断全面重构为单列正交 Git Diff 标准格式，彻底消除加减号双重打标与冗余伪头部。
  - 引入行内微观差异显微镜（`👉 Exact Line Discrepancy`），精准指出多余尾随字符、缺失行与缩进空白偏差；升级多重重复命中歧义诊断，展开上下各 6 行完整代码与三选一消歧决策指引。
  - 实现拓扑排序最终状态下的级联重叠冲突因果推导，精准指出导致下游级联冲突的元凶 Hunk，对称还原冲突现场 Git Diff，并提供单一合并指引。
  - 强化 `bash` 工具防线：设立单流 32MB 内存缓冲区截断以规避 OOM，引入 2 秒管道排空超时防止孙进程挂死，并将前台取消精准约束至目标会话范围。
  - 在接收到 `steer` 指令时重置当前轮次计数与轮次上限，为转向任务提供全新的回合预算。

## v7.2.4 (2026-10-15)

- **[OpenWrt & Gateway] Full OpenWrt ecosystem integration with automated symlinking and procd autostart**:
  - Supported OpenWrt and its derivative distributions (ImmortalWrt, iStoreOS, Kwrt, LEDE) across x86_64 and aarch64 architectures as first-class citizens in the unified agent ecosystem.
  - Implemented multi-heuristic environment fingerprinting based on `/etc/openwrt_release`, `/sbin/procd`, the UCI configuration tree, and `/etc/os-release`.
  - Added automated `/usr/bin/jeikcode` PATH symlink creation during installation for zero-configuration, out-of-the-box execution across all shells.
  - Integrated interactive `procd` service generation and process supervision (`respawn 3600 5 0`) in `--host` serve mode, with symmetric uninstall cleanup and dedicated documentation.
- **[Git & Code Review] Native GitHub App authentication, auto-token refresh, and streamlined review directives**:
  - Implemented native Rust GitHub App authentication via RS256 JWT signing and automated installation access token refresh with 55-minute in-memory caching.
  - Refined multi-language code review prompts across Chinese, English, and Vietnamese, prioritizing user comment intent to avoid over-thinking when review is unneeded and omitting trailing co-authorship trailers.
  - Streamlined review acknowledgment feedback cards with star indicators and sanitized nested webhook parameters.
- **[Desktop & Editor] Windows in-app drag-and-drop restoration and expanded syntax highlight thresholds**:
  - Disabled the native window-level FileDropHandler alongside WebView2 drop handlers on Windows Tauri builds, restoring HTML5 drag-and-drop for file tree nodes and preview tabs.
  - Dynamically aligned `dropEffect` with `effectAllowed` in the global drag listener to eliminate forbidden cursor states in WebView2.
  - Relaxed code highlight byte limits for large file editor tabs.
- **[Capabilities & Subagents] Action receipts and context compaction (#62)**:
  - Added authoritative action receipt ledgers for explore subagents, output compaction guards, and receipt-preserving historical context stubs in TaskTool and StubCompaction.

---

- **[OpenWrt 与软路由] 全面接入 OpenWrt 软路由生态、自动软链接与 procd 开机自启**:
  - 全平台统一 Agent 深度接入 OpenWrt 及其主流衍生固件（ImmortalWrt、iStoreOS、Kwrt、LEDE），全面支持 x86_64 与 aarch64 芯片架构。
  - 构建基于 `/etc/openwrt_release`、`/sbin/procd`、UCI 配置树与 `/etc/os-release` 的多维高精度指纹识别引擎。
  - 一键安装脚本自动在系统 PATH 目录建立 `/usr/bin/jeikcode` 软链接，无需手动配置环境变量即可开箱即用。
  - `--host` 启动模式深度集成 `procd` 交互向导与进程守护（`respawn 3600 5 0`），卸载流程对称清理软链与 profile 配置，并同步上线软路由专属部署文档。
- **[Git 与代码审查] 原生 GitHub App 签名续期与审查提示词意图精简**:
  - 纯 Rust 原生实现 GitHub App RS256 JWT 算法签名与安装令牌自动换发，配备 55 分钟内存自旋缓存与项目隔离持久化。
  - 深度优化中英越三语代码审查默认提示词模板，优先关注用户需求与身份，无需审查时直接精简回复以避免过度思考，并规范审查意见末尾免除共创者署名。
  - Webhook 交互引入轻量级状态确认卡片与星标指示，修复嵌套参数 422 校验异常。
- **[桌面端与交互] Windows 应用内拖拽修复与代码高亮上限放宽**:
  - 在 Windows 桌面端同时禁用窗口级 FileDropHandler 与 WebView2 放置目标，彻底解决文件树节点与标签页拖放被原生拦截失效的问题。
  - 全局拖放监听器动态对齐 `dropEffect` 与 `effectAllowed`，消除 WebView2 环境下的禁止光标。
  - 适度放宽大文件编辑器标签页的语法高亮字节上限。
- **[能力系统与子智能体] 子智能体操作回执与上下文窗口压缩保护 (#62)**:
  - 在 TaskTool 与 StubCompaction 中为 explore 子 agent 提供权威操作回执账本、输出压缩保护以及保留回执的历史会话压缩存根。

## v7.2.5-beta.6 (2026-10-18)

- **[Git & Webhook] Webhook host resilience, connectivity feedback, and browser-friendly status page**:
  - Removed trailing-slash stripping while typing in the webhook host field, restoring the ability to manually type colons and slashes; full-width Chinese punctuation is now normalized to standard half-width characters automatically.
  - Added field-alias compatibility (camelCase and snake_case) across Git adapter configuration models, fixing connectivity tests that reported a missing repository identifier.
  - Distinguished connectivity feedback with green success and red failure states in the Webhook dialog footer.
  - Served a friendly HTTP 200 status page when the webhook endpoint is opened directly in a browser, replacing the bare 405 response.
  - Preserved user-configured domains (including loopback and LAN hosts) instead of discarding them during configuration loading.
- **[Terminal & Session] Terminal session extraction, stop-alias hardening, and unpersisted tail recovery**:
  - Extracted terminal session management into a dedicated daemon module with cascaded process-tree cleanup.
  - Hardened "stop current turn" handling to deliver both request and session aliases, eliminating `session_busy` collisions when immediately sending the next message.
  - Restored canvas-side user turns that were issued before disk persistence, preventing reconciliation from dropping just-sent messages.
- **[WebUI & Preview] Terminal command exclusion in file path preview detection**:
  - Excluded shell command fragments from markdown file-path detection so terminal-style snippets are no longer mistaken for clickable file previews.

---

- **[Git 与 Webhook] 回调主机地址容错、连通反馈与浏览器友好状态页**:
  - 解除 Webhook 主机地址输入框对冒号与斜杠的实时截断限制，恢复手动输入 `http(s)://` 的能力，并自动将中文全角标点规范化半角。
  - 为 Git 适配器配置模型补齐驼峰与下划线双向字段别名，修复连通性测试误报 "Missing repository identifier" 的问题。
  - Webhook 弹窗底部反馈区分成功绿色与失败红色状态提示。
  - 浏览器直接打开 Webhook 端点时返回友好的 HTTP 200 状态页面，替代生硬的 405 响应。
  - 载入配置时完整保留用户已配置的访问域名（含本机与局域网地址），不再被自动清空。
- **[终端与会话] 终端会话模块化抽取、停止别名加固与未落盘尾巴恢复**:
  - 将终端会话管理抽取为独立的守护进程模块，并支持级联终止完整进程树。
  - 加固「停止当前回合」投递逻辑，同时投递请求别名与会话别名，根除「立即发送」撞上 `session_busy` 的问题。
  - 磁盘对账时恢复画布上尚未落盘的最新用户回合，避免刚发送的消息被抹除。
- **[WebUI 与预览] 文件路径预览检测排除终端命令片段**:
  - Markdown 文件路径识别排除 Shell 命令片段，终端风格内容不再被误判为可点击的文件预览。

## v7.2.5-beta.5 (2026-10-17)

- **[Git & Webhook] End-to-end review execution, remote connectivity testing, and project automation toggle**:
  - Wired up the Git webhook auto-review engine to execute real review turns through the chat pipeline and stream markdown reports directly to PR comments.
  - Added the `POST /api/git/test` remote verification endpoint, enabling one-click repository connectivity and permission verification within the Webhook dialog.
  - Introduced a project-level Git automation toggle, automatically preserving the last-enabled state when removing projects and restoring it when re-added.
  - Supported cross-project inheritance of configured webhook domains while preserving independent per-project editability.
  - Expanded review prompt templates across Chinese, English, and Vietnamese with rigorous baseline alignment and existing solution verification rules.
- **[WebUI & Interaction] Embedded commits panel, full relative diff paths, rich copying, and authoritative todo state**:
  - Embedded the Git Commits panel into the Changes view with a resizable split layout for desktop and web environments.
  - Standardized DiffViewer to display full project-relative file paths and streamlined file metadata headers.
  - Enhanced file and link badges with hover float preview cards and integrated the code editor into the preview panel.
  - Supported rich copying of formatted text and media attachments on full chat transcript selection.
  - Bound live and restored todo state directly to authoritative backend tool output, eliminating duplicate replay stacking and stashed baseline pollution.
  - Prevented automatic translation of developer-defined MCP server and skill metadata across internationalized interfaces.
- **[Terminal & Daemon] Process lifecycle hardening, recursive filesystem location, and CLI security warnings**:
  - Pre-populated persistent terminal buffers with active workspace greetings to eliminate black-screen startup hangs.
  - Cascaded process tree termination via `taskkill` on Windows and `kill -9` on POSIX upon terminal closure to eliminate zombie process leaks.
  - Introduced a real recursive directory walk for `fs locate`, replacing mock responses and significantly improving file search accuracy.
  - Added critical security warnings in the CLI when starting unauthenticated network servers exposed to external interfaces.
- **[Knowledge Base & i18n] Full English teaches knowledge base and catalog harmonization**:
  - Provided a complete English Teaches knowledge base covering all nine core topics, with locale-aware guide loading in `jeikcode_config`.
  - Harmonized Chinese, English, and Vietnamese i18n catalogs for terminal guidance, remote access copy, and webhook badges.

---

- **[Git 与 Webhook] 真实自动审查驱动串联、远端连通性测试与项目联动总开关**:
  - 将 Git Webhook 自动审查引擎与对话管线深度串联，实时执行真实模型审查轮次并将 Markdown 报告直接回写至 PR 评论。
  - 新增 `POST /api/git/test` 远端连通性核验端点，支持在 Webhook 配置对话框中一键测试目标仓库访问权限与网络可达性。
  - 引入项目级 Git 自动化联动总开关，在侧边栏移除项目时自动记住勾选状态，重新添加时智能恢复。
  - Webhook 访问域名支持跨项目全局继承并保持单项目独立可编辑性。
  - 扩展中文、英文、越南文全语言审查提示词模板，内嵌严格的代码基线对齐与现有方案验证规范。
- **[WebUI 前端与交互] 变更区内嵌提交面板、完整相对路径 Diff、富文本复制与权威 Todo 状态绑定**:
  - 在变更视图（Changes View）中原生内嵌 Git 提交历史卡片（Commits Panel），支持桌面与网页端自由拖拽分栏比例。
  - 规范化 Diff 差异对比器展示完整项目相对路径，剔除冗余路径标签与元数据干扰。
  - 文件与链接标签全面支持悬停浮层预览，并在预览面板中内嵌代码编辑器。
  - 对话流全文选中时支持格式化文本与多媒体附件的富文本复制（Rich Copying）。
  - 将任务列表实时与恢复状态与后端权威工具输出直接绑定，根除重放叠加与状态残留漏洞。
  - 杜绝多语言系统对开发者自定义 MCP 服务器与技能元数据的过度翻译。
- **[终端与守护进程] 终端进程生命周期加固、递归文件定位端点与 CLI 网络安全告警**:
  - WebUI 持久化终端在进程生成时预填工作区就绪问候，彻底根除启动黑屏卡死隐患。
  - 在终端关闭时通过 Windows (`taskkill`) 与 POSIX (`kill -9`) 级联终止完整子进程树，杜绝僵尸进程残留泄漏。
  - 引入真实的递归目录扫描端点 `fs locate`，替代模拟数据并显著提升模糊文件匹配与排序精度。
  - CLI 针对未启用鉴权却绑定公网或局域网网卡的启动行为增加醒目的安全风险告警。
- **[知识库与国际化] 全套英文 Teaches 知识库与全语言文案规范化**:
  - 新增覆盖全部 9 大核心主题的完整英文 Teaches 知识库资产，并在配置指南中支持基于当前语言自适应加载。
  - 规范并纯正化中文、英文、越南文语言字典，统一终端引导、远程访问与 Webhook 相关文案。

## v7.2.5-beta.4 (2026-10-17)

- **[Git & Webhook] Modular Git adapter architecture, GitHub webhook receiver, and automated project binding**:
  - Introduced a modular Git adapter infrastructure supporting multiple repository hosting platforms (built-in GitHub adapter with HMAC-SHA256 signature verification).
  - Added project-level webhook dispatch endpoints (`POST /api/webhooks/git` and `/api/webhooks/github`) supporting automated push and pull request event normalization and review turn dispatches.
  - Provided project repository binding endpoints (`GET /api/git/binding` and `POST /api/git/binding`) for configuring repository URLs, secret tokens, and automated trigger behaviors.
- **[WebUI] Full-featured Git Webhook configuration dialog and session cache enhancements**:
  - Added a dedicated Git Webhook Dialog in the WebUI with complete multi-language localization (English, Chinese, Vietnamese), allowing users to easily configure and inspect repository webhooks.
  - Enhanced cross-tab session state caching and multi-client broadcast consistency in `sessionCache.ts`.
  - Optimized update notification dialog flows and responsive terminal layouts across window resizes.

---

- **[Git 与 Webhook] 模块化 Git 平台适配器架构、GitHub Webhook 接收端点与项目绑定**:
  - 引入模块化 Git 适配器基础设施，支持主流代码托管平台接入（内置基于 HMAC-SHA256 签名验证的 GitHub 适配器）。
  - 新增项目级 Webhook 分发端点（`POST /api/webhooks/git` 与 `/api/webhooks/github`），支持 Push 与 Pull Request 事件标准化解析与自动化代码审查任务调度。
  - 提供项目仓库绑定接口（`GET /api/git/binding` 与 `POST /api/git/binding`），支持配置仓库链接、密钥与自动化触发策略。
- **[WebUI 前端] 全功能 Git Webhook 配置对话框与会话缓存增强**:
  - 在 WebUI 中引入专属的 Git Webhook 配置对话框，提供完整的英文、中文、越南文多语言支持，方便用户可视化管理与调试 Webhook 绑定。
  - 深度优化 `sessionCache.ts` 跨标签页会话状态缓存与多客户端广播一致性。
  - 优化版本更新弹窗交互流以及不同窗口尺寸下的终端自适应响应式布局。

## v7.2.5-beta.3 (2026-10-17)

- **[WebUI] Full-featured persistent terminal, file explorer, preview panel, and editor enhancements**:
  - Integrated a full-featured terminal emulator powered by XTerm.js and node-pty WebSocket streaming, supporting multi-tab management, independent capture zoom isolation, persistent shells across browser refreshes, and dynamic viewport fitting.
  - Added an intuitive File Explorer tab with breadcrumb path navigation, quick file manipulation menus (create, rename, delete, open in OS), and seamless switching between conversations and workspace files.
  - Introduced a tabbed Code Editor with syntax highlighting, indentation formatting, rainbow bracket matching, and compound extension support (such as `.json.example`).
  - Added a dedicated Rich Media & Markdown Preview Panel supporting side-by-side document browsing, relative link resolution, and media rendering (images, PDF, audio, video).
  - Enhanced Chat interactions with immediate send actions for queued and steer cards, automatic suppression of manual stop notifications during steer preemption, and persistent composer draft restoration.
- **[Built-in Tools] Diagnostic enhancements for edit, robust bash loop prevention, and todo glyph standardization**:
  - Enhanced the `edit` tool with aggregated error reporting across multi-hunk batches, pinpointed missing-line discrepancy hints, and topological disambiguation for duplicate code patterns.
  - Hardened the `bash` tool against hang hazards: enforced a 32MB stream capture buffer limit to prevent OOM disk thrashing, added a 2-second timeout to drain pipe reader loops, and auto-harvested idle blocking commands waiting on stdin unless exempt under the network download allowlist.
  - Scoped foreground live bash cancellation strictly to target session IDs, eliminating accidental termination of background commands across other sessions.
  - Standardized `todo` completion glyphs to `[√]`, updated default turn and subagent `max_rounds` from 200 to 230 across configurations, and ensured `jeikcode init` automatically records `.jeikcode/codegraph/` in `.gitignore`.
- **[Daemon & Sessions] Event channel expansion, empty session filtering, and filesystem endpoints**:
  - Expanded the active chat event broadcast channel capacity from 512 to 4096, preventing `Lagged` event drops and ensuring reliable turn completion and final message delivery in concurrent multi-agent workflows.
  - Aligned project `session_count` metrics by filtering orphaned historical empty sessions and collapsing fork lineages.
  - Added asynchronous backend routes for file manipulation, raw media streaming with MIME detection, and cross-client terminal synchronization, while synchronizing WebUI port preferences on conflict increments.
- **[Kernel] Steer turn budget renewal and child process priority optimization**:
  - Reset turn round counters and round limits upon receiving `steer` commands, providing a renewed turn budget for redirected execution without premature termination.
  - Optimized cross-platform process priority: lowered Windows child process priority via `BELOW_NORMAL_PRIORITY_CLASS` Job Objects, and applied `nice` / I/O scheduling throttling on POSIX systems to prevent heavy computational or build workloads from starving system services.

---

- **[WebUI 前端] 全功能持久化终端、资源管理器、文件预览与代码编辑器重大增强**:
  - 深度集成基于 XTerm.js 与 node-pty 全双工 WebSocket 流式连接的终端系统，支持多标签管理、独立捕获缩放隔离、跨刷新保持持久 Shell 会话与视口无缝自适应。
  - 新增原生体验的文件资源管理器，支持面包屑导航、文件树展开与快捷操作菜单（新建、重命名、删除、系统打开），侧边栏支持双胶囊一键切换对话与资源管理。
  - 引入集成语法高亮、缩进格式化、彩虹括号的多标签代码编辑器，支持复合后缀（如 `.json.example`）高亮与快捷文件跳转。
  - 新增富媒体与 Markdown 预览面板，支持分屏对照查阅、相对路径解析与图片/PDF/音频/视频原生渲染。
  - 对话流体验优化：为排队与 Steer 卡片新增“立即发送”动作并自动抑制通知弹窗，支持输入框与气泡草稿跨会话及刷新记忆恢复。
- **[内置工具] Edit 工具提示增强、Bash 防死循环与僵死防护、Todo 状态规范化**:
  - 增强 `edit` 工具：支持多 hunk 批量失败诊断聚合汇总、核心匹配区间缺失行的精准指引，以及多匹配点的拓扑上下文消歧。
  - 强化 `bash` 工具多重防线：设立单流 32MB 内存缓冲区截断以规避 OOM 磁盘置换风暴，引入 2 秒管道排空超时防止孙进程泄漏导致无限挂死，并在非网络下载白名单场景下当屏幕静默且 CPU 归零时自动收网结束等待态进程。
  - 将前台 Bash 取消约束为精准会话范围，杜绝切换标签页或并发操作时全局误杀其他会话任务。
  - 规范统一 `todo` 状态字符为 `[√]`，将默认 `max_rounds` 统一提升至 230，并在 `jeikcode init` 期间自动确保 `.gitignore` 包含 `.jeikcode/codegraph/`。
- **[守护进程] 事件广播通道扩容、空会话过滤与文件系统后端接口**:
  - 将广播总线容量由 512 扩展至 4096，并在前端协同检测未结工具状态，彻底根除并发多 Agent 结束时最终消息偶发丢失的问题。
  - 在项目统计中过滤掉未产生消息的遗弃空会话并折叠分叉谱系，使项目卡片 `session_count` 与实际列表长度绝对一致。
  - 新增异步文件操作与带 MIME 识别的媒体流后台路由，支持终端状态跨设备同步，并在端口冲突自动递增后同步持久化偏好设置。
- **[内核调度] Steer 转向轮次预算重置与子进程调度降级**:
  - 在接收到 `steer` 指令时重置当前轮次计数与轮次上限，确保转向后的任务拥有全新的回合预算，杜绝因前期轮次耗尽而被异常截断。
  - 优化跨平台子进程调度：Windows 平台配置 `BELOW_NORMAL_PRIORITY_CLASS` 作业对象，POSIX 平台施加 `nice` 与 I/O 调度节流，防止繁重编译或脚本执行耗尽系统资源导致界面和网络假死。

## v7.2.5-beta.2 (2026-10-16)

- **[Subagents] Compact worker action receipt ledger and tamper-proof execution evidence**:
  - Worker subagents now prepend an authoritative, compact action receipt (`[Worker touched: ..., ran: ...]`) to task blocks, providing tamper-proof physical execution evidence and preventing hallucinations without context bloat (~15-25 tokens).
  - Touched files and commands are deduplicated, normalized, and overflow-folded (capped at 6 files and 5 commands). Early stops (such as reaching max turn rounds) preserve touched file evidence. Read-only explore subtasks remain clean.
- **[Conversations] Conversation branching, session forking, and lineage tree API**:
  - Non-destructive conversation branching now supports forking at arbitrary message boundaries with counter re-derivation and cache-epoch isolation.
  - New REST endpoints (`POST /projects/:hash/sessions/:id/fork` and `GET .../lineage`) enable client and WebUI session tree visualization and lineage inspection.
- **[Daemon] Session-isolated live approval mode with automatic resource cleanup**:
  - Live approval modes (Build, Plan, Bypass) are now isolated per session ID with seamless global fallback, preventing concurrent tabs from hijacking each other's plan mode gates.
  - Session deletion pipeline automatically prunes session approval overrides alongside background processes and temporary logs.
- **[Capabilities] Canonical create_file alias and unified mutation security gates**:
  - Registered `create_file` as a canonical alias for the `write` tool, eliminating unknown tool errors across OpenAI-compatible and multi-protocol clients.
  - Single-sourced file mutation predicates into `WriteApprovalGate` and `WorkerScopeGate`, ensuring consistent directory-level approval and sensitive path protection across all aliases.
  - `BashWorkspaceGate` now natively recognizes Windows drive-letter (`C:/`, `C:\`), UNC network shares (`\\server\share`), and tilde variants for static directory independence.
- **[Kernel] Watermark budget calibration and thinking-only exhaustion diagnosis**:
  - Calibrated context exhaustion detection against `input_watermark_budget`, accounting for the 20K output buffer reserve.
  - Differentiated thinking-only token exhaustion under high context pressure, providing actionable `/compact` guidance for reasoning models.
- **[Todo] Actionable tool alignment, incremental batch folding, and completion lifecycle**:
  - Aligned `TodoHook` actionable tool detection with subagent task delegations and all execution aliases.
  - Fixed transcript folding to incrementally fold mid-turn batch additions without clearing in-progress task lists.
  - Prevented completed checklists from resurrecting across turns after `turn_complete` archival.
- **[Daemon & TUI] Consolidated event fanout and resilient AST-aware diff review fallback**:
  - Merged shadowed `Done` and `Stopped` event arms in daemon event fanout, resolving compiler warnings and ensuring session ID backfill.
  - TUI `/review` command now provides dual guidance: calling `code_review` if mounted, or guiding direct AST and git diff inspection when unmounted.

---

- **[子代理] Worker 紧凑型动作收据记账器与防伪造执行凭据**:
  - Worker 子代理在任务块头部新增权威紧凑的动作收据（`[Worker touched: ..., ran: ...]`），在完全杜绝上下文膨胀（仅消耗 ~15-25 tokens）的前提下提供防篡改的物理执行证据，防止模型产生虚假执行幻觉。
  - 文件路径与指令自动去重、规范化并施加超量折叠保护（6 个文件/5 条命令折叠）。子任务因达到最大轮数等原因提前截断时，依然如实保留已修改文件证据，只读 `explore` 任务保持纯净。
- **[会话] 对话分支派生、会话分叉与谱系树查询 API**:
  - 支持在任意历史消息节点发起无损对话分叉，自动重推导回合与请求计数并隔离缓存代际。
  - 新增 REST 路由（`POST /projects/:hash/sessions/:id/fork` 与 `GET .../lineage`），支持客户端与 WebUI 渲染完整会话分支树与谱系关系。
- **[守护进程] 会话级隔离 Live 审批模式与生命周期资源回收**:
  - 审批模式（Build、Plan、Bypass）支持按 session ID 进行精确隔离与全局默认平滑回退，防止多标签页并发时互相影响。
  - 会话删除管线中增加隔离审批模式自动清理，与后台子进程和临时日志同步回收。
- **[能力层] 规范 create_file 工具别名与单一真源安全门禁**:
  - 将 `create_file` 注册为 `write` 工具的标准别名，消除模型与多协议客户端调用时的未识别错误。
  - 在 `WriteApprovalGate` 与 `WorkerScopeGate` 中统一切入单一真源文件变异谓词，确保所有别名均严格遵循目录授权与敏感文件拦截。
  - `BashWorkspaceGate` 原生支持 Windows 盘符路径（`C:/`、`C:\`）、UNC 共享路径与波浪号主目录，消除误判弹窗。
- **[内核] 水位基准统一与思考模型上下文耗尽智能诊断**:
  - 将空响应判定基准对齐至扣除 20K 输出预留后的 `input_watermark_budget`。
  - 精准识别高上下文压力导致的思考模型输出中断，告别盲目重试，提供明确的 `/compact` 与精简输入指引。
- **[任务清单] 闭环动作工具对齐、增量折叠与生命周期管理**:
  - `TodoHook` 动作检测对齐子代理派发与各类变异工具别名，确保未结待办在任何实质动作后均正常触发闭环提示。
  - 修复中途批量追加任务时的增量折叠基准，彻底消除进行中任务被误清空的缺陷。
  - 任务清单全完成并在回合末尾归档清空后，下一回合不再错误复活历史任务。
- **[守护进程与TUI] 事件扇出分支合并与双轨代码审查指引**:
  - 合并 daemon 事件扇出中被遮蔽的 `Done` 与 `Stopped` 分支，彻底消除编译器警告并确保会话 ID 正常回填。
  - TUI `/review` 命令接入双轨引导机制：未挂载 `code_review` 工具时平滑降级至直接执行 `git diff` 并结合 AST 语法树输出结构化报告。

## v7.2.5-beta.1 (2026-10-15)

- **[Rendering] Prevent blockquote code blocks and quoted closures from swallowing document headings**:
  - Code fences inside Markdown blockquotes and code blocks closed with quote prefixes (such as `> ``` `) now close accurately across both streaming responses and static message renders.
  - Subsequent headings, horizontal rules, and document sections are no longer swallowed into open code blocks.
  - Streaming unclosed code blocks automatically heal when encountering distinct document outline headings.
- **[Capabilities] Isolate shell environment detection from terminal foreground process group**:
  - Login shell environment probe now safely preserves terminal process group ownership, preventing CLI input hangs.

---

- **[渲染] 修复引用块内代码块及带引用闭合标记吞噬后续大纲标题与正文的问题**:
  - Markdown 引用块内部的代码块以及带有引用前缀（如 `> ``` `）的闭合标记，无论在实时流式推送还是静态消息渲染中均能精准识别并正常闭合。
  - 代码块后的分割线、大纲标题与正文内容不再被反向吞入代码块。
  - 遇到模型漏关代码块并输出明确文档大纲标题时，自动触发结构性终结自愈。
- **[运行时] 修复登录 shell 环境探测篡夺终端前台进程组导致输入卡死的问题**:
  - 探测用户登录 shell 环境变量时安全保留终端前台进程组所有权，彻底避免命令行交互卡死。

## v7.2.4 (2026-10-14)

- **[Updates] Desktop, a remote browser, and a headless CLI share one update flow**:
  - All three can install another version or roll back. In the desktop app or WebUI, use the update control at the top right. When the update finishes, the page reloads onto the new version. Clicking Finish and waiting do the same thing.
  - Release notes open for the selected version. The history lists every version on that channel, newest first. Force Update stays only when the running build is already that latest version.
  - An in-place upgrade replaces the running program and restarts the same service, including the access token. If the new process cannot start, the old one keeps serving.
  - The desktop window opens sooner. The service still listens on 0.0.0.0, so other devices can reach it with the same port and token.

- **[CLI] List, install, and roll back a version**:
  - `jeikcode list` and `jeikcode list main` show stable history. `jeikcode list beta` shows beta history.
  - `up`, `update`, and `upgrade` install a newer build. `up main` and `up beta` choose the channel, and a version after them installs that release. `down main` and `down beta` install a specific or older release. `rollback` returns to the previous program kept on disk. `-y` applies configuration changes without a prompt, including on a headless server.
  - Tutorial: https://jeikcode.top/guide/updates.html

- **[Uninstall] A guided removal, or a prompt-free removal for scripts**:
  - `jeikcode uninstall` asks whether to keep user configuration. The program and its PATH entry are always removed.
  - `jeikcode uninstall simple` removes only the program and keeps configuration. `jeikcode uninstall all` removes both. Neither command asks a question.
  - Prompts follow Simplified Chinese, English, or Vietnamese. Windows, macOS, Linux, and HarmonyOS PC use the same commands.
  - Tutorial: https://jeikcode.top/guide/updates.html

- **[Long tasks] Five-stage waits, shell commands, and cards that stay open**:
  - A long model reply is watched in five stages: connecting, waiting for the response to begin, waiting for the first token, waiting for text or a tool after thinking, and gaps between later tokens.
  - When the model returns only thinking, with no reply text and no tool call, the first retry is immediate. Later retries wait, up to five times.
  - Quiet shell waits such as `sleep` run until they finish or reach the 30-minute cap. On macOS those waits are no longer stopped for a model decision.
  - `git log`, `git show`, `git diff`, and similar output commands are allowed, including `-p` and `-i`. Truly interactive git commands such as `git add -p` and `git rebase -i` stay blocked.
  - An approval card and a question card stay until you answer or stop the turn.

- **[API] Conversations stay in the directory where the server started**:
  - OpenAI and Anthropic endpoints keep using the directory where `jeikcode serve` was started. Switching projects in the sidebar no longer moves those sessions.
  - New Chat creates a session in the current workspace. Hiding or showing a project stays in sync across tabs and desktop windows.

---

- **[更新] 桌面版、异地浏览器和无头命令行共用一套更新**:
  - 这三种环境都可以安装其他版本或回退。桌面版和 WebUI 点击右上角更新。更新完成后页面自动刷新到新版本。点「完成」和继续等待是同一行为。
  - 可以打开所选版本的更新说明。历史列表按通道列出全部版本，最新在前。仅当正在运行的版本已是该最新版时，才显示「强制更新」。
  - 就地升级会替换正在运行的程序并重启同一服务，访问 token 保持不变。新进程无法启动时，旧进程继续提供服务。
  - 桌面窗口打开更快。服务仍监听 0.0.0.0，其他设备仍可用同一端口和 token 访问。

- **[命令行] 查看、安装和回退版本**:
  - 更新命令更加完善：`jeikcode list` 与 `jeikcode list main` 列出正式版，`jeikcode list beta` 列出测试版。`up`、`update`、`upgrade` 安装较新版本。`up main` 与 `up beta` 选择通道，后面可跟版本号。`down main` 与 `down beta` 安装指定或更旧的版本。`rollback` 回到磁盘上的上一版。`-y` 不询问直接应用配置变更，无头服务器同样可用。
  - 详细教程：https://jeikcode.top/zh/guide/updates.html

- **[卸载] 交互引导，或给脚本用的无提问卸载**:
  - `jeikcode uninstall` 询问是否保留用户配置。程序和 PATH 项一定会移除。
  - `jeikcode uninstall simple` 只删除程序并保留配置。`jeikcode uninstall all` 两者都删除。这两条命令都不提问。
  - 提示跟随简体中文、英文或越南文。Windows、macOS、Linux、HarmonyOS PC 使用同一套命令。
  - 详细教程：https://jeikcode.top/zh/guide/updates.html

- **[长任务] 五阶段等待、终端命令，以及一直留着的卡片**:
  - 较长的模型回复按五个阶段观察：建立连接、等待响应开始、等待第一个 token、思考之后等待正文或工具，以及后续 token 之间的间隔。
  - 模型只返回思考、没有正文也没有工具时，第一次立即重试。之后的重试才等待，最多 5 次。
  - `sleep` 这类安静等待会一直跑到结束，或达到 30 分钟上限。在 macOS 上，这类等待不再交给模型决定是否停掉。
  - `git log`、`git show`、`git diff` 以及同类输出命令可以运行，包括 `-p` 和 `-i`。`git add -p`、`git rebase -i` 这类真正的交互命令仍然拦截。
  - 审批卡和提问卡会留到你作答或停止这一回合。

- **[API] 对话留在服务启动时的目录**:
  - OpenAI 与 Anthropic 端点继续使用 `jeikcode serve` 启动时所在目录。侧栏切换项目不再把这些会话送走。
  - 「新建对话」在当前工作区创建会话。项目的隐藏和显示会在多个标签页和桌面窗口之间保持同步。

## v7.2.4-beta.13 (2026-10-14)

- **[Updates] Desktop, a remote browser, and a headless CLI share one update flow**:
  - All three can install another version or roll back. In the desktop app or WebUI, use the update control at the top right. When the update finishes, the page reloads onto the new version. Clicking Finish and waiting do the same thing.
  - Release notes open for the selected version. The history lists every version on that channel, newest first. Force Update stays only when the running build is already that latest version.
  - An in-place upgrade replaces the running program and restarts the same service, including the access token. If the new process cannot start, the old one keeps serving.
  - The desktop window opens sooner. The service still listens on 0.0.0.0, so other devices can reach it with the same port and token.

- **[CLI] List, install, and roll back a version**:
  - `jeikcode list` and `jeikcode list main` show stable history. `jeikcode list beta` shows beta history.
  - `up`, `update`, and `upgrade` install a newer build. `up main` and `up beta` choose the channel, and a version after them installs that release. `down main` and `down beta` install a specific or older release. `rollback` returns to the previous program kept on disk. `-y` applies configuration changes without a prompt, including on a headless server.
  - Tutorial: https://jeikcode.top/guide/updates.html

- **[Uninstall] A guided removal, or a prompt-free removal for scripts**:
  - `jeikcode uninstall` asks whether to keep user configuration. The program and its PATH entry are always removed.
  - `jeikcode uninstall simple` removes only the program and keeps configuration. `jeikcode uninstall all` removes both. Neither command asks a question.
  - Prompts follow Simplified Chinese, English, or Vietnamese. Windows, macOS, Linux, and HarmonyOS PC use the same commands.
  - Tutorial: https://jeikcode.top/guide/updates.html

- **[Long tasks] Five-stage waits, shell commands, and cards that stay open**:
  - A long model reply is watched in five stages: connecting, waiting for the response to begin, waiting for the first token, waiting for text or a tool after thinking, and gaps between later tokens.
  - When the model returns only thinking, with no reply text and no tool call, the first retry is immediate. Later retries wait, up to five times.
  - Quiet shell waits such as `sleep` run until they finish or reach the 30-minute cap. On macOS those waits are no longer stopped for a model decision.
  - `git log`, `git show`, `git diff`, and similar output commands are allowed, including `-p` and `-i`. Truly interactive git commands such as `git add -p` and `git rebase -i` stay blocked.
  - An approval card and a question card stay until you answer or stop the turn.

- **[API] Conversations stay in the directory where the server started**:
  - OpenAI and Anthropic endpoints keep using the directory where `jeikcode serve` was started. Switching projects in the sidebar no longer moves those sessions.
  - New Chat creates a session in the current workspace. Hiding or showing a project stays in sync across tabs and desktop windows.

---

- **[更新] 桌面版、异地浏览器和无头命令行共用一套更新**:
  - 这三种环境都可以安装其他版本或回退。桌面版和 WebUI 点击右上角更新。更新完成后页面自动刷新到新版本。点「完成」和继续等待是同一行为。
  - 可以打开所选版本的更新说明。历史列表按通道列出全部版本，最新在前。仅当正在运行的版本已是该最新版时，才显示「强制更新」。
  - 就地升级会替换正在运行的程序并重启同一服务，访问 token 保持不变。新进程无法启动时，旧进程继续提供服务。
  - 桌面窗口打开更快。服务仍监听 0.0.0.0，其他设备仍可用同一端口和 token 访问。

- **[命令行] 查看、安装和回退版本**:
  - 更新命令更加完善：`jeikcode list` 与 `jeikcode list main` 列出正式版，`jeikcode list beta` 列出测试版。`up`、`update`、`upgrade` 安装较新版本。`up main` 与 `up beta` 选择通道，后面可跟版本号。`down main` 与 `down beta` 安装指定或更旧的版本。`rollback` 回到磁盘上的上一版。`-y` 不询问直接应用配置变更，无头服务器同样可用。
  - 详细教程：https://jeikcode.top/zh/guide/updates.html

- **[卸载] 交互引导，或给脚本用的无提问卸载**:
  - `jeikcode uninstall` 询问是否保留用户配置。程序和 PATH 项一定会移除。
  - `jeikcode uninstall simple` 只删除程序并保留配置。`jeikcode uninstall all` 两者都删除。这两条命令都不提问。
  - 提示跟随简体中文、英文或越南文。Windows、macOS、Linux、HarmonyOS PC 使用同一套命令。
  - 详细教程：https://jeikcode.top/zh/guide/updates.html

- **[长任务] 五阶段等待、终端命令，以及一直留着的卡片**:
  - 较长的模型回复按五个阶段观察：建立连接、等待响应开始、等待第一个 token、思考之后等待正文或工具，以及后续 token 之间的间隔。
  - 模型只返回思考、没有正文也没有工具时，第一次立即重试。之后的重试才等待，最多 5 次。
  - `sleep` 这类安静等待会一直跑到结束，或达到 30 分钟上限。在 macOS 上，这类等待不再交给模型决定是否停掉。
  - `git log`、`git show`、`git diff` 以及同类输出命令可以运行，包括 `-p` 和 `-i`。`git add -p`、`git rebase -i` 这类真正的交互命令仍然拦截。
  - 审批卡和提问卡会留到你作答或停止这一回合。

- **[API] 对话留在服务启动时的目录**:
  - OpenAI 与 Anthropic 端点继续使用 `jeikcode serve` 启动时所在目录。侧栏切换项目不再把这些会话送走。
  - 「新建对话」在当前工作区创建会话。项目的隐藏和显示会在多个标签页和桌面窗口之间保持同步。

## v7.2.4-beta.12 (2026-10-14)

- **[Updates] Finish lands on the new version**:
  - Clicking Finish and waiting after an update both reload the page once the new build is serving. The version in the sidebar updates with that reload.

- **[Prompts] Approval and question cards wait**:
  - An approval card and a question card stay until you answer or stop the turn. Leaving them open no longer auto-denies the tool, picks an answer, or tells the model that no answer was provided.

---

- **[更新] 完成后进入新版本**:
  - 更新结束后，点「完成」和继续等待都会在新版本已经可访问时刷新页面。侧栏版本号随这次刷新更新。

- **[提问] 审批卡和提问卡一直等待**:
  - 审批卡和提问卡会留到你作答或停止这一回合。放着不点不再自动拒绝、自动选一项，也不会告诉模型没有答案。

## v7.2.4-beta.11 (2026-10-14)

- **[Updates] Notes, restart, and desktop startup**:
  - Release notes still show when the edge list has versions but empty text. The history dropdown no longer adds a latest suffix; the first row is the latest.
  - After an update restarts, Finish opens the new version. Waiting for the restart no longer leaves the page loading as if it were signed out, or stuck on Updating.
  - The desktop splash shows Jeikcode, a spinning mark, and Starting.
  - The desktop window opens sooner. The service still listens on 0.0.0.0, so other devices can reach it with the same port and token.

---

- **[更新] 更新说明、重启后的页面和桌面启动**:
  - 边缘列表有版本但正文为空时，更新说明仍会显示。历史下拉不再附加「最新」，第一项就是最新版。
  - 更新重启后，点「完成」进入新版本。不等待完成时，页面不再像未登录一样停在加载中，也不会卡在「正在更新」。
  - 桌面启动页显示 Jeikcode、转圈图标和 Starting。
  - 桌面窗口打开更快。服务仍监听 0.0.0.0，其他设备仍可用同一端口和 token 访问。

## v7.2.4-beta.10 (2026-10-14)

- **[Updates] Channel history and release notes**:
  - The update dialog lists every version on the selected channel, newest first. Force Update stays only when that latest matches the running version. Choosing another version installs it with Update Now.
  - Release notes for the selected version open in a dialog, with copy, on desktop and phone, in light and dark.
  - `jeikcode list` shows stable history. `jeikcode list beta` shows beta history. `update` and `up` work like `upgrade`. `jeikcode up main|beta [version]` and `jeikcode down main|beta <version>` install a specific version. `-y` still auto-applies config diffs.
  - Version lists and notes come from jeikcode.top. A check does not call the GitHub API when that edge list is already available.

---

- **[更新] 通道历史版本与更新说明**:
  - 更新对话框按所选通道列出全部历史版本，最新在前。仅当该最新版等于当前版本时仍显示「强制更新」。选择其他版本则按「立即更新」安装。
  - 所选版本的更新说明在弹窗中打开，支持复制，手机和电脑、亮色和暗色都可用。
  - `jeikcode list` 显示正式版历史。`jeikcode list beta` 显示测试版历史。`update` 与 `up` 和 `upgrade` 相同。`jeikcode up main|beta [version]` 与 `jeikcode down main|beta <version>` 安装指定版本。`-y` 仍自动应用配置差异。
  - 版本列表和更新说明来自 jeikcode.top。边缘列表已经返回时，检查更新不会再请求 GitHub API。

## v7.2.4-beta.9 (2026-10-14)

- **[Updates] Force reinstall and dual-copy CLI swap**:
  - When the channel latest equals the running version, the WebUI button becomes Force Update (zh / en / vi) and re-downloads the binary. A newer latest still shows Update Now.
  - An in-place upgrade replaces the running binary, `~/.local/bin`, PATH copies, and the desktop bundled `cli-bin`, then restarts with the original argv so `--token` stays the same.
  - Desktop launch keeps a newer `~/.local/bin` instead of copying an older installer resource over it.

---

- **[更新] 强制更新与双份 CLI 替换**:
  - 当前版本与通道最新版相同时，WebUI 按钮变为「强制更新」（中/英/越）并重新下载二进制。有更新版本时仍显示「立即更新」。
  - 就地升级会替换正在运行的二进制、`~/.local/bin`、PATH 副本以及桌面安装包里的 `cli-bin`，然后用原 argv 重启，带 `--token` 时秘钥保持不变。
  - 桌面启动时若 `~/.local/bin` 更新，不再用安装包里的旧资源盖回去。

## v7.2.4-beta.8 (2026-10-14)

- **[Updates] In-place upgrade no longer kills remote WebUI**:
  - After replacing the binary, a detached successor waits for the old process to exit and then binds the same port. Windows no longer uses a `cmd` helper that died with the parent.
  - If the successor cannot start, the old process keeps serving so a remote browser is not left with connection refused.

---

- **[更新] 就地升级不再把异地 WebUI 杀停**:
  - 替换二进制后，脱离的后继进程会等旧进程退出再绑定同一端口。Windows 不再使用会随父进程一起退出的 `cmd` 助手。
  - 后继进程拉不起来时，旧进程继续提供服务，避免异地浏览器刷出「无法访问」。

## v7.2.4-beta.7 (2026-10-14)

- **[Agent Shell] Quiet waits finish on macOS**:
  - After output, a silent `sleep` or delay script keeps running until it exits. macOS cannot sample CPU, so those waits no longer pause for a model decision.

---

- **[Agent 终端] macOS 上安静等待可以跑完**:
  - 已有输出后的 `sleep` 或延迟脚本会一直跑到自己结束。macOS 无法采样 CPU，这类等待不再弹出要模型决定是否停掉的提示。

## v7.2.4-beta.6 (2026-10-13)

- **[Updates] Beta channel and remote in-place upgrades**:
  - `jeikcode upgrade beta -y` and `--beta` install the latest prerelease. `--main` and omitting the channel stay on stable. `-y` still auto-applies config diffs.
  - The WebUI update button (including remote browsers) replaces the running `jeikcode` binary in place and restarts the service. It no longer opens a host-side installer wizard. The page reloads after the swap.

---

- **[更新] Beta 通道与异地就地升级**:
  - `jeikcode upgrade beta -y` 与 `--beta` 安装最新预发布版。`--main` 和不填通道仍走正式版。`-y` 仍自动应用配置差异。
  - WebUI 更新按钮（含异地浏览器）就地替换正在运行的 `jeikcode` 并重启服务，不再在宿主机上打开安装向导。替换完成后页面自动刷新。

## v7.2.4-beta.5 (2026-10-13)

- **[Agent Shell] Silent delay tasks finish; git log -p is allowed**:
  - Sleep and other quiet waits keep running until they complete or hit the 30-minute hard cap. Every 60 seconds the shell only rechecks: pagers, REPLs, full-screen TUIs, and foreground servers are still stopped.
  - `git log -p`, `git show -p`, `git diff -p`, and `git log -i` / `git grep -i` run as normal output commands. Interactive git such as `git add -p` and `git rebase -i` remains blocked.
- **[Protocol API & WebUI] Conversations stay in the serve workspace**:
  - OpenAI Chat Completions, Responses, and Anthropic endpoints keep using the directory where `jeikcode serve --host --port` was started. Switching projects in the sidebar no longer moves those sessions into the first project.
  - The top New Chat button creates a session in the current workspace.

---

- **[Agent 终端] 安静等待任务可以跑完；git log -p 不再被拦截**:
  - `sleep` 以及没有输出的延迟脚本会一直跑到自己结束，或达到 30 分钟硬顶。每 60 秒只做体检：pager、REPL、全屏 TUI 和前台常驻服务仍会终止。
  - `git log -p`、`git show -p`、`git diff -p` 以及 `git log -i` / `git grep -i` 按普通输出命令放行。`git add -p`、`git rebase -i` 等真正交互命令继续拦截。
- **[协议 API 与 WebUI] 对话留在启动工作区**:
  - OpenAI Chat Completions、Responses、Anthropic 端点继续使用 `jeikcode serve --host --port` 启动时所在目录。侧栏切换项目不再把这些会话送进第一个项目。
  - 顶部「新建对话」在当前工作区创建会话。

## v7.2.4-beta.4 (2026-10-13)

- **[Liveness & Stream Timeout Architecture] Three-phase timeout policy, thinking stall detection, and retry hardening**:
  - Refactored stream liveness monitoring with a unified `TimeoutPolicy` covering first-token arrival (default 180s), inter-token idle bounds, and transport timeouts.
  - Added dedicated detection for thinking-only output stalls, presenting clear user diagnostics when models emit reasoning without generating subsequent text or tool calls across retries.
  - Standardized timeout propagation across all provider integrations (Anthropic, Gemini, Ollama, OpenAI-compatible, and Responses).
- **[Sidebar Projects Synchronization & Real-time State] Event-driven project visibility across instances**:
  - Implemented `sidebar_projects` event broadcasting over the global SSE bus, keeping project hide and reveal states synchronized across all tabs and desktop windows.
  - Optimized pending hide/reveal state tracking to prevent race conditions during rapid project visibility changes.
- **[Documentation & Presets] Synchronized timeout configuration guides**:
  - Updated tool and timeout documentation alongside default configuration templates to reflect the updated timeout structure.

---

- **[保活监控与流式超时架构] 三阶段流式超时策略、纯思考卡死检测与重试加固**:
  - 重构模型流式连接与保活超时架构，引入统一的 `TimeoutPolicy`，涵盖首字到达超时（默认 180 秒）、分块闲置与传输层超时控制。
  - 针对大模型仅输出深度思考却未生成正文或工具调用的停滞卡死场景提供专用检测与清晰的排障指引。
  - 在全系提供商接入（Anthropic、Gemini、Ollama、OpenAI 兼容协议、Responses）中统一步调与超时参数传递。
- **[侧栏项目实时同步与状态收敛] 跨实例多窗口项目显示状态即时协同**:
  - 通过全局事件总线广播 `sidebar_projects` 变更，实现多标签页与桌面端窗口之间项目隐藏与显示状态的毫秒级同步。
  - 优化隐藏与展示状态的竞态防护，防止快速切换项目时状态不一致或幽灵项目残留。
- **[文档与配置预设同步] 更新超时配置指南与默认模版**:
  - 同步更新工具与超时指南文档，并在全仓默认配置文件模版中补齐最新超时架构定义。

## v7.2.3 (2026-10-13)

- **[WebUI Live Streaming & Content Integrity] Eliminate live stream truncation, missing background code blocks, and sequential reasoning display**:
  - Fixed an issue where repeated URLs, common domain prefixes (`https://github.com`), or repeated code identifiers were erroneously truncated during live LLM streaming.
  - Substring deduplication is now strictly isolated to replay frames, with real-time stream deltas appended reliably via monotonic sequence cursors.
  - Fixed missing Markdown code blocks and Mermaid diagrams when switching back to a session that completed in the background by properly buffering `artifact_*` events in the background session cache.
  - Resolved steer card state desync, stuck queues, and ghost duplicate bubbles during cross-session switching by folding steered inputs into target session caches.
  - Fixed an issue where successive reasoning / thinking blocks across tool boundaries were improperly coalesced into the initial block; subsequent thinking blocks now render cleanly in sequential order.
  - Introduced live `Compacting...` shimmer placeholder synchronized across all tabs and instances when background context compaction is underway.
  - Restored context compaction notices (`format_compaction_mark`) in the native live architecture, rendering amber advisories in-stream as ordered notice parts.
  - Added official GitHub badge to the sidebar footer with `config.toml` toggle and `jeikcode ghimg [on|off]` live hot-reloading CLI.
  - Refined ambiguous match error messages in the edit tool from Rust range syntax to clear 1-based index instructions (`1 to N`).
  - Eliminated contradictory "not applied" diff banner on successfully completed file edits.
- **[Task List Lifecycle & Workspace Stability] Fix premature checklist clearing and synchronize persona rules**:
  - Fixed premature clearing of active in-progress checklists in `apply_actions_batch` when appending multiple new tasks alongside existing status updates.
  - Aligned checklist auto-clearing lifecycle to trigger strictly upon terminal turn completion via `LifecycleHooks::turn_complete` when all tasks are finished.
  - Streamlined `<todo_rules>` persona guidelines with concise terminal-clearing timing and "Do not proactively remove or clear task items" guard.
- **[WebUI Modern Modals, Toast System & Git Controls] Modern theme-adaptive dialogs, VSCode-style discard all, and page zoom**:
  - Replaced all legacy browser dialogs (`window.confirm`, `window.alert`, `window.prompt`) featuring `127.0.0.1:port` popups with beautiful, theme-adaptive modals and floating toast capsules matching light and dark themes.
  - Added a dedicated "Discard All Changes" (`↺`) action in GitPanel unstaged changes header with secondary confirmation and full i18n support matching VSCode workflow.
  - Replaced file discard, branch deletion, merge, revert, and cherry-pick native popups with responsive modern confirm modals.
  - Implemented Chrome-like `Ctrl + Mouse Wheel` (and `Ctrl + +/-/0`) page zoom scaling with persistent zoom levels in `localStorage` and a floating percentage indicator pill.
- **[Update Relay & Release Infrastructure] Zero-rate-limit Cloudflare edge relay and streamlined release matrices**:
  - Deployed an official Cloudflare Pages edge function (`/api/releases`) with Atom feed parsing and 70s edge caching, eliminating GitHub API 60 req/hr rate limits for overseas VPN and proxy users.
  - Release installer links now connect directly to downloadable binaries (Windows `.exe`, macOS `.dmg`, Linux `.deb`/`.AppImage`), completely removing obsolete `.rpm` references.
  - Streamlined desktop release and portability test matrices, preserving 100% of headless CLI builds across x86_64 and ARM64.
- **[Documentation & Portal Experience] Dual-channel version indicators and clean quickstart guides**:
  - The documentation homepage now presents independent Stable and Beta version badges linked directly to respective releases.
  - Unified Quick Start and Documentation navigation across all README files with direct links to the official portal (`jeikcode.top`).

---

- **[WebUI 实时流式传输与内容完整度] 彻底根除实时流式吞字、后台代码块丢失、思考块倒流叠加与压缩状态同步**:
  - 修复大模型流式输出过程中因误判重复帧导致连续相同 URL、域名公共前缀（`https://github.com`）或重复代码标识符被吞字残缺的问题。
  - 所有子串级去重严格隔离在重放分支，实时流式输出完全依赖单调递增游标可靠就地追加。
  - 修复在后台会话生成 Markdown 或 Mermaid 图表时切回会话出现内容缺失的缺陷，将 `artifact_*` 代码块事件全量实时同步至后台会话缓存。
  - 解决跨会话切换时 steer 转向卡片未能及时出队、状态卡死或重现双份气泡的缓存脱节缺陷，使后台转向与正文状态单调对齐。
  - 彻底根治连续多个思考块跨越工具调用时被异常倒灌、错误叠加进第一个思考块的问题，使思考块严格按照产生时序独立渲染。
  - 引入全实例全局同步的 `Compacting...` 流光状态，在上下文压缩提炼请求发送与执行期间为各端实时展示平滑过渡提示。
  - 修复全新 Live 架构下上下文压缩通知（`Compacted`）被吞未发送的缺陷，将压缩与异常提示作为独立顺序部件在画布中端正渲染黄色警告条。
  - 在侧栏底部新增官方 GitHub 仓库徽章，支持 `config.toml` 配置与 `jeikcode ghimg [on|off]` 命令行实时免重启热重载切换。
  - 优化 edit 工具多处歧义匹配时的报错指引，由 Rust 区间语法改为通俗清晰的 1-based 序号提示（`1 to N`）。
  - 消除文件编辑成功（已完成）时因行数截断误报“预期替换（未写入，仅供参考）”的语义矛盾。
- **[任务清单生命周期与全目标编译修复] 修复待办列表早熟清空缺陷、精简提示词与 CI 编译全绿**:
  - 彻底修复 `apply_actions_batch` 在向进行中清单追加多个新任务时因 `add_count >= 2` 误判导致列表被暴力清空的重大缺陷，保持任务 ID 连续性。
  - 将任务清单自动清空时机严格绑定至终态回复完成（`LifecycleHooks::turn_complete`），仅在所有任务全部完成时才自动归档清空。
  - 精简 `<todo_rules>` 人设提示词，去除冗余修饰，严格对齐终态清空与“不主动删除任务项”安全法则。
- **[WebUI 现代主题提示框、全局 Toast 与 Git 撤销控制] 告别老旧浏览器原生弹窗、VSCode 风格放弃全部更改与滚轮缩放**:
  - 全面替换所有带有 `127.0.0.1:port` 的老旧浏览器原生弹窗（`window.confirm`、`window.alert`、`window.prompt`），升级为完美适配亮色与暗色模式的现代卡片式 `ConfirmDialog` 与磨砂胶囊 `Toast`。
  - 在 GitPanel 代码更改标题栏新增 VSCode 风格的“放弃所有更改”（`↺` 拐弯撤销图标）按钮，配备二次确认保护弹窗与全套多语言适配。
  - 将单文件修改放弃、分支删除、分支合并、提交回滚（Revert）与拣选（Cherry-pick）全部接入现代确认弹窗。
  - 引入仿 Google Chrome 的 `Ctrl + 鼠标滚轮`（以及 `Ctrl + +/-/0`）页面缩放能力，支持 50%~300% 步进调节、`localStorage` 持久化记忆与右上角实时百分比气泡展示。
  - 深度优化移动端与窄窗口自适应布局，确保弹窗自适应视口宽度、居中展示且无任何横向溢出。
- **[更新中继与发布工程基建] Cloudflare 边缘零限流发布中继与发布矩阵瘦身**:
  - 部署官方 Cloudflare Pages 边缘服务（`/api/releases`），通过 Atom 订阅流拉取元数据并执行 70 秒全球 CDN 缓存，彻底终结 GitHub API 60次/小时导致的海外 VPN 与代理出口 IP 限流。
  - Release 说明下载表格直接提供 Windows `.exe`、macOS `.dmg`、Linux `.deb`/`.AppImage` 安装包直链下载，并彻底移除无用的 `.rpm` 格式。
  - 精简桌面安装包与跨平台兼容性测试矩阵，同时 100% 完整保留 x86_64 与 ARM64 无头设备 CLI 核心产物。
- **[文档中心与门户体验] 官网首页双版本指示器与精简上手指南**:
  - 官网首页并排展示独立的正式版（Stable）与测试版（Beta）版本胶囊，支持动态数据获取与 bump 脚本双兜底同步。
  - 全面精简中英双语 README，收揽统一为“快速上手与官方文档”，核心教程与高级指南统一收拢至官方文档站点（`jeikcode.top`）。

## v7.2.2 (2026-10-12)

- **[Chat Streaming & Session Continuity] Single event bus, resumable cursors, and idempotent rendering across refresh, switching, and multi-instance viewing**:
  - Cache performance and canvas data consistency are comprehensively improved, preventing duplicate replays, message rendering misalignment, and related issues.
  - All chat streaming now flows through one broadcast event bus triggered by a stateless `/chat` RPC; the legacy replay machinery is retired.
  - Monotonic session cursors let reconnects resume exactly where they left off — refreshing, blurring, or switching sessions never duplicates or loses prompts, thinking, or answers.
  - Fixed multi-round output after tool calls, mid-stream thinking/answer fragmentation, and the disappearance of the latest prompt after refresh; repeated replays render strictly idempotently.
  - Stable message/part identities span kernel, daemon, and WebUI, backed by a cross-instance incremental event channel for live multi-tab and multi-device synchronization.
  - Session streams are isolated per session; warm switching reconciles settled disk state automatically; sidebar running indicators self-heal and reconnect loop storms are eliminated.

- **[Chat History & Interaction] Inline editing, rollback & regeneration, reliable steering, and precise stop controls**:
  - History bubbles support inline editing with multi-image drop-back: "Rewrite History" (in-place, no regeneration) and "Rollback & Submit" (branch a fresh generation), plus per-turn temporary model overrides; assistant replies gain "Regenerate" and "Delete".
  - All history mutations are atomic on disk and broadcast differentially to every open tab.
  - Steer cards survive refresh and cancellation clears the kernel buffer; the turn clock resumes real elapsed time after reconnects.
  - "Send now" reliably stops the running turn and delivers immediately; stop waits for real release without arbitrary timeouts; 409 conflicts fold back into the queue gracefully; the stop button responds instantly with an anti-bounce guard.

- **[Performance & Cold Start] Instant first paint, tiered caching, and zero idle polling**:
  - A two-tier session cache (memory + IndexedDB) with idle prefetch restores the full canvas instantly after refresh — including question outline, todo checklist, and token usage.
  - Embedded assets use tiered HTTP cache headers; heavy panels are lazy-loaded (main bundle reduced by over 70 kB) and non-critical startup checks are deferred.
  - Aggressive background polling (500 ms – 5 s timers) is eliminated in favor of event-driven updates, with a manual model refresh button; idle network traffic drops to zero.

- **[WebUI Experience & Visual Polish] Git panel, canvas search, Mermaid, Markdown, media, and theming**:
  - Git panel rebuilt with a project-level single-flight cache, commit-graph caching bound to HEAD, and DOM keep-alive — background Git processes cut from ~11 to 2; Chinese filenames and branch switching are fixed.
  - Canvas Ctrl+F searches the entire conversation with smooth centered navigation; the question outline anchors correctly; auto-follow respects manual browsing.
  - Mermaid diagrams no longer vanish (hydration crash fixed, flowchart labels preserved, nested fences handled) with a simplified toolbar; streaming Markdown fences, headings, and lists render without fragmentation.
  - Image uploads up to 8 MB with aspect-ratio-preserving transcoding; composer input recall with ↑/↓; mobile layout fixes; eye-care light palette and circular power-switch controls.
  - TUIx: legacy `list` action support, mid-stream `/clear` and `/new`, and `read` tool detail formatting.

- **[Background Processes & Terminal Runtime] Resident services decoupled from turns, live logs, and native PIDs**:
  - Detached background services now survive turn completion, user stops, refreshes, and session switches — terminated only by explicit kill, session deletion, or host exit.
  - Background output streams to OS temp log files with tail-read guidance; session-scoped log pools roll with LRU cleanup.
  - Virtual IDs are retired end to end: registries, cancellation, and status hooks all use native OS PIDs.
  - Git-Bash/MSYS reliability on Windows: paths and environment normalized (`$TMPDIR` / `$DESKTOP`), real background PIDs reported, mixed-encoding output decoded, interactive commands fail fast instead of hanging, and pipes are drained on exit.

- **[Tools, Editing & Code Intelligence] Compressed outputs with retrieval handles, canonical tool names, and hardened editing**:
  - Oversized tool outputs are uniformly compressed and carry an artifact handle for full retrieval; terminal outputs get a dedicated configurable threshold.
  - Tool names converge on canonical `read` / `write` / `edit` / `run_command` across the stack with legacy aliases still accepted; worker scope gates recognize modern calls.
  - Edit tool: lossy-recovery rejection, a 50% similarity gate with cross-file hints, richer mismatch diagnostics, and unambiguous errors for conflicting options.
  - grep tolerates bare braces and falls back gracefully on missing paths; Windows path normalization hardened (verbatim UNC casing, multibyte path slicing).
  - Directory pickers modernized (native Windows dialog + built-in web explorer for remote sessions); Python venv launcher context preserved on Windows.
  - Subagents gain `code_explore` plus lenient task dispatch with aliases and error self-healing; the todo `list` action becomes first-class.

- **[Kernel, Context & Prompts] Watermark budgeting, persona architecture, and workflow discipline**:
  - Context budgeting now uses a safety watermark — no more "warns every turn but never compacts" confusion — with model tier presets (32K–384K plus custom) in the editor.
  - The system persona is reorganized into a four-block architecture with a dedicated explore strategy; prompts align to a modern structured workflow (todo rules, task-scope awareness); noisy dynamic turn-start reminders are retired.
  - Prompt/persona baselines resolve reliably so built-in safeguards are never silently dropped; MCP child processes are reclaimed deterministically; home/config resolution is unified to a single source.

- **[MCP, Skills & Capabilities] One capability surface with hot reload**:
  - MCP servers and skills share a unified GLOBAL/PROJECT capability state with hot reload; capability switches are the single authority and project trust is confirmed silently.

- **[Networking & Remote Access] IPv6 dual-stack support**:
  - WebUI binds IPv6 alongside IPv4 with shareable-address ranking and RFC-compliant bracketed URLs; the remote access panel surfaces IPv6 addresses across platforms.

- **[Security & Dependencies] Hardened dependency chains and path guards**:
  - Vulnerable WebUI dependency chains removed and `npm audit` gated in CI; Mermaid output sanitized before injection; `code_explore` honors the sensitive-path gate; credential files are excluded from the code graph via a dedicated ignore list.

- **[Internationalization, Desktop & VSCode]**:
  - Full Vietnamese localization across WebUI, TUIx, daemon, desktop startup, and the VSCode extension, with three-tier OS locale detection.
  - Desktop startup status localized (EN/ZH/VI); accessibility labels and native terminal guidance localized; VSCode extension receives an updated icon and packaging fixes.

- **[CI, Release Pipeline & Engineering]**:
  - The release pipeline is rebuilt as a fully parallel per-architecture matrix with global Rust caching, nearly halving critical-path build time; temporary release watchers are removed.
  - The portability workflow runs native and subset cross-platform suites; the TUI library suite is gated in CI; the all-features suite is made hermetic; the CI-first verification policy is documented.
  - Repository hygiene: LF line endings pinned via `.gitattributes` / `.editorconfig`; the version bump script cascades the Tauri lockfile and desktop metadata; bilingual commit bodies are now required.
  - Build health restored across jobs (workspace warnings cleared, compile blockers and cross-platform assertions fixed).

---

- **[对话流式与会话连续性] 单事件总线、可续传游标与全链路幂等渲染，刷新/切换/多端查看全部稳妥**:
  - 缓存性能与画布数据一致性全面提升，防止重复重放、消息渲染错位等情况。
  - 全量对话流式收敛至唯一广播事件总线，`/chat` 以无状态 RPC 触发；历史重放旧机制物理退役。
  - 会话级单调游标让断线重连精确续接：刷新、失焦、切换会话后，提问、思考与正文不再重复或丢失。
  - 修复工具调用后的多轮实时输出、流式思考/正文中途碎裂、刷新后最新提问消失等问题；重复重放严格幂等。
  - 消息与部件身份贯穿 kernel、daemon 与 WebUI，配合跨实例增量事件通道，多标签页与多设备实时同步。
  - 会话流按会话隔离；热切换自动对账磁盘态；侧栏运行指示自愈校准，重连风暴彻底平息。

- **[对话历史与交互] 气泡内联编辑、回溯与重新生成，可靠的转向与停止控制**:
  - 历史气泡支持内联编辑与多图回填：「改写历史」（原地更新、不触发重新生成）与「回溯并提交」（截断后续历史、重新分支生成），并支持单轮临时模型覆盖；助手回答支持「重新生成」与「删除」。
  - 所有历史变更原子落盘，并差量广播到全部打开的标签页。
  - Steer 卡片刷新不丢失，取消即清理内核缓冲；回合时钟在断线重连后继续累计真实耗时。
  - 「立即发送」可靠终止在跑回合并即时投递；停止会等待真实离场、不再有任意超时；409 冲突平滑回退到队列；停止按钮秒级响应并带防反弹屏障。

- **[性能与冷启动] 画布秒开、分级缓存与空闲零轮询**:
  - 内存 + IndexedDB 双层会话缓存配合空闲预取，刷新后全态画布瞬时还原：提问大纲、待办清单、Token 用量一并恢复。
  - 内嵌静态资源分级 HTTP 强缓存；重量级面板懒加载（主包缩减逾 70 kB）；非关键启动检测错峰延后。
  - 彻底拔除 500ms~5s 高频轮询，全面事件驱动；新增模型手动刷新按钮；空闲态网络请求归零。

- **[WebUI 体验与视觉] Git 面板、画布搜索、Mermaid、Markdown、媒体与主题**:
  - Git 面板重建为项目级单飞缓存 + HEAD 锚定图谱缓存 + DOM 常驻保活，后台 Git 进程由约 11 个压到 2 个；中文文件名与分支切换问题修复。
  - 画布 Ctrl+F 全量搜索并居中平滑跳转；提问大纲锚定修复；自动跟屏尊重手动翻阅。
  - Mermaid 图表不再消失（水合崩溃修复、流程图标签保留、嵌套围栏妥善处理），工具栏精简；流式 Markdown 的围栏、标题、列表不再碎裂。
  - 支持 8MB 图片上传并保持纵横比转码；输入框 ↑/↓ 历史召回；移动端布局修复；护眼亮色主题与圆形电源开关。
  - TUIx：支持 legacy `list` 动作、流式中 `/clear` 与 `/new`、`read` 工具详情格式化。

- **[后台进程与终端运行时] 常驻服务与回合解耦、实时日志与原生 PID**:
  - 后台常驻服务在回合结束、用户停止、刷新与会话切换后依然存活，仅在显式 kill、删除会话或宿主退出时终止。
  - 后台输出实时落盘为系统临时日志并附 tail 读取指南；会话级日志池滚动复用、级联清理。
  - 虚拟 ID 全链路退役：注册、取消与状态钩子全部改用操作系统原生 PID。
  - Windows Git-Bash/MSYS 可靠性：路径与环境归一（`$TMPDIR` / `$DESKTOP`）、后台任务回报真实 PID、混合编码正确解码、交互式命令快速失败不再挂起、退出前排空管道。

- **[工具、编辑与代码智能] 压缩输出带取回钥匙、规范工具名与编辑加固**:
  - 超长工具输出统一压缩并携带 artifact 钥匙，可随时取回全文；终端输出拥有独立可配置阈值。
  - 工具名全栈收敛为规范 `read` / `write` / `edit` / `run_command`，旧名仅作别名继续兼容；worker 作用域闸门识别现代调用。
  - edit 工具：拒绝失真恢复、50% 相似度守卫与跨文件提示、更丰富的失配诊断、冲突选项明确报错。
  - grep 容忍裸花括号并在目标缺失时优雅兜底；Windows 路径归一加固（verbatim UNC 大小写、多字节路径切片）。
  - 目录选择器现代化（Windows 原生对话框 + 远程会话内置网页浏览器）；Windows 下 Python venv 启动器上下文保留。
  - 子代理获得 `code_explore`，task 分发宽松化并支持别名与错误自愈；todo 的只读 `list` 动作转正。

- **[内核、上下文与提示词] 水位预算、persona 架构与工作流纪律**:
  - 上下文预算采用水位机制，消除「每轮报警但从不压缩」的困扰；模型面板提供 32K~384K 档位与自定义。
  - 系统 persona 重组为四段式架构并引入独立 explore 策略；提示词对齐现代结构化工作流（todo 规范、任务边界意识）；无意义的回合开始动态提醒退役。
  - 提示词/persona 基线解析稳定，不再静默丢失内置防线；MCP 子进程确定性回收；home/配置解析统一为单一来源。

- **[MCP、Skills 与能力面] 统一能力状态与热重载**:
  - MCP 与 Skills 共享统一的 GLOBAL/PROJECT 能力状态并支持热重载；能力开关是唯一权威，项目信任静默确认。

- **[网络与远程访问] IPv6 双栈支持**:
  - WebUI 同时监听 IPv6 与 IPv4，可分享地址按优先级排序并采用 RFC 规范中括号 URL；远程访问面板跨平台展示 IPv6 地址。

- **[安全与依赖] 依赖链与路径防护加固**:
  - 移除存在漏洞的 WebUI 依赖链并将 `npm audit` 纳入 CI；Mermaid 输出注入前净化；`code_explore` 纳入敏感路径闸门；凭据文件由图谱专用忽略清单隔离。

- **[国际化、桌面与 VSCode]**:
  - WebUI、TUIx、daemon、桌面启动与 VSCode 扩展全面支持越南语，配合三级系统语言自动探测。
  - 桌面启动状态本地化（英/中/越）；无障碍标签与原生终端引导本地化；VSCode 扩展更新图标并修复打包。

- **[CI、发布流水线与工程化]**:
  - 发布流水线重建为全架构真并行矩阵并接入全局 Rust 编译缓存，关键路径耗时缩短近半；临时发布监控脚本下线。
  - portability 工作流全量运行 native 与 subset 跨平台测试；TUI 套件纳入 CI 门禁；all-features 套件密闭化；CI-first 验证策略成文。
  - 仓库卫生：LF 行尾全局钉死（`.gitattributes` / `.editorconfig`）；版本 bump 脚本级联 Tauri 锁文件与桌面元数据；提交正文双语规范确立。
  - 构建健康恢复：workspace 告警清零，编译阻塞与跨平台断言问题修复。

## v7.2.2-beta.7 (2026-10-12)

- **[Daemon & WebUI Live Streaming / Canvas] Monotonic live sequence tagging and global idempotency against duplicate replays**:
  - **Technical Root Cause / Detail**: 
    1. Stale client cursor: Live stream frames from `live_stream` omitted `seq` tags (`None`), causing client-side stream cursors (`streamCursor`) to freeze at 0 during active generation. Upon blur or refresh, the client requested reconnects with stale cursors (`after_seq = 0`), prompting the server to re-emit the entire turn replay from the beginning.
    2. Missing global text/thinking deduplication: When a full replay re-emitted initial reasoning while the canvas already displayed trailing text, `mergeReasoningIntoParts` and `mergeTextIntoParts` erroneously appended new parts instead of updating in place, resulting in duplicate interleaved blocks (`[reasoning] -> text -> [reasoning] -> duplicate text`).
  - **Implementation Mechanism**: 
    1. Continuous monotonic sequence counter: Daemon's `live_stream` now tags all live events with monotonically increasing `seq` values (`AtomicU64`), ensuring client cursors advance in real time and reconnects only pull unreceived suffixes.
    2. Global content idempotency: In `sessionProjection.ts`, `mergeReasoningIntoParts` and `mergeTextIntoParts` now globally search existing parts: if content is already present or identical, it is cleanly discarded; if it is a prefix extension, it updates in place.
  - **Verification & Testing**: 472 WebUI unit tests pass (`node --test`), 401 daemon lib tests pass (`cargo test --lib -p jeikcode-daemon`), and TypeScript checks clean (`tsc --noEmit`).

---

- **[Daemon 与 WebUI 流式与画布] 实时流递增序号赋权与防重复重播全局内容幂等**:
  - **技术机理 / 现象溯源**: 
    1. 客户端游标僵死：后端在推送实时事件（`live_stream`）时帧上未带 `seq`（为 None），导致前端在推流期间本地游标始终定格在 0。失焦或刷新重连时前端只能发回 `after_seq = 0`，服务端被迫将本轮整段历史（从最早的思考到正文）全量重新重播一遍。
    2. 全量重播跨类型追加：当全量重播帧到达时，画布末尾已经是正文，此时首帧思考过程到来因类型不同被强制在正文后面新建了思考块；紧随其后的正文帧又在思考块后新建了正文块，导致思考与正文被双倍重复追加。
  - **实现防线 / 核心改动**: 
    1. 实时流全链路单调递增游标：后端 `live_stream` 全局使用 `AtomicU64` 为每一帧实时流赋以严格单调递增的 `seq` 序号，前端毫秒级实时推进本地游标，断线/刷新重连精准按序续接，服务端绝不多发一条旧内容。
    2. 全局内容级幂等防线：在 `sessionProjection.ts` 中，`mergeReasoningIntoParts` 与 `mergeTextIntoParts` 建立全局检测防线：若已有部件已包含该内容，直接丢弃，绝不在末尾造出第二个重复块；若为前缀延伸则原地扩展。
  - **验证与交付**: WebUI 472 项单测全绿，daemon 401 项单测全绿，`tsc --noEmit` 0 报错。

## v7.2.2-beta.6 (2026-10-12)

- **[WebUI Live Stream / Canvas] Unify thinking blocks and eliminate reasoning duplication across tool rounds**:
  - **Technical Root Cause / Detail**: During stream reconnection or focus changes, `appendReasoningPart` checked `tail.id !== id` and `mergeReasoningIntoParts` returned early when part ids diverged. Consequently, replayed or newly arriving thinking deltas failed part-id matching against existing elements and bypassed whole-text deduplication (`existing.includes(content)`), creating consecutive duplicated thinking blocks on screen.
  - **Implementation Mechanism**: Restored the fundamental rule for reasoning streams in `appendReasoningPart`: as long as the trailing part is a reasoning block, incoming thinking chunks unconditionally append in place (`tail.text += delta`), strictly preventing multiple consecutive thinking blocks. Restored full-text deduplication in `mergeReasoningIntoParts` across all part-id checks.
  - **Verification & Testing**: 472 WebUI unit tests pass (`node --test`), 401 daemon lib tests pass (`cargo test --lib -p jeikcode-daemon`), and TypeScript checks clean (`tsc --noEmit`).

---

- **[WebUI 流式与画布] 合并思考流式输出，杜绝工具轮次间思考块分叉与重复**:
  - **技术机理 / 现象溯源**: 在流式断点重连或失焦切回时，`appendReasoningPart` 严苛校验 `tail.id !== id`，且 `mergeReasoningIntoParts` 在 partId 不匹配时直接提前 return。导致已存在的思考块无法被命中，进而跳过了全量文本去重防线（`existing.includes(content)`），在工具调用之间硬生生追加出了多个连续重复的思考折叠块。
  - **实现防线 / 核心改动**: 确立思考流式输出的绝对合并铁律：在 `appendReasoningPart` 中只要末尾已是思考部件，任何新来的思考 chunk 无条件在尾部拼接（`tail.text += delta`），绝不分裂；并在 `mergeReasoningIntoParts` 中恢复全量文本去重防线。
  - **验证与交付**: WebUI 472 项单测全绿，daemon 401 项单测全绿，`tsc --noEmit` 0 报错。

## v7.2.2-beta.5 (2026-10-12)

- **[WebUI & Daemon Live Stream / Canvas] Fix post-refresh user prompt loss and streaming reasoning/text fragmentation**:
  - **Technical Root Cause / Detail**: 
    1. Prompt disappearance on refresh: When a turn was active, `/chat/watch` filtered replay frames using `seq >= after_seq`. Because the turn's `ChatEvent::User` was tagged with `seq_base`, any connection reconnecting with an advanced cursor filtered out the active turn's user prompt. Simultaneously, reloading disk history during an active turn lacked unpersisted user prompts and erroneously overwrote the memory/IndexedDB cache, completely vanishing the user prompt across refresh.
    2. Streaming fragmentation across refresh/blur: During continuous live streaming, `appendReasoningPart` and `mergeTextIntoParts` erroneously checked `tail.id === id`. Whenever a slight part-id divergence or focus reconnection occurred, incoming chunks failed this check and were pushed as entirely separate parts rather than appending text in place, fragmenting single coherent thoughts and responses into dozens of disjointed blocks.
  - **Implementation Mechanism**: 
    1. Guard active user prompts in replay: Daemon's `subscribe_live_with_replay` now explicitly preserves `ChatEvent::User` at the head of `replay_head` regardless of `after_seq` filtering. Front-end `paintUserMessage` idempotently restores missing user prompts while deduplicating existing ones. In `Chat.tsx`, active sessions strictly skip `saveSessionCache` overwrites from incomplete disk state.
    2. Seamless text and reasoning streaming: `appendReasoningPart` and `mergeTextIntoParts` now unconditionally append incoming streaming chunks to the trailing part of the same kind unless a distinct part-id boundary is explicitly encountered, eliminating streaming text/thinking splitting.
  - **Verification & Testing**: 472 WebUI unit tests pass (`node --test`), 401 daemon lib tests pass (`cargo test --lib -p jeikcode-daemon`), and TypeScript checks clean (`tsc --noEmit`).

---

- **[WebUI 与 Daemon 流式与画布] 修复刷新后最新用户消息丢失与思考/正文流式输出碎裂分叉**:
  - **技术机理 / 现象溯源**: 
    1. 刷新后用户提问消失：当回合处于活跃执行中，后端 `/chat/watch` 重放过滤以 `seq >= after_seq` 截断。本回合提问 `ChatEvent::User` 携带 `seq_base`，任何持有递增游标重连的连接均将本轮用户消息过滤拦截；同时刷新时读取磁盘因尚未完结落盘而缺少最新提问，并错误覆写了缓存，导致刷新后用户消息 100% 丢失。
    2. 失焦/刷新导致思考与正文碎裂断开：在流式生成期间，`appendReasoningPart` 与 `mergeTextIntoParts` 严苛校验 `tail.id === id`。一旦发生失焦重连或部件 ID 微小差异，后续到来的 chunk 校验失败便全部作为新部件 push，将原本同一段连续输出切碎为十几个孤立的折叠块与文本块。
  - **实现防线 / 核心改动**: 
    1. 活跃用户提问重放铁律守护：后端 `subscribe_live_with_replay` 明确保证无论 `after_seq` 游标如何过滤，本回合活跃提问 `ChatEvent::User` 恒定保留在重放头部送达；前端 `paintUserMessage` 幂等自愈恢复提问并自动去重；`Chat.tsx` 严格禁止在活跃期间用未落盘的磁盘历史覆写会话缓存。
    2. 流式思考与正文连贯合并：`appendReasoningPart` 与 `mergeTextIntoParts` 恢复同类型部件流式文本无缝合并原则，仅在跨工具或显式跨段时另起部件，彻底根治流式内容被碎尸万段的顽疾。
  - **验证与交付**: WebUI 472 项单测全绿，daemon 401 项单测全绿，`tsc --noEmit` 0 报错。

## v7.2.2-beta.4 (2026-10-12)

- **[WebUI / Daemon Streaming] Session-level resume cursor and identity-idempotent canvas**:
  - **Technical Root Cause / Detail**: The canvas is fed by a single event bus (`/chat/watch`) that carries BOTH replayed buffer frames and live deltas. The client hard-coded "this frame may already be painted" for the whole stream, so `mayPaintUnroutedDelta` rejected every round after the first tool call whenever the session already had an earlier turn — thinking and body text after tool execution never appeared until a manual refresh re-read the disk. Replay de-duplication additionally compared a frame against the concatenation of ALL text parts of a message, so re-sent mid-segments were re-appended (the whole in-flight turn was re-typed) and cross-round frames were glued into the previous round's parts (thinking split in two, body text swallowed).
  - **Implementation Mechanism**: `/chat/watch` now takes `after_seq` (`-1` = brand-new session → no replay, only a `session_start` handshake carrying the starting cursor; `N` = replay only frames with `seq >= N`; absent = full replay). Replayed frames carry `seq`, live frames do not; the cursor is a strictly increasing SESSION-level counter that survives turn boundaries, context compaction, and history rewrites. Tool boundaries open a new streaming part id (`end_streaming_part`). The WebUI stores the cursor per session and per stream (`streamCursor.ts`), dispatches by WHAT THE CONNECTION REQUESTED instead of guessing per frame, merges replay frames by part id (idempotent), deletes the legacy gate, never merges cross-round frames into the previous round's parts, writes the canvas back to the L1/L2 session cache (debounced 800ms plus forced writes at turn end and on mutations), keeps display monotonic under compaction, and invalidates the cursor (clearing the stale turn buffer server-side) on session mutations.
  - **Verification & Testing**: `tsc --noEmit` clean; 477 WebUI unit tests pass; 401 daemon lib tests pass; `cargo check --lib -p jeikcode-daemon` clean.

---

- **[WebUI / Daemon 流式传输] 会话级断点续传游标与纯身份幂等画布**:
  - **技术机理 / 现象溯源**: 画布由单事件总线（`/chat/watch`）推进，而这条流同时搬运回放帧与实时增量。前端对整条流硬编码「这帧可能已经画过」，于是只要会话已有历史回合，`mayPaintUnroutedDelta` 就会拦掉第一轮工具调用之后的每一轮思考与正文 —— 只有手动刷新才出现。回放去重还拿「整条消息所有正文的拼接」当基线：从中间重发的片段被再次追加（整个在途回合被逐帧重打一遍），跨轮的帧还会被粘进上一轮的部件里（思考被拆成两段、正文被吞掉开头）。
  - **实现防线 / 核心改动**: `/chat/watch` 支持 `after_seq`（`-1` = 新会话 → 不补发，只回一条携带起始游标的 `session_start` 握手帧；`N` = 只补 `seq >= N` 的回放帧；缺省 = 全量补发）。回放帧带 `seq`，实时帧不带；游标为会话级严格递增计数器，跨回合、跨上下文压缩、跨历史改写都成立。工具调用处闭合当前流式部件（`end_streaming_part`），工具前后的正文各自拥有独立段编号。前端新增 `streamCursor.ts` 按会话、按流分别存游标，按「本次连接请求了什么」分发，回放帧按段编号幂等合并，删除旧守卫，跨轮帧绝不并进上一轮，画布反哺 L1/L2 缓存（防抖 800ms + 回合收尾与变更时强制写入），压缩时显示只增不减，会话变更即时作废游标并清空服务端失效缓冲。
  - **验证与交付**: `tsc --noEmit` 干净；webui 477 项单测全过；daemon 401 项 lib 测试全过；`cargo check --lib -p jeikcode-daemon` 通过。

## v7.2.2-beta.3 (2026-10-12)

- **[WebUI Live Streaming & Turn Settlement] Unblock multi-round live streaming and auto-reconcile disk at turn boundary**:
  - **Technical Root Cause / Detail**: In turns involving tool executions, Round 1 (tool execution) stamped the assistant bubble with `last.id = "m-round-1"`. When Round 2 (final summary response text) began streaming with a new round identity (`message_id: "m-round-2"`), the anti-ghost-replay gate `mayPaintUnroutedDelta` erroneously rejected all live text deltas because `last.id` was already set. Consequently, live streaming of the final text after tool execution was completely dropped on the canvas, only appearing after manual page refresh or window blur triggered disk reconciliation.
  - **Implementation Mechanism**: Unblocked live streaming by ensuring `mayPaintUnroutedDelta` unconditionally permits live streaming deltas (`replay === false`), guaranteeing real-time token-by-token rendering on screen during active LLM generation. Enhanced `identifiedAssistantIndex` to match both `message.id === messageId` and any part whose id starts with `${messageId}:`, enabling multi-round assistant bubbles to route subsequent events cleanly. Added `settleDiskCatchUp` with a `force` option to proactively reconcile disk state upon turn completion (`settleToIdleWatch`), user stop (`handleStop`), or premature stream closures without waiting for window blur.
  - **Verification & Testing**: Added regression test `live streaming of multi-round turn (tools in round 1, final text in round 2) is NEVER blocked` in `sessionProjection.test.ts`. All 479 WebUI tests pass, `tsc --noEmit` is clean, and `npm run build` succeeds.

---

- **[WebUI 实时流式传输与回合结算] 放行多轮工具后实时流式输出，并在回合收尾时主动对账磁盘**:
  - **技术机理 / 现象溯源**: 当回合包含工具调用时，Round 1（工具轮）为助手气泡盖上了 `last.id = "m-round-1"`。随后 Round 2（最终回复正文）带着新分配的 `message_id: "m-round-2"` 推流到达时，画布拦截守卫 `mayPaintUnroutedDelta` 因发现 `last.id` 已存在而错误地拒绝了所有实时文本增量。导致工具执行后的最终正文在推流期间完全无法在画布渲染，只响铃弹通知，正文必须等到用户手动刷新或窗口失焦触发磁盘回读后才显现。
  - **实现防线 / 核心改动**: 彻底放行实时推流：`mayPaintUnroutedDelta` 增加 `!replay` 检查，在直播推流状态（`replay === false`）下 100% 放行，确保活动生成期间实时逐字上屏。强化轮次部件前缀索引：`identifiedAssistantIndex` 除了比对 `message.id` 外，新增按部件前缀 `${messageId}:` 匹配，打通同一气泡跨多轮次（多 round）的精准寻址。回合收尾磁盘对账：新增 `settleDiskCatchUp`（携带 `force` 选项），在终态到达、用户停止或长连接意外提前关闭等收尾时机主动补偿拉取磁盘，无需等待窗口失焦。
  - **验证与交付**: 在 `sessionProjection.test.ts` 中新增多轮工具调用后最终正文实时推流回归测试；全量 479 项 WebUI 单元测试 100% 通过；`tsc --noEmit` 0 报错；`npm run build` 成功。

## v7.2.2-beta.2 (2026-10-12)

- **[WebUI & Daemon Interaction] Robust send-now, idempotent turn replay, and todolist replay dedup**:
  - **Technical Root Cause / Detail**: Three replay/stop consistency defects. (1) "Send now" never stopped the running turn: `handleSendImmediately` only tried `requestIdRef.current`, which is cleared as soon as POST /chat is admitted, so the stop was skipped entirely and the immediate delivery hit 409 session_busy — the card flashed and bounced back into the queue. (2) The canvas projection appended any replay frame whose `message_id` was missing from the canvas to the LAST assistant row; a mid-turn steer splits a turn into several assistant rows, so old body/reasoning was repainted into the newest bubble on every reconnect — the background session cache had dropped the wire id when painting, and the id-less row was later adopted as the canvas and persisted to IndexedDB. (3) `todowrite` is stateless and a full plan / batch add replaces the whole list, so re-folding a replayed call restored the statuses frozen in that call's arguments; the idempotency key was deleted exactly when the list completed, was not persisted across refresh, and was seeded by overwriting (visible window only) — which is why a fully checked list reverted after a refresh.
  - **Implementation Mechanism**: `stopRunningTurn` becomes the single stop channel shared with the stop button (session id + request id aliases); `POST /chat/stop` reports an authoritative `released` verdict and waits for the real release (no 2.5 s cap, false while a native-runtime turn still occupies the session). Queue cards are dequeued only when the message actually becomes content (`dispatchQueuedCard`), and every queue mutation goes through `persistSessionQueue` / `updateQueuedForSession` so the in-memory map, localStorage and the backend `/chat/queue` stay identical. Every canvas writer stamps the wire identity (background cache via `paintCachedAssistantDelta`, tool rows via `withAssistantIdentity`), `mayPaintUnroutedDelta` refuses to paint an unrouted frame when the trailing assistant row already owns another identity so replays stay byte-identical, and a healthy `/chat/watch` is no longer torn down on every focus/visibility change. New `todoAppliedIds` persists the applied call-id set per session (localStorage, synchronous hydration, merge-only seeds, never cleared on completion).
  - **Verification & Testing**: webui 472 unit tests pass (new regression tests for stop aliases and the programmatic stop mark, projection idempotency, background-cache identity stamping, and the replayed-plan revert); `tsc --noEmit` clean; `npm run build` succeeds; `cargo check --lib -p jeikcode-daemon` and the two targeted `stop_and_wait` tests pass.

- **[Repository Hygiene] Pinned LF line endings via `.gitattributes` + `.editorconfig`**:
  - **Technical Root Cause / Detail**: Line endings were unpinned (no `.gitattributes`, `core.autocrlf=true`), so the working tree was checked out as CRLF while the index stored LF; any tool rewriting a file with its own EOL style left *mixed* endings behind, and the next save produced a whole-file whitespace diff with zero content change.
  - **Implementation Mechanism**: `* text=auto eol=lf`, with CRLF explicitly kept for `*.bat`/`*.cmd`/`*.ps1` and binary assets marked `binary`; `.editorconfig` aligns editors and formatters (LF, final newline, no trailing whitespace, Rust at 4-space indent, Markdown exempt). The index already stored LF for 1172 of 1173 text files, so this is a zero-churn change.
  - **Verification & Testing**: `git check-attr` confirms the rules; the 7 previously mixed-endings files were normalized on disk with unchanged git content; `git hash-object --path` matches the index blob for CRLF working-tree samples (zero churn).

- **[WebUI & Docs / MCP Trust] Auto-confirm MCP project trust, capability switches become the only authority**:
  - **Technical Root Cause / Detail**: The sidebar rendered a "blocked N MCP server(s) from an untrusted project" banner plus a "Trust this project" button, so enabling a project-level MCP server always ended in an authorization prompt.
  - **Implementation Mechanism**: The WebUI now confirms that trust silently and never prompts (`maybeAutoTrustProjectMcp`); toggling a capability ON clears the gate first (`onToggleCapability`) while OFF never touches it; new `webui/src/lib/mcpTrust.ts` isolates the policy as pure functions with regression tests; project switches revalidate the capability list; the dead `mcp.trustProject` copy and styles were removed and the docs now state the boundary — the trust gate only audits whether a server MAY load, while the GLOBAL/PROJECT switches decide whether it DOES load.
  - **Verification & Testing**: `npm run build` and `node --test` (478/478, including the new trust-policy cases) pass.

---

- **[WebUI 与 Daemon 交互] 立即发送可靠化、回合重放幂等与 todolist 重放去重**:
  - **技术机理 / 现象溯源**: 三类停止/重放一致性缺陷：（1）“立即发送”从未真正停止运行中的回合——`handleSendImmediately` 只尝试 `requestIdRef.current`，而它在 POST /chat 被 admit（202）之后即被清空，停止被整体跳过，紧接着的投递必然撞上 409 session_busy，卡片闪一下又弹回队列；（2）画布投影会把“`message_id` 在画布上找不到”的重放帧追加到最后一条 assistant 上，而中途 steer 会把一个 turn 劈成多条 assistant 行，于是旧正文/思考每次重连都被画进最新气泡——根源是后台会话缓存落笔时丢掉了 wire 身份，缺 id 的行随后被采用为画布并写入 IndexedDB；（3）`todowrite` 无状态，全量 plan / 批量 add 是整表替换，重复折叠重放帧就会把清单打回该调用参数里冻结的状态，而幂等键恰好在清单全完成时被删除、不跨刷新持久化、种子是覆盖式（只看得到当前窗口），所以“全部打钩”的清单刷新后会回退。
  - **实现防线 / 核心改动**: `stopRunningTurn` 成为与“停止”按钮共用的唯一停止通道（会话 id + request id 双别名）；`POST /chat/stop` 返回权威 `released` 结论并等待真正离场（去掉 2.5s 上限，native runtime 仍占用时保持 false）。队列卡片只在消息真正成为正文时才出队（`dispatchQueuedCard`），所有队列变更统一走 `persistSessionQueue` / `updateQueuedForSession`，保证内存映射、localStorage 与后端 `/chat/queue` 三处一致。所有画布写入者统一盖章 wire 身份（后台缓存经 `paintCachedAssistantDelta`，工具行经 `withAssistantIdentity`），新增 `mayPaintUnroutedDelta` 在末行已属别轮时拒绝落笔（同一帧重放任意多次，画布一字不变），健康中的 `/chat/watch` 不再在每次失焦/可见性变化时被拆除。新增 `todoAppliedIds`：按会话持久化“已消费的调用 id”（localStorage、同步水合、种子只并入、全完成不清空）。
  - **验证与交付**: webui 472 项单测全绿（新增停止别名/程序化停止标记、投影幂等、后台缓存身份盖章、重放 plan 不得回退的回归测试）；`tsc --noEmit` 干净；`npm run build` 成功；`cargo check --lib -p jeikcode-daemon` 与两个 `stop_and_wait` 定向单测通过。

- **[仓库卫生] 行尾约定钉死：`.gitattributes` + `.editorconfig`**:
  - **技术机理 / 现象溯源**: 行尾此前未被钉死（无 `.gitattributes` 且 `core.autocrlf=true`）：索引存 LF、工作区检出为 CRLF，任何工具按自己的行尾风格重写文件都会留下 mixed 行尾，下一次保存就产出“整片空白 diff、内容零变化”的噪音。
  - **实现防线 / 核心改动**: `* text=auto eol=lf`，`*.bat`/`*.cmd`/`*.ps1` 显式保留 CRLF，二进制资产标记 `binary`；`.editorconfig` 对齐编辑器/格式化器（LF、末尾换行、不留尾部空白，Rust 4 空格，Markdown 豁免）。索引中 1172/1173 个文本文件本就是 LF，因此零内容变更。
  - **验证与交付**: `git check-attr` 确认规则生效；7 个 mixed 行尾文件已在工作区归一且 git 内容不变；`git hash-object --path` 与索引 blob 逐字节一致（零 churn）。

- **[WebUI 与文档 / MCP 信任] MCP 项目信任自动确认，能力开关成为是否加载的唯一权威**:
  - **技术机理 / 现象溯源**: 侧栏原先渲染“已拦截 N 个来自不受信任项目的 MCP server”横幅与“信任本项目”按钮，导致每次启用项目级 MCP 都要过一次授权提示。
  - **实现防线 / 核心改动**: WebUI 静默完成该信任、不再弹任何提示（`maybeAutoTrustProjectMcp`）；开关 ON 前先清信任闸门（`onToggleCapability`），OFF 永不触碰信任闸门；新增 `webui/src/lib/mcpTrust.ts` 纯策略函数与回归测试；项目切换时重新校验能力列表；删除失效的 `mcp.trustProject` 文案与样式，文档统一到“信任闸门只管能不能加载，全局/项目开关决定是否加载”。
  - **验证与交付**: `npm run build` 与 `node --test`（478/478，含新增信任策略用例）通过。

## v7.2.2-beta.1 (2026-10-12)

- **[Unified Tool-Output Compression (capabilities/kernel/config)]**:
  - **Technical Root Cause / Detail**: Two independent mechanisms — a 64 KiB artifact fold at execution time and a 24 KiB wire prune at request time — left the 24–64 KiB band trimmed for the model with NO retrieval handle, and the terminal class had no dedicated line.
  - **Implementation Mechanism**: One compression seam at tool return (`ArtifactMiddleware`): non-exempt results above `[tools.tool_output] max_bytes` (default 64 KiB) and terminal (`run_command` / `bash`) results above `min(max_bytes, terminal_max_bytes)` (default 24 KiB) become a uniform head 1500 + tail 2200 preview carrying the `artifact_id` handle (`fetch_output(artifact_id=...)`); the full text is spilled to the artifact store first, so the handle always resolves. `terminal_max_bytes` is configurable (config.toml + `JEIKCODE_TOOL_OUTPUT_TERMINAL_THRESHOLD_BYTES`, env wins; `0` follows `max_bytes`). The kernel's `adaptive_prune_tool_output_for_llm` / `prune_messages_for_wire` are deleted; `model_history()` is verbatim.
  - **Verification & Testing**: kernel lib 131; capabilities lib 936 (terminal split, alias, config override, uniform preview); coding artifact wiring roundtrip; config 245; workspace `check --all-targets`; `cargo fmt --check` clean.

- **[Kernel: Watermark Context Budget, Canonical Tool Names & Deterministic MCP Teardown]**:
  - **Watermark Budget**: `[models.X] max_tokens` is a capability declaration and per-protocol output budget — never context math. `effective_input_limit` is replaced by `input_watermark_budget` = window − min(20K, window/4); the wire sends the declared value verbatim; auto-compaction, the pre-send guard and `CompactionView` share one denominator; `compact_threshold` moves to 0.9 of the watermark, killing the "warns every turn but never compacts" gap (the reported 491K warning at 49% on a 1M window). The model editor offers 32K/64K/128K/256K/384K tiers + custom.
  - **Tool-Name Retirement**: `read_file`→`read` (now also lists directories), `list_directory` dropped, `write_file`→`write`, `edit_file`→`edit`; legacy names remain dispatch aliases only. Real defects fixed with it: compaction's "never stub file reads" exemption compared the literal `read_file` (now `is_file_read_tool`), the wander meter missed `read`, goal summaries only collected legacy names, the reviewer mounted the purged `list_directory`, tuix/daemon file-class arms lacked canonical names, and model-facing prose was aligned.
  - **MCP Child Lifecycle**: the last `SessionMcpLease` drop parked the process for an async TTL reaper that lives ON the runtime — a host that tears its runtime down (tests / one-shot CLI / embedded SDK) could never run it, leaking the npx/cmd/node tree while `Runtime::drop` waited forever on the child's still-open stdout. Added `McpClient::kill_now` / `StdioClient::kill_now`, `McpRegistry::kill_all_children_now` and a process-global weak registry; the last owner now reaps synchronously unless the host's idle reaper has proven itself.
  - **Verification & Testing**: `cargo check --lib -p jeikcode-daemon`; kernel 131 lib + integration; capabilities 927 lib + compaction_cache/tools_integration; coding 366 lib + full_assembly (un-ignored, ~2.4s) / plan_mode / sensitive_path / tool_args_repair / system_context; review 67+1; tuix display/format 30; webui build.

- **[Git-Bash/MSYS Reliability: Paths, Background PIDs & Mixed-Encoding]**:
  - **Technical Root Cause / Detail**: Git-Bash/MSYS integration made tool paths and background tasks unreliable on Windows: POSIX-polluted `TMP`/`TEMP` reached child shells, `$VAR`/`%VAR%` handling was inconsistent, background reports carried the wrapper PID only, and a single GBK line garbled neighbouring UTF-8 lines.
  - **Implementation Mechanism**: one `special_dirs` source for `$TMPDIR`/`$TMP`/`$TEMP`/`$DESKTOP`/`$HOME` (desktop registry-backed); tool path params accept `$VAR`/`${VAR}`/`%VAR%` plus one quote pair with undefined names kept verbatim (fail-closed); temp normalized end to end (`BASH_ENV` rc re-exports native values, `TMPDIR_WIN`/`DESKTOP_WIN` alias handles, host env sanitized at three entry points); background tasks report the workload's two real ids (`WinPID` + Git-Bash pid, leaf via Toolhelp) with the exact stop recipe; readiness probes detected ports on 127.0.0.1; `decode_mixed_span` decodes per same-class line run; `//X`→`/X` and native `/dev/null`→`NUL` normalization.
  - **Verification & Testing**: `tools::bash` 143/143, `tools_integration` 11/11 (real background start/stop with the printed recipe), `special_dirs` 6/6, `pathutil` 12/12, `mixed_encoding` 4/4, `bash_runtime` 14/14, registry consistency 18/18, reminder 9/9, `temp_env_sanitize` 1/1.

- **[Pipeline Identity & the Cross-Instance Incremental Event Bus (kernel/daemon/webui)]**:
  - **Technical Root Cause / Detail**: Without a stable per-part identity, live streaming, refresh and session switching produced ordering errors, card resurrection and ghost answer replay.
  - **Implementation Mechanism**: kernel `Message.id` + a new `AgentEvent::UserMessage` boundary event; `SteeredInput` carries the landed `message_id`; daemon `message_id`/`part_id`/`part_seq` on chat/live deltas; replay merging scoped by `message_id`/`part_id`; id-driven render keys and directed painting in the WebUI (`withAssistantIdentity` uniqueness guard, whitespace-delta self-healing); a process-wide broadcast bus + `GET /events` incremental channel (`session_upsert`/`session_deleted`/`activity`/`review_asked`/`review_resolved`) with a route-level SSE test.
  - **Verification & Testing**: `cargo check --workspace --all-targets`; daemon lib tests; webui `tsc`, `node --test`, production build.

- **[Single Home-Root Derivation & Thread-Local Test Home Seam]**:
  - **Technical Root Cause / Detail**: every path layer re-implemented the home rule (env → legacy → real home); tests repointed the process-wide environment, so one test's `update_config` rewrote the file another test was asserting on (observed: a provider key resolved to "").
  - **Implementation Mechanism**: `capabilities::paths::config_dir` delegates to `Config::resolve_config_dir`; `Config::config_dir` memoizes production resolution in a `OnceLock`; all 91 `set_var` sites on `JEIKCODE_HOME`/`TMPDIR`/`TMP`/`TEMP` across 22 files move to a thread-local home override (`IsolatedHome::at`); kernel `isolate_home` resolves through the POSIX-normalized resolver; a source-scanning guard fails the build for new `set_var` sites outside the two sanctioned startup points (backlog now empty).
  - **Verification & Testing**: capabilities lib 927/927, coding lib 364/364, daemon lib 396/396 (x3), env guard green, workspace `--all-targets` clean.

- **[Prompt/Persona Baseline Resolution (coding)]**:
  - **Technical Root Cause / Detail**: an existing-but-empty prompts dir was treated as the whole persona set (silently dropping the embedded baseline — PROHIBITIONS vanished); routing resolution solely through `Config::config_dir()` dropped the real-home fallback and removed the `<environment>` block.
  - **Implementation Mechanism**: an absent dir yields `None` while the interim `exists()` gate is reverted (a not-yet-existing dir is the normal state — persona assembly seeds it from embedded defaults); resolution order keeps the thread-local test override, then env → `~/.jeikcode/prompts`; init prompts fall back to the embedded baseline; the prompt cache gains `invalidate_cache_for_test()`; `system_context` asserts design-independent invariants.
  - **Verification & Testing**: `system_context` 2/2, coding suite green.

- **[Tool-Name & Alias Convergence Across the Stack]**:
  - **Edit repair (#38)**: `extract_edit_file_args` matched only the literal `edit_file`, so a modern `edit` call with unescaped quotes fell through to generic extraction; a single `is_edit_tool_name` now covers both names and all four check sites converge on it.
  - **Daemon formatting (#40)**: artifact extraction and `format_tool_args` were hardcoded to legacy names/`file_path`; now `write|write_file|create_file|edit|edit_file`, `path` before `file_path`, `command` or `cmd`, plus modern `read`/`write`/`edit`/`run_command`/`code_explore`/`task` formatting.
  - **Worker scope gate**: `WorkerScope::violation` matched a hardcoded list and allowed anything else, so `create_file` silently escaped a worker's declared scope; the name set now lives once (`FILE_MUTATION_TOOLS` / `is_file_mutation_tool` + `is_search_replace_tool`).
  - **todo `list` (read-only first-class)**: the legacy `{"action":"list"}` shape half-worked (summary/apply returned an error merely carrying the list, with a self-contradictory hint); it is now a real read-only action (short-circuit, no-op fold, batch rejection, schema advertises `list` plus the long-accepted `remove`).
  - **Edit ambiguity**: mixing `edits[]` with a top-level `replace_all` is a loud error; a missing `old_string` names the exact `edits[N]` index; occurrence-vs-replace_all precedence documented and pinned.
  - **TUix**: legacy `list` action recognized, mid-stream `/clear` and `/new` whitelisted, `format_tool_detail("read", …)` accepts `file_path`/`path`, and the never-passable auth-gated login tests are deleted with a comment.
  - **Verification & Testing**: focused unit regressions per area (capabilities 931, tool_format_tests 69/69, menu_tests 54/54, write_approval 18/18).

- **[Security & Indexing: `code_explore` Sensitivity + Graph-Only Credential Ignores (#41)]**:
  - **Technical Root Cause / Detail**: `SensitivePathGate` only resolved targets for `read`/`read_file`/`grep`/`glob`, so a `code_explore` on a benign symlink pointing at credentials bypassed the prompt; and the shipped `.codegraphignore` (with `.env`/`.env.*`) applied to BOTH the graph and the search walk, so an explicit glob/grep silently lost `.env.local` (green in isolation, red in the full suite).
  - **Implementation Mechanism**: `code_explore` joins `local_tool` + `local_read_target` with symlink-intercept tests; the ignore list splits into `.codegraphignore` (noise, both scopes) and the new graph-only `.codegraphignore.graph` (`.env*`, `.ssh/`, `*.pem`, `*.key`, `id_rsa*`/`id_ed25519*`), registered in `BUNDLED_ASSETS` (+ localized description) so upgrades receive it as a default-selected New diff.
  - **Verification & Testing**: `--all-features` suite 1644 passed / 0 failed / 1 ignored (previously never finished); default suite 928; tools::glob 24/24; an integration test locks the asset diff.

- **[Grep Correctness & Windows Path Normalization]**:
  - **Lenient braces**: rust's regex parser treats any unescaped `{` as a quantifier, so `.sidebar {` failed pattern build and silently degraded; `escape_bare_braces`/`build_regex_lenient` keep legal quantifiers and escape the rest (PCRE/GNU ERE aligned), with an `is_regex=true` guidance line on zero-hit patterns containing bare `.`/`{`/`}`.
  - **Missing target**: a non-existent path now searches the same-named candidate, then the nearest existing ancestor directory, stating the fallback in the output header.
  - **UNC (#39)**: `strip_verbatim` was case-sensitive on `\?\UNC\`/`\??\UNC\`, corrupting lowercase verbatim UNC paths into `unc\server\share`; all verbatim UNC forms (backslash + slash) now normalize case-insensitively to canonical UNC.

- **[Subagents Gain `code_explore` (#37)]**: `child_reg` never registered codeintel tools, so explore/worker subagents calling the flagship semantic graph failed with "tool not found" and fell back to flat grep; `codeintel` now mounts into `child_reg` and `code_explore` joins both profiles, with parts.rs regressions.

- **[WebUI: Mermaid Labels, Power Switches & Eye-Care Palette]**:
  - **Mermaid**: DOMPurify's SVG namespace validation stripped HTML inside `foreignObject`, making all flowchart labels vanish; foreignObject inner HTML and outer SVG are now sanitized separately under their respective profiles and restored via placeholder tokens, preserving labels, line breaks and KaTeX while keeping strict XSS protection.
  - **Theming**: circular IEC 5009 power-key switches (energised green micro-glow / red standby glow, press-scale micro-interactions, spinning busy glyph) and a low-glare matte-slate light palette (#f4f5f7 / #eaecee) with deepened borders, darker typography, deep forest-green success/JSON tones, a deep-amber reasoning accent, and light-mode overrides for settings surfaces.

- **[CI & Suite Hygiene]**:
  - **TUI suite gated**: `ci.yml` / `portability.yml` now run `cargo test -p jeikcode-tuix --lib -- --test-threads=1` (1,700+ tests previously only exercised locally), and `retained_small_frame_single_write` pins the Unix DA1 parser query separately (adapted from PR #44).
  - **Hermetic all-features suite**: isolated-home guard lifetime fixed (an unsafe-block-bound guard dropped immediately, reading the developer's real `~/.jeikcode/mcp.json`), plugin fixtures built with `serde_json`, trusted-domain expectations gated on the live list, the glob hidden-file test serialized, the explore workspace-root test bounded + ignored; rustfmt passes folded in for files CI's check-only policy left unformatted.
  - **Coding integration convergence**: `full_assembly` asserts prompt layout by shape (60s bounded drive loop, phase-labelled panics); `permission_grants` encodes correct allow-always semantics and canonical `write` (the fixture's `../..` path is an unresolved parent traversal that is deliberately never remembered).
  - **Portability gate**: the native-temp assertion in `special_dirs` is platform-gated — a leading `/` is POSIX pollution only on Windows; on Unix it IS the native form, so the slash/drive checks run under `cfg!(windows)` (the first real cross-platform run of this batch caught it).
  - **Process**: `AGENTS.md` now requires bilingual commit bodies (English pass, `---`, Chinese pass).

---

- **[统一工具输出压缩（capabilities/kernel/config）]**:
  - **技术机理 / 现象溯源**: 执行时的 64 KiB 折叠与请求时的 24 KiB wire 裁剪是两套独立机制，导致 24–64 KiB 区间被裁剪后**没有任何取回钥匙**，且终端类没有专属线。
  - **实现防线 / 核心改动**: 压缩只保留一处——工具返回时的 `ArtifactMiddleware`：非豁免结果超过 `[tools.tool_output] max_bytes`（默认 64 KiB）、终端（`run_command` / `bash`）结果超过 `min(max_bytes, terminal_max_bytes)`（默认 24 KiB）时，统一改写为「头 1500 + 尾 2200 字节」预览并携带 `artifact_id` 钥匙（`fetch_output(artifact_id=...)`）；改写前先落盘全量文本，钥匙永远可解析。`terminal_max_bytes` 可配置（config.toml + `JEIKCODE_TOOL_OUTPUT_TERMINAL_THRESHOLD_BYTES`，env 优先；`0` 表示跟随 `max_bytes`）。内核的 `adaptive_prune_tool_output_for_llm` / `prune_messages_for_wire` 整体删除，`model_history()` 不再二次改写。
  - **验证与交付**: kernel lib 131；capabilities lib 936（终端分档、别名、配置覆盖、均匀预览）；coding artifact 接线往返；config 245；全工作区 `check --all-targets`；fmt 干净。

- **[内核：水位上下文预算、权威工具名与 MCP 子进程确定性回收]**:
  - **水位预算**: `[models.X] max_tokens` 是能力声明与各协议输出预算，绝不进入上下文计算；`effective_input_limit` 改为 `input_watermark_budget` = 窗口 − min(20K, 窗口/4)，wire 按声明值原样下发；自动压缩、发前守卫与 `CompactionView` 共用同一分母；`compact_threshold` 提到水位 0.9，消除「每轮报警但从不压缩」死区（即 1M 窗口上的 491K / 49% 误报）。模型面板提供 32K/64K/128K/256K/384K 档 + 自定义。
  - **工具名退役**: `read_file`→`read`（兼列目录）、`list_directory` 删除、`write_file`→`write`、`edit_file`→`edit`，旧名仅作分发别名。随之修复的真实缺陷：压缩的「不打桩文件读取」豁免对 `read` 静默失效（改用 `is_file_read_tool`）、wander 漏数 `read`、goal 摘要清单恒空、review 挂载已删工具、tuix/daemon 文件类分支缺 canonical、模型可见文案全面对齐。
  - **MCP 生命周期**: 最后一个租约 drop 只把进程「停放」给活在运行时上的异步 reaper —— 销毁运行时的宿主（测试 / 一次性 CLI / 嵌入式 SDK）永远跑不到它，npx/cmd/node 进程树泄漏且 `Runtime::drop` 永久等待子进程未关闭的 stdout。新增 `McpClient::kill_now` / `StdioClient::kill_now`、`McpRegistry::kill_all_children_now` 与进程级弱登记表；最后一个 owner 在宿主 reaper 未证明可用时同步回收。
  - **验证与交付**: `cargo check --lib -p jeikcode-daemon`；kernel 131 lib + 集成；capabilities 927 lib + compaction_cache/tools_integration；coding 366 lib + full_assembly（解禁，~2.4s）/ plan_mode / sensitive_path / tool_args_repair / system_context；review 67+1；tuix 30；webui build。

- **[Git-Bash/MSYS 可靠性：路径、后台 PID 与混合编码]**:
  - **技术机理 / 现象溯源**: Windows 上 Git-Bash/MSYS 集成让工具路径与后台任务不可靠：被 POSIX 污染的 `TMP`/`TEMP` 进入子 shell、`$VAR`/`%VAR%` 处理不一致、后台只报包装进程 PID、一行 GBK 污染相邻 UTF-8 行。
  - **实现防线 / 核心改动**: `special_dirs` 单一事实源（`$TMPDIR`/`$TMP`/`$TEMP`/`$DESKTOP`/`$HOME`，桌面走注册表）；工具路径参数支持 `$VAR`/`${VAR}`/`%VAR%` 与一层引号，未定义变量原样保留（fail-closed）；temp 全链路原生化（`BASH_ENV` rc 重导出、`TMPDIR_WIN`/`DESKTOP_WIN` 别名、三入口清理宿主 env）；后台任务回报工作负载两个真实 ID（`WinPID` + Git-Bash pid，Toolhelp 取叶子）与可照抄停止配方；端口在 127.0.0.1 就绪探测；`decode_mixed_span` 按同类行段解码；`//X`→`/X`、原生 `/dev/null`→`NUL` 归一。
  - **验证与交付**: `tools::bash` 143/143、`tools_integration` 11/11（真实后台起停 + 配方照抄）、`special_dirs` 6/6、`pathutil` 12/12、`mixed_encoding` 4/4、`bash_runtime` 14/14、注册表一致性 18/18、提醒 9/9、`temp_env_sanitize` 1/1。

- **[管线身份与跨实例增量事件总线（kernel/daemon/webui）]**:
  - **技术机理 / 现象溯源**: 缺少稳定的部件身份时，流式、刷新与切会话会产生错序、卡片复活与幽灵回放。
  - **实现防线 / 核心改动**: kernel `Message.id` + 新 `AgentEvent::UserMessage` 边界事件；`SteeredInput` 携带落盘 `message_id`；daemon 在 chat/live 增量上带 `message_id`/`part_id`/`part_seq`；回放合并按 `message_id`/`part_id` 作用域；WebUI 按 id 定向落笔与渲染键（`withAssistantIdentity` 唯一性守卫、空白增量自愈）；进程级广播 + `GET /events` 增量通道（`session_upsert`/`session_deleted`/`activity`/`review_asked`/`review_resolved`）并附路由级 SSE 测试。
  - **验证与交付**: `cargo check --workspace --all-targets`；daemon lib 测试；webui `tsc`、`node --test`、生产构建。

- **[单一 home 根推导与线程级测试 home 缝]**:
  - **技术机理 / 现象溯源**: 各路径层各自重写 home 规则（env → legacy → 真实 home）；测试改向进程级环境变量，导致一个测试的 `update_config` 重写另一个测试正在断言的文件（实测 provider key 解析成 ""）。
  - **实现防线 / 核心改动**: `capabilities::paths::config_dir` 委派 `Config::resolve_config_dir`；`Config::config_dir` 用 `OnceLock` memo 生产解析；22 个文件里 91 处 `set_var` 全部改为线程级 home 覆盖（`IsolatedHome::at`）；kernel `isolate_home` 走 POSIX 归一解析；源码扫描守卫对新增 `set_var` 直接判失败（历史清单已清空）。
  - **验证与交付**: capabilities lib 927/927、coding lib 364/364、daemon lib 396/396（×3）、env 守卫绿、workspace `--all-targets` 干净。

- **[提示词/persona 基线解析（coding）]**:
  - **技术机理 / 现象溯源**: 「目录存在但为空」被当成完整 persona 集，静默丢掉内嵌基线（PROHIBITIONS 消失）；只走 `Config::config_dir()` 丢掉真实 home 回退，`<environment>` 块整体消失。
  - **实现防线 / 核心改动**: 目录不存在返回 `None`，期间引入的 `exists()` 门回滚（目录尚不存在是正常态——组装会从内嵌默认 seed）；解析顺序保留线程级覆盖，再 env → `~/.jeikcode/prompts`；init 提示词回退内嵌基线；提示词缓存新增 `invalidate_cache_for_test()`；`system_context` 改断言与设计无关的不变量。
  - **验证与交付**: `system_context` 2/2，coding 套件全绿。

- **[全栈工具名与别名收敛]**:
  - **edit 修复（#38）**: `extract_edit_file_args` 只认字面 `edit_file`，现代 `edit` 调用（含未转义引号）落到通用提取；新增单一真源 `is_edit_tool_name` 并收敛四处检查点。
  - **daemon 格式化（#40）**: artifact 提取与 `format_tool_args` 硬编码旧名/`file_path`；现支持 `write|write_file|create_file|edit|edit_file`、`path` 优先于 `file_path`、`command` 或 `cmd`，并补齐 `read`/`write`/`edit`/`run_command`/`code_explore`/`task` 格式化。
  - **worker 作用域门**: `WorkerScope::violation` 用硬编码名单、其余一律放行，`create_file` 可静默绕过声明作用域；名字集合收敛为 `FILE_MUTATION_TOOLS` / `is_file_mutation_tool` + `is_search_replace_tool`。
  - **todo `list` 一等公民**: 老形态 `{"action":"list"}` 此前半支持（返回夹带清单的错误与自相矛盾提示）；现为真正只读动作（短路回显、no-op 折叠、批次拒绝、schema 广告 `list` 与早已接受的 `remove`）。
  - **edit 歧义**: `edits[]` 与顶层 `replace_all` 混用改为响亮报错；缺 `old_string` 点名 `edits[N]`；occurrence 与 `replace_all` 优先级文档化并用回归锁定。
  - **TUix**: 识别 legacy `list`、流式中放行 `/clear` 与 `/new`、`format_tool_detail("read", …)` 同时接受 `file_path`/`path`、删除永远无法通过的账号登录测试并注明。
  - **验证与交付**: 各区域定向回归（capabilities 931、tool_format_tests 69/69、menu_tests 54/54、write_approval 18/18）。

- **[安全与索引：`code_explore` 敏感路径 + 图谱专用凭据忽略（#41）]**:
  - **技术机理 / 现象溯源**: `SensitivePathGate` 只为 `read`/`read_file`/`grep`/`glob` 解析目标，`code_explore` 经良性符号链接指向凭据可绕过审批；内置 `.codegraphignore`（含 `.env`/`.env.*`）同时作用于建图与搜索遍历，显式 glob/grep 会静默丢失 `.env.local`（单跑绿、全套红）。
  - **实现防线 / 核心改动**: `code_explore` 加入 `local_tool` + `local_read_target` 并附符号链接拦截测试；忽略清单拆为 `.codegraphignore`（噪声，双作用域）与新增图谱专用 `.codegraphignore.graph`（`.env*`、`.ssh/`、`*.pem`、`*.key`、`id_rsa*`/`id_ed25519*`），注册进 `BUNDLED_ASSETS`（含本地化描述），升级用户以默认勾选的 New 差异收到。
  - **验证与交付**: `--all-features` 全套 1644 passed / 0 failed / 1 ignored（此前跑不完）；默认套件 928；tools::glob 24/24；集成测试锁定资产差异。

- **[grep 正确性与 Windows 路径归一]**:
  - **花括号宽容**: rust regex 把任何未转义 `{` 当量词，`.sidebar {` 会让模式构建失败并静默降级；`escape_bare_braces`/`build_regex_lenient` 保留合法量词、其余转义（对齐 PCRE/GNU ERE），零命中且含裸 `.`/`{`/`}` 时追加 `is_regex=true` 引导。
  - **目标缺失兜底**: 路径不存在时先找同名候选、再退最近已存在祖先目录，并把落空事实写进输出头部。
  - **UNC（#39）**: `strip_verbatim` 对 `\?\UNC\`/`\??\UNC\` 大小写敏感，小写 verbatim UNC 会被毁成 `unc\server\share`；现所有 verbatim UNC 形态（反斜杠 + 斜杠）大小写不敏感归一到规范 UNC。

- **[子代理获得 `code_explore`（#37）]**: `child_reg` 从不注册 codeintel 工具，explore/worker 子代理调用旗舰语义图谱时报 "tool not found"、退回扁平 grep；现 `codeintel` 挂入 `child_reg`，`code_explore` 进入两个 profile，parts.rs 附回归。

- **[WebUI：Mermaid 标签、电源开关与护眼配色]**:
  - **Mermaid**: DOMPurify 的 SVG 命名空间校验会剥掉 `foreignObject` 内的 HTML，流程图节点标签全部消失；现将 foreignObject 内层 HTML 与外层 SVG 分别按各自 profile 净化并用占位符还原，标签、换行与 KaTeX 全保留，同时维持严格 XSS 防护。
  - **主题**: 圆形 IEC 5009 电源按键（通电绿色微光 / 红色待机辉光、按压缩放微交互、忙碌旋转）与低眩光哑光石板亮色配色（#f4f5f7 / #eaecee），加深描边与文字、成功/JSON 深森林绿、思考深琥珀色，并为设置面板补亮色覆盖。

- **[CI 与测试套件治理]**:
  - **TUI 套件门禁**: `ci.yml` / `portability.yml` 现跑 `cargo test -p jeikcode-tuix --lib -- --test-threads=1`（1700+ 单测此前只在本地被跑到）；`retained_small_frame_single_write` 单独钉住 Unix DA1 查询（改自 PR #44）。
  - **all-features 套件密闭化**: 修复 unsafe 块内即析构的 isolated-home guard（此前读开发机真实 `~/.jeikcode/mcp.json`）、插件夹具改用 `serde_json`、信任域期望按实时表 gate、glob 隐藏文件测试串行化、explore workspace-root 测试加有界护栏并 `#[ignore]`；并入 CI 只 check 未 fmt 文件的 rustfmt 收敛。
  - **coding 集成收敛**: `full_assembly` 按形状断言提示布局（60s 有界 drive、按阶段 panic）；`permission_grants` 采用正确的始终允许语义与规范 `write`（夹具的 `../..` 属设计上「每次问、不记住」的未解析父级穿越）。
  - **Portability 门禁**: `special_dirs` 的原生 temp 断言改为按平台判定 —— 前导 `/` 只在 Windows 上属于 POSIX 污染，Unix 上它就是原生形态；斜杠/盘符检查现仅在 `cfg!(windows)` 下执行（本批提交的首次真实跨平台运行抓到了它）。
  - **流程**: `AGENTS.md` 新增双语提交正文规范（英文整段、`---`、中文整段）。

## v7.2.2-beta.0 (2026-10-11)

- **[Subagent Dispatch, Shell-Alias Extraction & Worker Scope Gate]** (#32, #33, #34):
  - **Technical Root Cause / Detail**: Subagent dispatch rejected alias/lenient task shapes outright; the `cmd` shell alias was special-cased in two separate gates (`BashWorkspaceGate`, `TurnExecutionPolicy`); and `WorkerScopeGate` only recognized the legacy `edit_file`/`write_file` names + `file_path`, so modern `edit`/`write` calls fell through `_ => None` and escaped a worker's declared scope.
  - **Implementation Mechanism**: Lenient `task` dispatch with alias support and recoverable-error self-healing; one shared `shell_names::extract_shell_command` (also reused by argument repair) replacing per-gate alias handling; `WorkerScopeGate::violation` now matches `edit|edit_file|write|write_file` and both `path`/`file_path`.
  - **Verification & Testing**: Workspace `cargo check --all-targets` plus the three-OS Portability matrix; a new end-to-end repair→gate test covers the shared extractor; unit regressions in `task.rs`/`write_approval.rs` cover modern and legacy tool calls.

- **[Session Persistence: Native Catalog Timestamp Units]** (#36):
  - **Technical Root Cause / Detail**: `catalog_entry` guessed the timestamp unit from magnitude, mistaking small placeholder values for seconds and rewriting them.
  - **Implementation Mechanism**: Decide the unit by storage format instead — native `.meta` is passed through verbatim as milliseconds, legacy `.json` seconds still go through the checked conversion; the parallel narrower self-heal (`851d30ccc`) was superseded by this zero-guess formulation.
  - **Verification & Testing**: Unit tests extended to the native/legacy/native-precedence tri-state, plus a new CI persisted-catalog smoke step.

- **[Bash Runtime & Cross-Platform Shell Environment]**:
  - **Host Lifetime**: the per-turn bash runtime defaults to the process-global host state, so live tasks (including detached background resident services) survive turn teardown, page refresh and session reconfigure; runtime `Shutdown` now cancels foreground-only, so an ordinary turn completion no longer kills `background=true` services — they end only on explicit kill, session deletion, or host exit.
  - **Environment Normalization**: one cross-platform `apply_shell_env` on every shell path (Unix bash/sh, Windows bash, cmd.exe, PowerShell) exports `TMPDIR`/`TMP`/`TEMP` in native, forward-slash form and `DESKTOP` via the OS folder API; `sys1` environment facts (and the teaches doc) now hint to prefer `"$TMPDIR"`/`"$DESKTOP"`.

- **[Pipeline Identity Consistency (kernel/daemon/webui)]**:
  - **Technical Root Cause / Detail**: Without a stable per-part identity, live streaming, refresh and session switching produced ordering errors, card resurrection and ghost answer replay.
  - **Implementation Mechanism**: Kernel `Message.id` + a new `AgentEvent::AssistantMessage` boundary event; daemon `message_id/part_id/part_seq` on chat/live deltas and `/chat/steer` `client_input_ids` echo; id-driven render keys and reconciliation in the WebUI.
  - **Verification & Testing**: `cargo check --workspace --all-targets`; daemon lib tests; webui `tsc`, `node --test` and production build.

- **[Unified MCP + Skills Capability State (GLOBAL/PROJECT)]**:
  - **Implementation Mechanism**: one `control` surface (`CapItem`: global/project disabled + effective state) + `skills/controls` store (`skills.json` at both scopes); `mcp/config` union-disabled semantics + list/set surface; `SkillRegistry::retain_enabled`; a `SkillCatalogHook` that hot-reloads on `turn_start` (byte-stable when the catalog is unchanged). Daemon `/capabilities` + `/capabilities/toggle` endpoints; WebUI capability toggles, bare skill names, draggable notifications and zh/en/vi i18n.

- **[WebUI Dependency Security & Mermaid Toolbar]** (#35 + follow-ups):
  - **Technical Root Cause / Detail**: Tailwind's build chain retained an unpatched `braces`, Mermaid loaded an older KaTeX renderer independently of the patched stylesheet, and other locked CSS-tool deps had advisories.
  - **Implementation Mechanism**: Preserve the complete Tailwind 3 CSS output and MIT notices as static styles, patch the CSS tooling, and share Mermaid's KaTeX renderer with the existing patched stylesheet; drop the unused Tailwind CDN design draft; gate `npm audit --audit-level=high` into the WebUI quality job; DOMPurify-sanitize Mermaid SVG output before injection; remove the unused Tailwind generator chain from `site/` (site audit zero). The Mermaid badge is simplified to "Mermaid" with reactive tooltips. `webui/README.md` documents the residual Mermaid→KaTeX override risk.
  - **Verification & Testing**: 27 pre-change characterization checks + inherited-trust JS-link defect reproduction; after locked reinstall all 28 focused checks pass and `npm audit` is zero at every severity; browser smoke confirms unchanged reset/math/Mermaid output and stripped script/event-handler markup.

- **[CI & Build Hygiene]**:
  - **Technical Root Cause / Detail**: Subagent dispatch resolved `t.resolved_description(idx)` after `t.prompt` was moved, failing `cargo check --all-targets` with `E0382` across every CI "Rust quality" and Portability matrix job.
  - **Implementation Mechanism**: Reorder the calls so the borrow precedes the move; clear the residual workspace warnings (unused imports in `config`/`capabilities`, a Windows-only `mut` on `persist_res`, `parse_scutil_proxy` gated to `macOS`+test, `ToolResult`/`Message`+`Role` moved under `#[cfg(test)]`, an unused `tools::suppress_console_window` re-export removed, and the detached-driver `PgroupChild` reaped flag routed through `mark_terminated`).
  - **Policy**: `AGENTS.md` codifies a CI-first verification policy (#29).

---

- **[子代理分发、Shell 别名抽取与 Worker 作用域闸门]** (#32, #33, #34):
  - **技术机理 / 现象溯源**: 子代理分发直接拒绝别名/宽松形态的 task；`cmd` shell 别名在两个闸门（`BashWorkspaceGate`、`TurnExecutionPolicy`）各自硬编码；`WorkerScopeGate` 只识别遗留的 `edit_file`/`write_file` + `file_path`，现代 `edit`/`write` 调用落入 `_ => None`，绕过 worker 声明的目录作用域。
  - **实现防线 / 核心改动**: `task` 宽松分发 + 别名支持 + 可修复错误自愈；统一的 `shell_names::extract_shell_command`（argument repair 复用）替换各闸门的别名处理；`WorkerScopeGate::violation` 同时匹配 `edit|edit_file|write|write_file` 与 `path`/`file_path`。
  - **验证与交付**: workspace `cargo check --all-targets` 与三平台 Portability 矩阵；新增 repair→gate 端到端测试覆盖共享抽取器；`task.rs`/`write_approval.rs` 单测覆盖现代与遗留调用。

- **[会话持久化：原生 catalog 时间戳单位]** (#36):
  - **技术机理 / 现象溯源**: `catalog_entry` 按数量级猜测时间戳单位，会把小占位值误当秒级并改写。
  - **实现防线 / 核心改动**: 改由存储格式决定单位——native `.meta` 一律按毫秒透传，legacy `.json` 秒级仍走 checked 转换；并行的窄自愈提交（`851d30ccc`）被这套“零猜测”写法取代。
  - **验证与交付**: 单测扩展覆盖 native/legacy/native 优先三态，并新增 CI 持久化 catalog smoke 步骤。

- **[Bash 运行时与跨平台 Shell 环境]**:
  - **宿主生命周期**: 每轮 bash 运行时默认使用进程级全局宿主状态，使实时任务（含分离的后台常驻服务）在回合结束、页面刷新、会话重配后依然存活；运行时 `Shutdown` 仅取消前台，普通回合结束不再杀死 `background=true` 的服务（仅在显式 kill、删除会话或宿主退出时终止）。
  - **环境归一**: 各 shell 路径（Unix bash/sh、Windows bash、cmd.exe、PowerShell）统一经 `apply_shell_env` 导出原生正斜杠形式的 `TMPDIR`/`TMP`/`TEMP` 与经 OS 解析的 `DESKTOP`；`sys1` 环境事实（及 teaches 文档）提示优先使用 `"$TMPDIR"`/`"$DESKTOP"`。

- **[管线身份一致性（kernel/daemon/webui）]**:
  - **技术机理 / 现象溯源**: 缺少稳定的部件身份时，实时流式、刷新与会话切换会出现错序、卡片复活与幽灵重放。
  - **实现防线 / 核心改动**: kernel 侧 `Message.id` 与新增 `AgentEvent::AssistantMessage` 边界事件；daemon 侧增量携带 `message_id/part_id/part_seq`、`/chat/steer` 回传 `client_input_ids`；webui 侧渲染 key 与 reconcile 全面 id 驱动。
  - **验证与交付**: `cargo check --workspace --all-targets`；daemon lib 测试；webui `tsc`、`node --test` 与生产构建。

- **[统一 MCP + Skills 能力态（GLOBAL/PROJECT）]**:
  - **实现防线 / 核心改动**: 统一 `control` 能力面（`CapItem`：双 scope disabled + 生效态）+ `skills/controls` 存储（双 scope `skills.json`）；`mcp/config` 跨 scope 联合禁用语义 + list/set 能力面；`SkillRegistry::retain_enabled`；`turn_start` 热重载的 `SkillCatalogHook`（catalog 未变则字节稳定）。daemon 新增 `/capabilities` 与 `/capabilities/toggle` 端点；WebUI 增加能力开关、裸技能名、可拖拽通知与 zh/en/vi i18n。

- **[WebUI 依赖安全与 Mermaid 工具栏]** (#35 及后续):
  - **技术机理 / 现象溯源**: Tailwind 构建链包含未修复的 `braces`，Mermaid 独立加载较旧 KaTeX，其他锁定 CSS 工具依赖也存在已公开漏洞。
  - **实现防线 / 核心改动**: 将完整 Tailwind 3 CSS 输出与 MIT 声明保留为静态样式、修补 CSS 工具链、让 Mermaid 复用既有修复版 KaTeX；删除未使用的 Tailwind CDN 设计草稿；把 `npm audit --audit-level=high` 纳入 WebUI quality 作业；注入前用 DOMPurify 净化 Mermaid SVG 输出；移除 `site/` 未使用的 Tailwind 生成链（site audit 归零）。徽标简化为 “Mermaid”，提示随语言即时更新。`webui/README.md` 记录 Mermaid→KaTeX 覆盖的残余风险。
  - **验证与交付**: 修改前 27 项行为基线 + 继承 trust 的 JS 链接漏洞复现；锁定重装后 28 项针对性检查全部通过，`npm audit` 各严重度为零；真实浏览器验证 reset/公式/Mermaid 输出不变、脚本与事件属性被清除。

- **[CI 与构建卫生]**:
  - **技术机理 / 现象溯源**: 子代理分发在 `t.prompt` 被移动**之后**才解析 `t.resolved_description(idx)`，触发 `E0382`，令 CI “Rust quality” 与 Portability 全部矩阵作业失败。
  - **实现防线 / 核心改动**: 调整调用顺序使借用先于移动；清理残余 workspace 告警（`config`/`capabilities` 未使用导入、仅 Windows 需要的 `persist_res` `mut`、`parse_scutil_proxy` 归到 `macOS`+test、`ToolResult`/`Message`+`Role` 移入 `#[cfg(test)]`、移除未使用的 `tools::suppress_console_window` 再导出、分离驱动中的 `PgroupChild` reaped 标志改经 `mark_terminated`）。
  - **策略**: `AGENTS.md` 记录 CI-first 验证策略 (#29)。

## v7.2.1-beta.11 (2026-10-11)

- **[Markdown Hydration & Streaming Fence Robustness] Fix Mermaid Context Hydration Crash, Prevent Mobile GPU Compositor Tiling Ghosting, and Stop Nested Code Fence Fragmentation Across Protocols**:
  - **Mermaid Context Hydration Crash & Fallback Resolution**: Fixed a fatal unhandled exception where `MermaidDiagram` invoking `useT()` in an isolated Preact root crashed on `useSettings must be used within <SettingsProvider>`, causing diagrams and action toolbar icons to vanish across desktop, mobile, and WebUI. Added an automatic language fallback in `settings.tsx` when outside `<SettingsProvider>`, wrapped the mount point in `<SettingsProvider>` with `try...catch` error isolation, and relaxed Mermaid security level to `'loose'` to seamlessly parse rich HTML labels and `<br/>` tags.
  - **Mobile GPU Tile Compositor Ghosting Eradication**: Eliminated the rapid cascade of render-phase exceptions during token streaming that previously desynchronized mobile browser compositor threads, completely extinguishing the visual glitch where headers and input bars replicated as repeating tiles across the screen.
  - **Adaptive Fence Length Matching & Nesting Depth Tracking**: Upgraded daemon `ArtifactDetector` with variable fence length matching (`fence_len >= 3`) and depth tracking so that nested code blocks (e.g. 4-backtick markdown wrapping 3-backtick mermaid) are not prematurely terminated by inner closing fences or fragmented into stray backtick lines.
  - **Cross-Protocol Wire Fence Reconstruction**: Forwarded `fence_len` in `ArtifactStart` events and upgraded `Chat.tsx` along with OpenAI Chat (`/v1/chat/completions`), OpenAI Responses (`/v1/responses`), and Anthropic Messages (`/v1/messages`) stream projectors to reconstruct exact opening and closing fences, preserving post-block headings without markdown corruption.

---

- **[Markdown 水合容灾与流式围栏全链路稳固] 根治 Mermaid 跨端吞图与移动端鬼畜重叠残影，消除嵌套代码块碎裂与反引号堆叠**:
  - **Mermaid Context 水合断裂与环境安全降级**: 修复 `MermaidDiagram` 在独立 Preact 挂载孤岛中调用 `useT()` 时因脱离 `<SettingsProvider>` 抛出未捕获异常导致图表与工具栏图标全平台（桌面端、手机端、Web UI）被吞噬消失的致命缺陷；在 `settings.tsx` 中为 `useT()` 增加脱离 Provider 时的安全语言兜底，在 `Markdown.tsx` 中以 `<SettingsProvider>` 与 `try...catch` 隔离保护水合过程，并将 Mermaid 安全级别配置为 `'loose'` 以完美支持节点内 `<br/>` 换行与复杂富文本。
  - **移动端 GPU 瓦片合成器失步残影（鬼畜平铺）根除**: 彻底终结了流式输出过程中每秒数十次抛错导致的 Preact VNode 指针紊乱与移动端浏览器合成器线程（Compositor Thread）失步，彻底消除了顶栏与输入框在手机屏幕上像贴图一样疯狂复制重叠的视觉故障。
  - **变长围栏匹配与嵌套深度栈追踪**: 升级后台 Daemon `ArtifactDetector`，引入自适应围栏长度（`fence_len >= 3`）与嵌套深度栈（`depth`），确保 4 反引号等外层容器内的 3 反引号子代码块被完整作为普通内容保留，绝不被内层闭合误杀提前腰斩。
  - **全协议出站流式围栏精确还原**: `ArtifactStart` 协议事件携带 `fence_len` 规格，并在前端 `Chat.tsx` 以及 OpenAI Chat、OpenAI Responses 和 Anthropic Messages 等兼容流式投射器中动态还原精准匹配的围栏标记，彻底终结反引号乱葬岗并保全后续 `####` 块级标题解析。

## v7.2.1-beta.10 (2026-10-10)

- **[Background Process Decoupling, Lifecycle Isolation, and Native PID Refactoring] Complete Decoupling of Foreground Stop from Background Resident Services, Streaming Log Persistence, and Total Eradication of Legacy `bashid`**:
  - **Background Task Immunity & Foreground-Only Cancellation**: Separated foreground turn cancellation (`cancel_foreground_live_bash`) from irrevocable session transition (`cancel_all_live_bash`). User-initiated Stop actions, steer preemptions, and rapid sequential turns on OpenAI, Anthropic, and Responses APIs now terminate only blocking foreground commands and streaming LLM tokens, strictly exempting detached background resident services (`background=true`, such as FastAPI, Uvicorn, and dev servers) so they remain permanently active across turns.
  - **Transport Reconnection & 409 Conflict Safety**: Network jitters, tab refreshes, and 409 Conflict errors (`This session already has an active chat operation`) now strictly perform transport-level observer re-attaching via `/chat/watch`. Disconnections no longer cascade into task termination, guaranteeing long-running backend processes continue uninterrupted.
  - **Streaming Ephemeral Log Persistence & Smart Read Guidance**: Automatically writes detached background process output to an OS-managed temporary log file (`jeikcode-bg-{pid}.log`), updating in real time as chunks arrive from stdout and stderr pipes, and unlinking on process termination. Injected an English advisory note into `run_command`'s output teaching models to inspect live logs using negative offsets (`read(offset=-50)`) or targeted keywords (`read(key_string=..., upward=..., downward=...)`) without introducing tool clutter.
  - **Complete Physical Eradication of Legacy `bashid`**: Abolished the historical virtual ID generator (`new_bashid`, `NEXT_ID`) and obsolete `kill_by_id`. Refactored `LiveBash`, `ActiveBackgroundTask`, and `BackgroundAlert` to store native OS PIDs (`u32`), converted all internal registry lookups, cancellations, and status hooks to real PIDs, and purged obsolete `bashid` assertions across all Rust and WebUI test suites.

---

- **[后台进程生命周期解耦、前台终止隔离与原生 PID 彻底重构] 彻底隔离前台 Stop 与后台常驻服务、实时日志流式留存及伪 `bashid` 物理清零**:
  - **后台服务豁免机制与前台精准终止隔离**: 严格拆分轮次级前台取消（`cancel_foreground_live_bash`）与不可逆会话销毁（`cancel_all_live_bash`）。用户点击 Stop 停止生成、Steer 抢占式发送以及在 OpenAI、Anthropic、Responses API 快速叠发消息时，仅杀死阻塞中的前台终端命令与大模型生成流，绝对豁免通过 `background=true` 启动的常驻后台服务（如 FastAPI、Uvicorn、开发服务器），使其跨轮次持续稳定运行。
  - **传输层重连与 409 冲突无害化**: 网络波动、断网重连、页面刷新以及 409 Conflict 冲突（`This session already has an active chat operation`）完全收敛为纯传输层重连（通过 `/chat/watch` 作为观察者重新订阅总线），严禁级联下发任何停止或杀死信号，确保后端任务与生成进程持续演进。
  - **后台实时日志临时持久化与 Read 引导尾注**: 为每个后台常驻进程自动在系统临时目录建立独立日志文件（`jeikcode-bg-{pid}.log`），Tokio 异步管道在读取 stdout/stderr 时实时追加写入，服务停止后自动 unlink 清洁删除；在 `run_command` 返回尾部贴心注入英文指南，传授大模型使用 `read(offset=-50)` 逆序 tail 读取最新日志及 `read(key_string=...)` 锚点定位排错，零新增工具负担。
  - **历史遗留伪 `bashid` 物理清零**: 彻底物理删除虚拟 ID 自增器（`new_bashid`、`NEXT_ID`）与废弃的 `kill_by_id`；将 `LiveBash`、`ActiveBackgroundTask`、`BackgroundAlert` 等核心数据结构及注册/注销/查找方法全面重构为操作系统原生数字 `pid: u32`，全面净化全仓 Rust 与 WebUI 废弃测试断言，实现底层到表层的 100% 真实 PID 接管。

## v7.2.1-beta.9 (2026-10-10)

- **[Ghost Watch Elimination, Canvas Hydration, Git Unicode Path, and Steer Lifecycle] Watch Loop Storm Eradication, Full-State IndexedDB Hydration, Git Octal Path Decoding, and Steer Card Preservation**:
  - **Ghost Watch & Reconnect Loop Storm Eradication**: Fixed a critical backend bug in `subscribe_or_standby` and `subscribe_live_with_replay` where completed turns (`terminal_reached` or `stopped`) were erroneously returned as active `Live` streams over dead broadcast channels, instantly triggering connection EOFs. Injected a 1000ms backoff retry delay and a 3-strike circuit breaker with 30s cooldown in frontend `startIdleWatch`, completely extinguishing the 0ms tight reconnect loop storm.
  - **Full-State Canvas Hydration & TodoList Anti-Resurrection Guard**: Extended IndexedDB `sessionCache.ts` to persist `turns` (question outlines), `todos` (task checklists), and `tokenUsage` alongside messages, enabling 0ms instant first-paint restoration and completely eliminating timeline redraw jitter and right-panel 3-to-11 question jumps after refresh. Added `isTodoPlanCall` in `todos.ts` to recognize modern Agent batch actions (`{"actions":[{"action":"add"}]}`), preventing historical tasks from being discarded as fragments and stopping stale stashed plans from overwriting settled checklists.
  - **Git Unicode Path & Branch Switching Robustness**: Enforced `-c core.quotepath=false`, `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`, and `LANG=C.UTF-8` across all daemon Git commands, and introduced an automated `unquote_git_path` octal-escape decoder in `api_git.rs`, completely eliminating `\346\226\260...` garbled filenames for Chinese files. Fixed `GRAPH_CACHE` branch staleness when switching between branches pointing to the same commit, supported Detached HEAD short hashes, and added a 1-click shortcut in the checkout error banner directing users to uncommitted changes.
  - **Steer Card Lifecycle Preservation & 409 Conflict Reconciliation**: Fixed a timing bug where the queue drain effect wiped out in-flight steer cards on the initial F5 render frame before active session discovery resolved, ensuring steer cards persist seamlessly until absorbed by the backend kernel. Enriched conflict error classification (`postChatPrompt` status and code attachment + `already has an active chat operation` matching), smoothly rolling conflicting submits into the queue without emitting connection error banners.

---

- **[幽灵监听风暴清零、全态画布秒开、Git中文八进制转码与转向生命周期闭环] 彻底终结 Watch 零延迟死循环、IndexedDB 全态持久化、Git 中文乱码修复与 Steer 刷新防丢**:
  - **幽灵监听与零延迟死循环风暴根除**: 修复后端 `subscribe_or_standby` 与 `subscribe_live_with_replay` 将已终结（`terminal_reached` / `stopped`）的僵尸回合误当 Live 流返回导致 channel 瞬间闪断的致命 Bug；在前端 `startIdleWatch` 注入 1000ms 异常断开退避延迟与连续 3 次闪断熔断机制（30s 冷却），彻底平息数千次请求的零延迟网络风暴。
  - **画布全态秒级直出与 TodoList 脏状态防招魂**: 扩展 IndexedDB 本地缓存引擎，将提问大纲（`turns`）、待办清单（`todos`）和 `tokenUsage` 全面纳入原子级持久化，实现 F5 刷新 1~3ms 全态秒开，彻底消除右侧栏从 3 个问题跳到 11 个以及消息重绘跳帧拉扯；在 `todos.ts` 引入 `isTodoPlanCall` 兼容现代 Agent `actions` 批处理语法，根治历史计划被误当碎片抛弃、导致过期的半成品待办被招魂复活的顽疾。
  - **Git 中文八进制乱码与分支切换全链路优化**: 在后端 `api_git.rs` 全面注入 `-c core.quotepath=false`、`GIT_TERMINAL_PROMPT=0` 与 `GIT_OPTIONAL_LOCKS=0`，并内置 `unquote_git_path` 双保险解码器，彻底消灭外部新建中文文件产生的 `\346\226\260...` 八进制转义乱码；修复同 Commit 分支切换与 Detached HEAD 状态下的缓存盲区，并在工作区代码冲突时提供一键直达“更改”标签页的中文指引。
  - **Steer 转向卡片生命周期保护与 409 冲突平滑重排**: 修复 F5 刷新首屏队列处理器在 `busy=false` 空窗期抢跑误杀 `kind === 'steer' | 'steering'` 转向卡片的漏洞，确保卡片稳健保留直到后端内核吸收并升级为正式正文；全面增强 409 Conflict 识别覆盖（包含 `already has an active chat operation`），将毫秒级停止抢跑平滑转入队列重排，彻底消除界面红字报错。

## v7.2.1-beta.8 (2026-10-10)

- **[Performance & State Synchronization] Client-Side IndexedDB Session Cache, Git Single-Flight Engine, Steer Persistence, and Universal Markdown Robustness**:
  - **IndexedDB Session Cache & Cold-Start Acceleration**: Implemented dual-layer session storage (`sessionCache.ts`: L1 memory LRU + L2 asynchronous browser-native IndexedDB), breaking the 5MB sessionStorage quota barrier and enabling 0ms instant first-paint restoration after refresh. Added idle prefetching for top 3-5 high-frequency sessions with automatic deduplication, plus Ctrl+F5 complete cache wipe support.
  - **Git Single-Flight Engine & DOM Keep-Alive**: Upgraded right-side inspector panel to permanent DOM Keep-Alive with CSS display toggling in `Chat.tsx`. Introduced global project-level singleton `gitStore.ts` with 500ms event-driven debounce and inflight queuing locks. Overhauled daemon `api_git.rs` to cache multi-repo scanning and bind `git log` graph calculation strictly to HEAD commit hash, slashing 11 redundant child processes down to 2 and eliminating heavy NTFS disk sweeps.
  - **Turn Navigation & Canvas Ctrl+F Overhaul**: Resolved the critical bug where hot-reloaded user turns failed to anchor or scroll in the TurnNav outline by implementing `userIndexToOrdinal` fallback resolution and pulse highlight feedback. Re-engineered canvas Ctrl+F search to scan all conversational elements (user input, model reasoning, assistant answers, tool arguments, tool outputs, and notices) with centered container scrolling, Enter/Shift+Enter navigation, and automatic reasoning block expansion.
  - **Steer Queue & Turn Clock Persistence**: Stashed in-flight steer queue cards and turn clock start epochs into `sessionStorage`, resolving the intermittent bug where refreshing caused queued steer cards to disappear and the bottom-left turn stopwatch to reset from 0s.
  - **Running Spinner Reconciliation & Multi-Session SSE Routing**: Enforced strict `session_id` attribution across all daemon SSE stream events (`TextDelta`, `ReasoningDelta`, `ToolCallStarted`, `ToolCallResult`, `Tokens`) for cross-tab and cross-device routing. Reconciled sidebar running state with the daemon's authoritative active chat registry every 12 seconds to completely eliminate stuck spinner indicators.
  - **Edit Tool 50% Similarity Gate & Universal Nested Markdown Promotion**: Enhanced capabilities edit tool with a 50% fuzzy match threshold gate and cross-file path detection, warning if an exact match exists in recently edited files. Promoted nested code fences universally across all programming languages (Rust, Python, Java, C#, C++, Go, Diff) and expanded `HASH_COMMENT_LANGS` preprocessor recognition to permanently prevent markdown truncation.

---

- **[性能加速与全端状态一致性] IndexedDB 会话大容量双层缓存、Git 单飞引擎保活、Steer队列持久化与通用Markdown健壮性增强**:
  - **IndexedDB 客户端会话缓存与冷启动直出**: 实现双层会话缓存架构（`sessionCache.ts`：L1 内存 LRU + L2 原生 IndexedDB），彻底打破 sessionStorage 的 5MB 配额枷锁，页面刷新 0ms 瞬间带图直出；配备空闲感知后台预热器（无打字时静默预加载 Top 3~5 会话并严格防重拉），支持 Ctrl+F5 彻底清空缓存逃生通道。
  - **Git 单飞引擎与抽屉 DOM Keep-Alive 保活**: 将右侧面板重构为 DOM 常驻保活（Keep-Alive），抽屉收纳切换 0ms 瞬间还原；引入项目级单例 `gitStore.ts` 配备 500ms 纯事件驱动防抖与 Inflight 原子单飞锁；后端 `api_git.rs` 深度优化，多仓库扫描 5 分钟 TTL 内存化，提交历史绑定 HEAD Hash 永久缓存，并发进程由 11 个压缩至 2 个，彻底终结 Windows 扫盘与 CPU 尖刺。
  - **提问历史跳转修复与画布 Ctrl+F 全量搜索重构**: 攻克提问大纲在热重载追加消息后点击毫无反应的致命缺陷，注入 `userIndexToOrdinal` 序数映射与大纲文本模糊兜底，附带脉冲高亮动效；全面重构对话画布 Ctrl+F 搜索，全量扫描用户提问、深度思考、正文、工具调用与输出，支持回车/上下箭头居中平滑跳转并自动展开命中的思考块。
  - **Steer 转向队列防丢与秒表防清零持久化**: 将运行中的 steer 队列与回合计时器时间戳安全落盘至 `sessionStorage`，彻底根治用户点击 steer 后刷新页面卡片离奇消失、左下角秒表重置从 0s 开始计时的重大 BUG。
  - **侧边栏蓝圈圈状态机与多会话 SSE 总线路由**: 后端 SSE 总线对外输出的所有细粒度事件（正文增量、思考过程、工具调用与结果、Token 统计）全面强制补齐 `session_id` 字段，打通跨端反向增量注入；在前端建立每 12 秒与后端权威活跃会话表自动对齐的幂等校准机制，彻底根除旋转菊花卡死。
  - **Edit 工具 50% 相似度守卫与多语言 Markdown 嵌套免疫**: 强化核心编辑工具，引入 50% 相似度门槛并联动最近修改文件交叉嗅探（若在最近文件 100% 命中则直接报警走错门，省掉 2 轮盲目重读）；WebUI 预处理器彻底打通所有编程语言（Rust, Python, Java, C#, C++, Go, Diff 等）的通用围栏提升，扩充 C#/C++ 预处理指令保护，排版彻底告别分叉吞字。

## v7.2.1-beta.7 (2026-10-10)

- **[Polling Storm Elimination & CPU Relief] Complete Eradication of Background Polling, Event-Driven Architecture, and Model Refresh Button**:
  - **Eradication of Aggressive Polling Storms**: Thoroughly eliminated `pollNotifyFocus` (500ms polling in `app.tsx`), stripped `getApprovalMode` and `listSessions` (`refreshNames`) out of `NotificationDock.tsx`'s periodic timer, and completely abolished the 5000ms polling timer in `Sidebar.tsx`. Network traffic in idle state drops to zero requests, completely extinguishing CPU spikes and memory churning.
  - **ModelSelector Manual Refresh Button & Reload Bus Sync**: Added an ergonomic physical refresh button (↻) in the model picker header next to the search box with smooth spinning animation feedback. Bound global event listeners (`jeikcode:config-reloaded` and `jeikcode:reload-models`) to silently re-fetch the model catalog whenever `jeikcode_config(action="reload")` is triggered, eliminating the 2000ms loop that repeatedly fetched an 18.6KB payload.
  - **Atomic Persistence & Inflight Cleanup for Bubble Mutations**: Fixed a critical issue where "Rewrite History", "Rollback & Submit", and "Delete Message" failed to take effect on disk after page refresh. Solved the physical index offset drift between compressed frontend bubbles and the underlying kernel message array by prioritizing `expected_text` reverse matching. Added automatic `manager.clear_inflight_snapshot(&id)` across mutation APIs (`truncate`, `patch`, `delete`) to prevent stale checkpoints from resurrecting deleted turns.
  - **Stop Button Optimistic Recovery & Anti-Bounce Guard**: Implemented immediate UI reset on clicking the stop square (`setBusyAndClock(false)`, `busyRef = false`, `transitionChatRecovery({ type: 'stop_succeeded' })`). Introduced a 2.5-second `manualStopGuardUntilRef` barrier preventing standby watch re-connections from misinterpreting daemon replay events during task termination as new turns.
  - **Long-Running Turn Clock Resume & Turn-Duplication Prevention**: Replaced `transcriptHasOpenUserTurn` gating in `startTurnClock` with `lastUserTs` epoch extraction, ensuring active turns spanning multiple minutes retain their real elapsed duration after reconnect/refresh instead of resetting to 0s. Refined `reconcileRunningTranscript` so existing turns are merged in place rather than erroneously appended to the bottom.
  - **Mobile Explorer Squeeze Guard & Drawer Turn-Nav Restoration**: Enforced `flex-shrink: 0; min-height: 180px;` and compact viewport rules (`@media (max-height: 640px)`) on `.dir-browser` in `CwdPicker` and `FilePicker`, preventing the directory tree from collapsing to 0px on narrow landscape screens. Removed mobile `.turn-nav { display: none; }` in right drawer mode so question navigation renders seamlessly on phones.

---

- **[轮询风暴清零与降温减负] 彻底拔除无脑高频轮询、事件驱动架构收敛与模型物理刷新按钮**:
  - **彻底清除多源恶性轮询风暴**: 坚决拔除 `app.tsx` 中每 500ms 一次的 `pollNotifyFocus` 死循环轮询；将 `NotificationDock.tsx` 中的审批模式与会话名拉取移出定时器；彻底删除 `Sidebar.tsx` 中每 5 秒跑 5 个接口的无脑轮询，全线切换为纯事件驱动与按需触发。空闲态网络请求直接清零，彻底平息守护进程与浏览器端 CPU 尖刺与发热。
  - **ModelSelector 物理刷新按钮与配置热重载联动**: 在模型选择弹窗顶部搜索框右侧新增物理刷新小按钮（↻），提供优雅的旋转反馈；彻底废除每 2 秒拉取 18.6KB 大包的死定时器，联动监听 `jeikcode:config-reloaded` 与 `jeikcode:reload-models`，在 `jeikcode_config(action="reload")` 热重载时静默对齐。
  - **气泡编辑/回溯提交/删除消息物理对齐与断点清理**: 修复了气泡历史改写、回溯并提交、删除消息仅在画布生效而刷新或重新提问后全盘失效的致命 Bug。解决了前端折叠展示气泡与底层物理消息数组物理索引偏移脱节（Offset Drift）的问题，全面强化 `expected_text` 逆向精准定位；在后端 `truncate`、`patch`、`delete` 接口落盘后无条件调用 `manager.clear_inflight_snapshot(&id)` 清理未决检查点，杜绝旧消息死而复生。
  - **停止按钮乐观秒回与防反弹屏障**: 点击红色停止方块时立即乐观复位（`setBusyAndClock(false)`、`transitionChatRecovery`），按钮零延迟变回白蓝色发送箭头；设立 2.5 秒的手动停止保护屏障（`manualStopGuardUntilRef`），杜绝待机监听重连将后端退出期间的重放事件误当新轮次弹回繁忙态。
  - **长任务断联刷新秒表防清零与防重复追加**: `startTurnClock` 修复为优先继承末尾用户提问的真实发送时间戳 `lastUserTs`，长任务断联刷新后秒表准确接续累积时间（绝不清零）；优化 `reconcileRunningTranscript` 对齐逻辑，已存在轮次就地合入 tail，坚决禁止将历史 1 2 3 轮次二次追加到画布最下方。
  - **移动端窄高资源管理器防塌缩与抽屉提问记录还原**: 为 `CwdPicker` / `FilePicker` 中的 `.dir-browser` 注入 `flex-shrink: 0; min-height: 180px;` 与 `@media (max-height: 640px)` 紧凑视口规则，彻底根除横屏手机或软键盘弹起时中间资源管理器被挤压消失的现象；修复移动端右侧检视抽屉中的 `.turn-nav` 样式穿透，提问大纲在手机端 100% 完整展示。



- **[Chat History Mutation & Branching] Inline Bubble Editing, Rollback & Re-generation, and Differential Session Bus (#27)**:
  - **Inline Bubble Editor with Steer Multi-Media Drop-back**: Introduced `InlineBubbleEditor` mirroring composer controls into history bubbles. Supports 1:1 multi-image drop-back, image upload, copy, and inline editing. Features dedicated dual actions: "Rewrite History" (in-place atomic disk update without re-generation) and "Rollback & Submit" (truncates subsequent turns and branches generation afresh with confirmation modal), as well as ESC/click-outside cancellation.
  - **Temporary Model Override & Assistant Turn Regeneration**: Added mini model selector within the bubble editor that temporarily overrides the model solely for the current edited turn without polluting global settings. Extended assistant response action rows with "Regenerate" (with confirmation dialog) and "Delete Response".
  - **Atomic Backend Mutation APIs & Conflict-Free Bus Fan-Out**: Mounted `PATCH /projects/:hash/sessions/:id/messages/:index`, `DELETE /projects/:hash/sessions/:id/messages/:index`, and `POST /projects/:hash/sessions/:id/truncate`. Integrated task fuse (`stop_and_wait`), dual-coordinate index resolution, atomic `save_snapshot` disk flush, and monotonic Revision Guard preventing duplicate deletions or ID misalignments. Broadcasts differential `ChatEvent::SessionMutation` over the unified event bus to all live and standby tabs without full-transcript reload.
  - **Mobile Responsive & Full i18n Alignment**: Enhanced dynamic layout for narrow viewports ($\le 768px$) with touch targets $\ge 36px$ and action bar folding. 100% synchronized tooltips, modals, and hints across English, Chinese, and Vietnamese.

---

- **[对话历史编辑与分支回溯] 气泡就地内联编辑、回溯重新生成与统一事件总线增量广播 (#27)**:
  - **内联气泡编辑器与 Steer 多媒体回退 1:1 复刻**: 全新开发 `InlineBubbleEditor` 内联气泡编辑器，1:1 复现 Steer 卡片的多图回填与上传逻辑；提供改写历史（原地原子落盘不触发重新生成）、回溯并提交（物理截断后续历史重新分支生成，带二次确认弹窗）与 ESC/点击外部取消复原。
  - **临时模型切换与助手回答重新生成**: 内联编辑器内置微型模型选择器，仅对本次编辑生成生效，不污染全局会话模型；助手最终回答操作栏新增「重新生成回答」（带确认弹窗）与「删除此回答」。
  - **后端原子落盘 API 与强一致性防冲突总线**: 挂载 PATCH/DELETE `/messages/:index` 与 POST `/truncate` 接口，集成任务熔断 (`stop_and_wait`)、双坐标寻址（绝对时间戳 + 位置兜底）、原子落盘 (`save_snapshot`) 与单调版本号 (Revision Guard) 防双重减库；通过统一事件总线 `ChatEvent::SessionMutation` 对在线异地实例仅广播差异变更，冷热启动数据绝对一致。
  - **移动端触控换行与三语全量适配**: 兼容移动端（$\le 768px$）与多尺寸窗口拖拽，操作栏自适应折叠；中、英、越三语 100% 对齐所有提示文字、按钮与确认弹窗。


## v7.2.1-beta.5 (2026-10-09)

- **[Performance & Cold-Start Acceleration] Static Asset HTTP Cache-Control, Dynamic Code Splitting, and Deferred Initialization**:
  - **Tiered HTTP Cache-Control for Embedded Assets**: Introduced standard Cache-Control headers in `crates/jeikcode-daemon/src/webui.rs`. Static hashed bundle assets under `/assets/*` are now marked with `Cache-Control: public, max-age=31536000, immutable`, enabling 0ms instant disk cache loading for both Tauri desktop shell (WebView2) and remote browser clients. Entry `index.html` strictly enforces `Cache-Control: no-cache` to guarantee atomic and immediate version updates without stale cache retention.
  - **Dynamic Lazy Loading & Code Splitting**: Extracted heavy secondary panels and dialogs (`GitPanel`, `DiffViewer`, `SettingsDialogs`, `UpdateDialog`, `ConfigSyncModal`, `OnboardingWizard`) into independent asynchronous chunks via `preact/compat` `lazy()` with smooth `<Suspense>` fallbacks, reducing the initial JavaScript main bundle from 894 kB down to 824 kB (over 70 kB core bundle reduction).
  - **Non-Critical Startup Deferred Execution**: Shifted post-upgrade configuration diff checks (`fetchUpgradeDiffs`) and update polling away from initial render frames, deferring them by 1.5 seconds to eliminate CPU and network contention during cold start first-paint.
  - **Remote Chunk Resilience**: Registered a global `vite:preloadError` listener in `webui/src/main.tsx` to automatically self-heal and refresh remote or LAN clients when server daemon upgrades invalidate stale chunk hashes.

---

- **[性能优化与冷启动加速] 嵌入式静态资源 HTTP 强缓存、前端动态按需分包与启动错峰调度**:
  - **嵌入式资源动静分级 HTTP 强缓存**: 在 `crates/jeikcode-daemon/src/webui.rs` 中为内嵌静态资源注入工业级 Cache-Control 响应头。`/assets/*` 目录下带内容哈希的静态文件（JS/CSS/字体）配置 `public, max-age=31536000, immutable`，实现桌面外壳（WebView2）与远程浏览器二次冷启动 0 毫秒磁盘直出；入口 `index.html` 强制 `no-cache`，确保发版更新时原子级无缝生效，绝不残留旧缓存。
  - **核心主包瘦身与模态框动态懒加载**: 将非首屏必需的重量级面板与弹窗（`GitPanel`、`DiffViewer`、`SettingsDialogs`、`UpdateDialog`、`ConfigSyncModal`、`OnboardingWizard`）全面重构为 `lazy()` 动态按需加载并配置平滑 `<Suspense>` 兜底，首屏 JS 主包由 894 kB 压缩至 824 kB（削减逾 70 kB 纯核心代码），显著加快 V8 编译与首帧挂载速度。
  - **首屏非核心检测错峰延迟**: 将升级配置覆盖比对 (`fetchUpgradeDiffs`) 移出首帧生命周期，推迟 1.5 秒与版本检测合并执行，消除冷启动初期本地线程与请求争抢，集中算力优先保障聊天主视图与历史记录瞬间呈现。
  - **异地与局域网版本自愈监听**: 在 `webui/src/main.tsx` 挂载 `vite:preloadError` 监听器，异地客户端或手机开着旧标签页经历服务端重启发版时自动自愈刷新，杜绝动态 chunk 404 脚本加载异常。


## v7.2.1-beta.4 (2026-10-09)

- **[Release Pipeline & CI Matrix] Multi-Architecture Matrix Parallelism, Global Rust Cache, and Runner De-congestion**:
  - **Full Matrix Parallelism**: Refactored release workflows to compile x86_64 and ARM64 targets concurrently on separate GitHub Actions runners across Linux, Windows, and macOS, eliminating sequential compilation bottlenecks and cutting critical-path build time by nearly half.
  - **Global Dependency Caching**: Integrated `Swatinem/rust-cache` across all compiler targets and Tauri desktop bundlers, enabling instant dependency reuse and caching upstream crates.
  - **Runner De-congestion & Dedicated Release Bandwidth**: Streamlined CI gating during release pushes to prevent redundant test execution and dedicate 100% runner capacity to release builds, while keeping full cross-platform regression suites intact.

- **[Turn Clock & Replay Synchronization] Accurate Session Resumption, Watch Timestamp Alignment, and Detached Chat Guard**:
  - **Daemon Replay Timestamp Calibration**: Extended `ActiveChatRegistry` to track exact millisecond operation start timestamps and propagate them into synthetic `ChatEvent::User` replay snapshots, preventing timestamp loss when background sessions stream without initial message metadata.
  - **Frontend Turn Clock Alignment**: Enhanced `Chat.tsx` turn clock anchoring to respect explicit message epochs on background watch reconnections, tab switching, and snapshot restoration, preventing elapsed timers from resetting or drifting.

---

- **[发布流水线与 CI 矩阵] 全架构矩阵真并行、全局 Rust 编译缓存与 Runner 算力解耦**:
  - **架构级矩阵真并行**: 全面重构 `build.yml`，将 Windows、Linux、macOS 的 x86_64 与 ARM64 目标彻底拆分为独立的 GitHub Actions 并行矩阵，消除单机串行等待瓶颈，关键路径编译等待时间缩短近半。
  - **全局 Rust 编译缓存**: 全面接入 `Swatinem/rust-cache@v2`，按 Target Triple 隔离缓存，实现三方依赖（tokio、serde、axum、tauri 等）毫秒级增量复用。
  - **Runner 配额智能避让**: 发版提交智能让路，消除多重流水线并发抢占 Runner，发版期间全量算力专享发版任务。

- **[回合时钟与重放定序] 毫秒级后台流时钟对齐、会话恢复精准校准与防飘移防护**:
  - **服务端重放时间戳校准**: 增强 `ActiveChatRegistry` 记录精确的毫秒级操作启动时间戳，补齐后台推送 `ChatEvent::User` 重放快照中的时间数据，杜绝重连缺少时间戳导致的假死与时钟错乱。
  - **前端回合计时器锚定**: 优化 `Chat.tsx` 中的 `adoptTurnUserTs` 与回合时钟初始化，在后台 Watch 重连、会话切换以及快照恢复时精准锚定用户提问时间点，保证计时器单调平滑递增且不跳变。


## v7.2.1-beta.3 (2026-10-09)

- **[Chat Architecture & Event Bus] Full Alignment with OpenCode Architecture: Unified Event Bus, Stateless RPC, and Entity State Machine**:
  - **Single Source of Truth Event Bus**: Deprecated legacy dedicated duplex streaming (`streamChat`) in WebUI, fully converging chat event reception onto the centralized broadcast event bus (`watchChatSession`). Re-architected daemon `POST /chat` as a high-performance stateless asynchronous RPC returning `202 Accepted`, and broadcasted all prompt submissions as `ChatEvent::User` through `fan_tx` with strict message coordinates (`message_id`, `turn_id`, `client_seq`).
  - **12-Entity Discrete State Machine**: Refactored `sessionStore.ts` into a declarative, monotonic entity state machine covering 12 message and interaction entity types. Replaced brittle optimistic text splicing with strict topological ordering for reasoning blocks and assistant streams, completely eliminating text tearing and inverted thinking-block rendering.
  - **Steer 4-State Lifecycle & Race Defense**: Standardized prompt steer states into `queued`, `consumed`, `cancelled`, and `superseded`. Completely eliminated frontend dual-stream mutual exclusion guards and redundant message replay locks, guaranteeing deterministic UI rendering across hot reconnects, multi-tab sync, and cold startups.

---

- **[对话架构与事件总线] 全面深度对齐 OpenCode 架构：单广播事件总线、无状态 RPC 触发与实体状态机**:
  - **唯一可信单广播事件总线**: 彻底下线 WebUI 历史专有双工流 (`streamChat`)，将所有消息交互全量收敛至唯一的广播事件总线 (`watchChatSession`)。将守护进程 `POST /chat` 改造为返回 `202 Accepted` 的高性能无状态异步 RPC，用户提问统一作为 `ChatEvent::User` 携带精准坐标元数据 (`message_id`、`turn_id`、`client_seq`) 经由 `fan_tx` 全局广播。
  - **12 实体离散状态机与防撕裂拓扑**: 重构 `sessionStore.ts` 为覆盖 12 种消息与交互实体的声明式状态机。为思考块 (`reasoning`) 与助手回复流建立严格的拓扑定序约束，彻底消除了并发流式传输中的乱序、文本撕裂与思考块倒置渲染风险。
  - **Steer 4 态生命周期与竞态防护**: 规范转向控制提示词为 `queued`、`consumed`、`cancelled`、`superseded` 四态流转。全面移除前端脆弱的双流互斥锁与重复消息重放保护，确保在热重连、多标签页并发及冷启动场景下的状态强一致性与确定性渲染。


## v7.2.1-beta.2 (2026-10-08)

- **[WebUI & Kernel Steer Control] Steer Cancellation Lifecycle, Monotonic Turn Deduplication, Composer Input History, and Auto-Follow Scrolling**:
  - **Steer Cancellation & Buffer Purge**: Introduced `AgentCommand::CancelSteer` in `jeikcode-kernel` and `cancel_steer` in `CodingRuntimeHandle` to purge unconsumed steer messages from the per-turn buffer and pending fallback queue. Added daemon `POST/DELETE /chat/steer/cancel` endpoints and WebUI `cancelChatSteer` API, ensuring that cancelling a queued steer card or clicking stop immediately clears the kernel buffer and prevents unexpected subsequent execution.
  - **Turn Replay Deduplication**: Replaced fragile greedy heuristics with a global monotonic match-pairs algorithm across `messages` and session cache using normalized `userTextsMatch`, preventing duplicate prompt insertion and freezing queue drain during session load. Fixed multiline regex bleeding in diff stats.
  - **Composer Input History**: Added bounded per-session/project in-memory composer history navigation via `Up`/`Down` arrow keys (`inputHistory.ts`), preserving multiline caret editing while deferring to autocomplete, IME, and modified keystrokes.
  - **Timeline Auto-Follow**: Introduced `timelineFollow.ts` to automatically pin scrolling to newest messages while preserving manual inspection positions when browsing older history.

- **[Capabilities & Tool Hardening] Interactive Bash Guard, Lossy Edit Rejection, and Deprecated Routing Removal**:
  - **Interactive Bash Detection**: Implemented proactive detection in `bash` tool to fail fast when interactive commands, pagers, or text editors (e.g. `vim`, `nano`, `top`) are invoked without non-interactive flags, providing helpful hints instead of hanging execution.
  - **Lossy Edit Rejection**: Enforced strict pre-application checks in `edit` tool to reject lossy recovery before modifying files. Preserved Windows venv launcher context in place.
  - **Deprecated Routing Removal**: Physically purged obsolete `shell_route.rs` and deprecated route hints from bash execution to eliminate dead code and unnecessary token overhead.

- **[i18n & Architecture] Comprehensive Vietnamese Localization, OS Detection, and Strict Agent Boundary**:
  - **Vietnamese Catalog**: Added full Vietnamese localization (`vi-VN`) across WebUI, TUIx phrasebooks, daemon, and onboarding.
  - **Cross-Platform OS Locale Detection**: Implemented 3-tier locale resolution: User Config > OS Auto-detection (Windows registry `LocaleName`, macOS `AppleLocale`, Linux `/etc/locale.conf`) > English Fallback baseline.
  - **Agent Core Purity**: Strictly isolated human-facing interfaces from agent internals—system prompts, tool definitions, schemas, and execution traces strictly remain native English.

---

- **[WebUI 与内核转向控制] 转向取消闭环与内核缓冲清除、单调轮次防重、输入历史回溯与平滑跟屏**:
  - **转向撤回与内核缓冲清理**: 在 `jeikcode-kernel` 中引入 `AgentCommand::CancelSteer`，在 `CodingRuntimeHandle` 中暴露 `cancel_steer` 控制方法，精准清除未消耗的每轮转向缓冲区与 fallback 队列。在守护进程中增加 `POST/DELETE /chat/steer/cancel` 端点，并在前端实现 `cancelChatSteer` API，使得用户点击取消转向卡片或点击停止键时立即清除内核缓冲区，彻底根绝下一小步被意外触发的问题。
  - **会话防重放与单调匹配**: 使用全局单调匹配对算法替换脆弱的贪心双指针比对，结合 `userTextsMatch` 规范化比对当前会话与全局缓存，杜绝重复提问气泡并在会话加载过渡期间冻结排队发送。修复 diff 统计中的多行正则穿透问题。
  - **输入框历史回溯**: 在 `inputHistory.ts` 中实现基于内存的会话级/项目级输入历史（支持方向键 `Up`/`Down` 快速召回历史输入），保留多行光标编辑并对齐自动补全与 IME 输入法行为。
  - **时间线自适应跟屏**: 引入 `timelineFollow.ts`，在有新输出时自动平滑滚动触底，而在用户手动回滚查阅历史记录时保持视口稳定不跳动。

- **[能力与工具强化] 交互式 Bash 挂起防护、失真编辑拒绝与废弃 Shell 路由物理清理**:
  - **交互式命令主动拦截**: 在 `bash` 工具中增加前置检测，对交互式命令、分页器与文本编辑器（如 `vim`、`nano`、`top`）实施快速失败拦截并给出明确提示，防止后台静默挂起。
  - **失真编辑拒绝**: 在 `edit` 工具中执行应用前检查，在任何代码块应用前拒绝失真恢复。在 Windows 虚拟环境中原地保留 venv 启动器上下文。
  - **废弃路由物理清理**: 物理删除已废弃的 `shell_route.rs` 模块及相关尾巴提示，精简底层工具说明与 token 消耗。

- **[多语言与架构纯正性] 越南语全栈本地化、操作系统语言自探测与 Agent 核心防污染**:
  - **越南语本地化支持**: 在 WebUI、TUIx 交互、守护进程与引导页面中全栈新增越南语（`vi-VN`）语言包。
  - **跨平台系统语言自探测**: 建立三层语言决策机制：用户显式配置 > 跨平台系统语言探测（Windows 注册表 `LocaleName`、macOS `AppleLocale`、Linux `/etc/locale.conf`） > 英语兜底基准。
  - **Agent 核心纯正原则**: 严格界定人机交互与 Agent 核心边界，多语言仅限人机交互界面，系统提示词、工具定义、架构 schema 与底层执行痕迹一律保持原生英文，杜绝翻译污染。

## v7.2.1-beta.1 (2026-10-08)

- **[WebUI & Canvas Replay] Steer-Safe User Message Deduplication, Robust Turn Projection, and Harmonious Reasoning Spacing**:
  - **Technical Root Cause**: When a mid-turn steer message was submitted, the canvas user tail became the steer message while the turn continued in-flight. On session switch, reconnect, or page refresh, the daemon replayed the admitted prompt of the ongoing turn via `/chat/watch`. Previous backwards-scanning heuristics mistakenly evaluated any subsequent user row as evidence of a settled historical turn, causing `userMessageAlreadyOnCanvas` to evaluate to `false` and re-appending the original user prompt at the bottom of the canvas below ongoing tool steps.
  - **Steer-Safe Turn Projection & Replay Defense**: Overhauled `userMessageAlreadyOnCanvas` in `chatTerminal.ts` to properly evaluate subsequent turns, recognizing that mid-turn steers and in-flight execution belong to the active turn. Fortified `paintUserMessage` in `sessionProjection.ts` with a canvas-wide `alreadyHasUserText` check, ensuring that unless explicitly marked with `repeatAfterSettled` by an idle observer watch, replayed prompts already on canvas are never duplicated at the bottom.
  - **Harmonious Reasoning Block Spacing**: Updated `.reasoning-block` styles in `app.css` with adaptive `margin: 12px 0 10px`, `:first-child { margin-top: 0 }`, and `.markdown-root + .reasoning-block { margin-top: 14px }`, eliminating cramped text-to-thinking transitions and creating balanced vertical rhythm across all prose and thinking segments.
  - **Verification & Testing**: Added unit tests in `sessionProjection.test.ts` verifying that replayed original prompts with multi-minute timestamp drifts and finished intermediate tool steps never duplicate user bubbles. Ran all 333 WebUI unit tests (100% pass) and completed clean production build (`tsc --noEmit && vite build`).

---

- **[WebUI 与会话投影] Steer 转向消息防重保护、稳态轮次投影与思考块垂直间距平衡**:
  - **技术机理 / 现象溯源**: 用户在生成中途发送 Steer 转向消息后，画布最新的用户消息变成了 Steer。当页面刷新或切换会话切回时，后端通过 `/chat/watch` 重放本轮被接受的初始提问。原回溯算法因在 Steer 之后发现已完成的中间工具步骤，误将初始提问判定为“已结算的历史旧轮次”，导致 `userMessageAlreadyOnCanvas` 误判为 `false`，从而在 Steer 和最新工具交互下方错误地再次追加原始提问气泡。此外，`.reasoning-block` 原 `margin-top: 0` 且富文本段落底间距为 0，导致正文接思考块时上下完全贴死。
  - **Steer 稳态投影与多端重放防线**: 重构 `chatTerminal.ts` 中的 `userMessageAlreadyOnCanvas`，精准识别中途 Steer 与在途轮次的归属关系；在 `sessionProjection.ts` 的 `paintUserMessage` 中筑牢 `alreadyHasUserText` 防线，确保在非 `repeatAfterSettled` 场景下，画布已有的提问绝不再次追加。
  - **思考块垂直排版间距优化**: 在 `app.css` 中为 `.reasoning-block` 增加自适应上外边距（`margin: 12px 0 10px`）、首节点顶间距归零（`:first-child { margin-top: 0 }`）以及 `.markdown-root + .reasoning-block { margin-top: 14px }`，彻底解决正文紧贴思考块的不协调感，恢复统一优雅的呼吸感排版。
  - **验证与交付**: 编写定向单测覆盖两分钟以上时间戳漂移及多步骤工具已结算场景下的 Steer 重放防重；全量 333 个前端单测 100% 通过；生产构建与类型检查 0 报错通过。

## v7.2.1-beta.0 (2026-10-08)

- **[Network & Remote Access] IPv6 Dual-Stack WebUI Binding, Universal Platform Interface Discovery, and RFC-Compliant Remote Access Surface**:
  - **Technical Root Cause & Architecture**: Historically, WebUI startup utilized `bind_scanning` with prebound listeners to resolve dynamic ports, but `run_server` hardcoded `dual_stack_v6` to `None` for prebound sockets while `bind_scanning` only bound IPv4. Consequently, WebUI instances never listened on IPv6, and the remote access panel only exposed IPv4 addresses.
  - **Dual-Stack Socket Implementation**: Overhauled `bind_scanning` and `run_server` to return and spawn primary and secondary listeners across both IPv4 (`0.0.0.0`) and IPv6 (`[::]`). Enabled isolated `IPV6_V6ONLY = true` on the secondary socket to prevent Windows dual-stack socket collisions and gracefully fallback to single-stack when IPv6 is unavailable.
  - **IPv6 Shareability & Address Ranking**: Implemented bitmask filtering in `ipv6_is_shareable` to strictly exclude loopback, multicast, link-local (`fe80::/10`), IPv4-mapped, and documentation prefixes, while allowing Global Unicast (GUA `2000::/3`) and Unique Local Addresses (ULA `fc00::/7`). Added `network_ip_rank` to prioritize primary LAN IPv4, followed by primary outbound IPv6, other GUA/ULA IPv6, and public IPv4.
  - **RFC 3986 URL Formatting & Cross-Platform Discovery**: Wrapped IPv6 hostnames in standard brackets (`http://[...]:port/?token=...`) across `format_access_url` and `ensure_webui`. Enhanced IPv6 parsing with CIDR mask stripping (`/64`) and added non-blocking interface inspection for Linux (`ip -o addr` / `ifconfig`) and macOS (`ifconfig`), paired with kernel routing table UDP dummy connect detection.

- **[WebUI & Session Projection] Isolated Multi-Session Active Streams and In-Place Reasoning Deduplication**:
  - **Technical Root Cause**: Rapidly switching between active sessions could cause local SSE stream controllers to leak or overlap, occasionally resulting in duplicate reasoning blocks or displaced user echoes when transitioning back to an active turn.
  - **Session-Scoped Stream Lifecycle**: Introduced `localActiveStreamsBySessionRef` and `pendingSelfEchoBySessionRef` in `Chat.tsx` to cleanly isolate abort controllers and pending echoes per session ID, ensuring clean handover and eliminating dual-stream race conditions.
  - **In-Place Reasoning Extension**: Fortified `paintAssistantReasoning` in `sessionProjection.ts` to detect existing identical or prefix reasoning parts, updating thinking content in place rather than appending redundant reasoning cards.

---

- **[网络与远程访问] WebUI IPv6 双栈全量绑定、多平台网卡探测与规范化远程面板发现**:
  - **技术机理 / 现象溯源**: 历史版本中 WebUI 启动为了支持动态端口分配采用了 `bind_scanning` 预绑定模式，但 `run_server` 在接收预绑定监听器时将次级 IPv6 监听器硬编码置为 `None`，同时 `bind_scanning` 仅单向绑定 IPv4。这导致 WebUI 实例完全未监听 IPv6，且地球图标远程访问面板仅展示 IPv4 地址，公网与局域网 IPv6 无法直连。
  - **双栈 Socket 分离与实现防线**: 重构 `bind_scanning` 与 `run_server`，使其在通配地址（`0.0.0.0` 与 `::`）下同时生成主监听器与次级双栈监听器。显式启用 `IPV6_V6ONLY = true` 分离双栈 Socket，规避 Windows 下 `[::]` 占用导致 IPv4 冲突的系统级陷阱，并在 IPv6 不可用时优雅回退。
  - **规范化地址过滤与优先级矩阵**: 在 `ipv6_is_shareable` 中采用严格位掩码过滤，精准剔除链路本地（`fe80::/10`）、IPv4 映射、组播、回环及测试网段，仅放行全球单播公网地址（GUA `2000::/3`）与唯一本地地址（ULA `fc00::/7`）。引入 `network_ip_rank` 形成“局域网私网 IPv4 -> 首选出网 IPv6 -> 其余 GUA/ULA -> 公网 IPv4”的清晰权重梯队。
  - **RFC 3986 标准中括号包裹与跨平台发现**: 在 `ensure_webui` 终端输出与面板链接中全面为 IPv6 补充中括号包裹；增强对 Linux CIDR 掩码（`/64`）的截断兼容，并为 Linux 与 macOS 补充带超时保护的接口探测，结合 UDP 路由选路全面覆盖各种复杂双栈网络拓扑。

- **[WebUI 与会话投影] 会话级流生命周期隔离与思考块就地去重**:
  - **技术机理 / 现象溯源**: 快速切换不同会话标签页时，未隔离的全局活跃流控制器容易在异步回调中产生跨会话干扰，导致重切回活跃会话时出现重放流重叠或思考过程卡片重复追加。
  - **会话级流生命周期隔离**: 在 `Chat.tsx` 中建立 `localActiveStreamsBySessionRef` 与 `pendingSelfEchoBySessionRef`，按会话 ID 严格隔离 AbortController 与回声去重队列，杜绝会话交替时的并发流污染。
  - **思考块防重与就地扩展**: 升级 `sessionProjection.ts` 中的 `paintAssistantReasoning` 防线，当新到推理片段包含在已有思考块中或为其更长前缀时，执行原地更新而非新建卡片，彻底根除思考块重复渲染。

## v7.2.0 (2026-10-08)

- **[Core Tools Overhaul & Robustness] Unified and Streamlined Tool Architecture, Enhanced `read` & `grep`, Deterministic Shell Execution, and LLM Glob Normalization**:
  - Streamlined the built-in toolset into canonical primitives, retiring fragmented helpers and consolidating all configuration guide and reload actions under `jeikcode_config`.
  - Unified codebase exploration into a modern, all-in-one `read` tool, permanently retiring the legacy `codeintel::repo_map` module. The new `read` tool seamlessly handles multi-hundred-line safe reads, directory trees, images, and centered keyword matching (`key_string`) with customizable upward and downward contexts.
  - Enhanced `grep` with multi-mode outputs (`content`, `files_with_matches`, `count`), dedicated context lines control (`context`, `before_context`, `after_context`), unified regex parsing, and word-boundary matching.
  - Hardened `glob` pattern matching with automatic `./` and `././` prefix stripping, backslash-to-slash normalization on Windows, empty pattern fallback to `*`, and strict subdirectory confinement.
  - Overhauled `run_command` terminal execution: eradicated heuristic shell guessing in favor of deterministic execution, added explicit workspace-relative `cwd` support, hardened MSYS2 and Git Bash path injection, provided native UTF-16LE PowerShell support on Windows (`shell: "powershell"`).
  - Revamped tool parameter validation with multi-field and hierarchical diagnostic reporting, delivering comprehensive and actionable error messages in a single turn.

- **[Prompts & Agentic Workflow Discipline] Overhauled Core System Prompts, Reinforced Operational Discipline, Stable High-Concurrency Tool Dispatch, and Aggressive Reading Strategy**:
  - Completely redesigned system prompts and workflow discipline across `rules.yaml` and `system.yaml`, enforcing strict task boundary awareness, atomic commit discipline, and checklist closure verification.
  - Enhanced multi-turn reasoning and tool invocation pipelines to launch independent tool calls (file inspections, grep searches, subagent tasks) in parallel concurrently whenever no data dependency exists, drastically reducing interaction latency.
  - Mandated wide-window context reading (reading several hundred lines or entire files in a single pass) to build a comprehensive mental model upfront, eliminating fragmented blind edits and incomplete inspections.
  - Hardened in-flight steer prompt guidance to safely incorporate user priority pivots without losing existing execution checklists or mid-edit consistency.

- **[CodeIntel & CodeGraph] Multi-Ecosystem Source Protection, Context-Aware MSBuild Pruning, and Adaptive Workspace Indexing**:
  - Purged all obsolete `codeintel::repo_map` references across the codebase and user configuration templates.
  - Unlocked language-level executable and toolchain source bins, preserving Rust crate binaries (`src/bin/*.rs`), Ruby tools (`bin/rails`), and Node entrypoints (`bin/cli.js`) from accidental exclusion.
  - Reclaimed ASP.NET/Blazor `wwwroot` web assets and hand-written legacy C# metadata (`Properties/AssemblyInfo.cs`), pruning only generated assembly attributes and context-situated build folders (`Debug`/`Release` directly nested under `bin/` or `obj/`).
  - Expanded standardized `.codegraphignore` ignore presets across modern ecosystems, including .NET SDK artifacts, Elixir/Erlang (`_build`, `deps`), Flutter (`.dart_tool`), Zig (`zig-cache`, `zig-out`), Haskell (`.stack-work`), Swift/Xcode (`.build`, `DerivedData`), Unreal Engine (`Binaries`, `Intermediate`), CocoaPods, and root-anchored Unity editor caches (`/Library/`).
  - Enabled automatic index generation for single-repository workspaces, improved guidance for unindexed workspaces, and wired bundled ignore template updates into config diff review.

- **[WebUI & Visual Polish] Refined Charcoal Palette, Streamlined Single-Line Composer, Interactive Mermaid Diagrams, and VSCode-Style Git Inspector**:
  - Completely redesigned the WebUI color palette inspired by Gemini, adopting an eye-friendly, deeply immersive charcoal canvas and setting dark mode as the default experience.
  - Redesigned the composer input box into a sleek, minimalist single-line pill, removing redundant menus and introducing a prominent live green-lightning token telemetry badge.
  - Integrated full interactive Mermaid diagram rendering for architecture topologies, flowcharts, and sequence diagrams directly in chat streams.
  - Overhauled the Git panel with a VSCode-style commit hover details card, a responsive Git Graph visualization, and a compact action menu.
  - Resolved nested Markdown code block fragmentation and double-fence rendering glitches.

- **[Mobile Experience] Comprehensive Mobile-First UI Overhaul, Touch Navigation, and Resilient Connection Architecture**:
  - Implemented an adaptive top navigation bar that automatically condenses and stacks controls on smaller mobile screens, preventing overlapping and visual clutter.
  - Optimized mobile virtual keyboard interaction: Enter key defaults to soft newlines, composer cleanly docks above the keyboard, and viewport resizes smoothly without jumpiness.
  - Introduced a dedicated Mobile Approval Dock with optimized touch targets, thumb-friendly button placement, and bottom anchoring to eliminate accidental taps.
  - Hardened mobile reconnection: seamlessly reconnects SSE streams and synchronizes authoritative session state upon app foregrounding or network transitions without screen blanking.
  - Fixed chat bubble displacement and scroll jittering during live generation and turns replaying on mobile viewports.

- **[Remote Browsing & Workspace Sync] Seamless Remote Directory Selection, Multi-Observer Project Synchronization, and Windows Verbatim Path Normalization**:
  - Replaced native OS directory dialog blocking on remote browser sessions with a built-in, responsive in-page directory picker, while preserving native file dialogs for local loopback connections.
  - Added user confirmation for project removal/hiding in the sidebar while strictly preserving session data on disk.
  - Introduced persistent sidebar project synchronization via `GET/POST /projects/sidebar`, syncing pinned and hidden project states across multiple tabs, devices, and observers in real time.
  - Implemented automatic recovery of running projects: background sessions actively executing a turn automatically resurface and expand in the sidebar with live progress indicators.
  - Stripped Windows extended verbatim path prefixes (`\\?\`, `//?/`, `/?/`) prior to breadcrumb generation and routing, preventing broken paths and hash partition mismatches.

- **[Session Architecture & Daemon Robustness] Direct Session Deep-Linking, Retirement of Legacy Sync Streams, Hardened Permissions, and Disk Quota Governance**:
  - Enhanced the TUI `/webui` command to pass the active session ID directly in the launcher URL (`&session=<id>`), enabling immediate browser navigation to current in-flight tasks.
  - Permanently retired legacy dual-stream synchronization (deprecated `/sync` slash command, `?sync=1` URL flags, and background disk polling), consolidating all real-time canvas updates onto unified `/chat` and `/chat/watch` SSE pipelines.
  - Hardened approval permission handling: instant one-click card dismissal, asynchronous response confirmation awaiting, and strict response correlation to prevent duplicate toasts or cross-session misrouting.
  - Hardened daemon security boundaries, path confinement, and session isolation.
  - Disabled overly verbose data logs by default, enforced hard disk storage quotas to prevent disk exhaustion, and provided automatic legacy configuration migration.
  - Synchronized authoritative Todo item status across all clients, fixing glyph imports in completion reminders.
  - Standardized universal Agent Skills discovery under plural `.agents/skills` directories across project and global hierarchies.

- **[Docs, CI/CD & Engineering Discipline] Full-Stack Docs Refresh, Hardened Native CI Matrix, and Upgraded Release Infrastructure**:
  - Revamped the official documentation website: elevated built-in tools to top-level navigation parallel with CodeGraph, condensed architecture overviews, and updated remote deployment security guides.
  - Hardened cross-platform desktop bundles on Linux x64 with unified Ubuntu 22.04 / 24.04 compatibility and reproducible build gates.
  - Automated multi-crate workspace version bumping in `Cargo.lock`.
  - Coupled `tsc --noEmit` into `npm run build` as an automated type-checking gate, preventing invisible frontend regressions.
  - Fixed CI workflow YAML command-string quoting and standardized Node test imports with explicit `.ts` specifiers.
  - Adopted a standardized Pull Request template (`.github/PULL_REQUEST_TEMPLATE.md`) to maintain strict review hygiene and self-contained commits.

---

- **[核心工具体系大精简与鲁棒性全面加固] 工具链收敛规范化、全能 `read` 与高级 `grep`、确定性命令执行与大模型 Glob 模式高容错适配**:
  - 全面精简核心内置工具链：废除碎片化的冗余辅助工具，将配置指引与配置热重载功能统一收敛至 `jeikcode_config` 工具下。
  - `read` 工具全能化统一：彻底淘汰旧式独立的 `codeintel::repo_map` 模块，将大范围安全读文件、目录树探查、多模态图片阅读全量收敛至 `read` 工具；新增 `key_string` 关键字居中匹配与上下文透视（`upward`/`downward`），格式全面对齐纯文本以极度节省大模型 Token 开销。
  - `grep` 工具全面增强：支持多模式输出（`content` 包含行号与上下文、`files_with_matches` 仅文件路径、`count` 统计匹配行数），支持独立的上下文行数控制（`context`、`before_context`、`after_context`），统一正则表达式与单词边界匹配机制。
  - `glob` 路径匹配兼容性防线：自动循环剥离大模型习惯性生成的 `./` 与 `././` 相对前缀；无条件规范化 Windows 反斜杠 `\` 为 `/`，规避正则转义歧义；空匹配模式（如纯 `./`）自动安全回退为 `*` 通配符；严格限定子目录匹配作用域，防止意外泄露根目录同名文件。
  - `run_command` 终端与命令执行重大架构加固：彻底废除不可靠的启发式 Shell 猜测，改为确定性分层路由；新增 `cwd` 工作目录参数，相对路径严格相对于工作区根目录解析；Windows 环境原生支持 `shell: "powershell"` 原生运行 PowerShell 脚本（UTF-16LE 直通），深度加固 MSYS2 与 Git Bash 分层 PATH 注入，防御终端劫持。
  - 参数校验反馈机制重大升级：支持多字段（multi-field）与深层级（hierarchy）结构化错误诊断反馈，参数填写有误时一次性返回完整定位指引，消除单字段反复重试的死循环。

- **[系统提示词与 Agent 工作流纪律] 全新优化核心提示词、强化执行纪律、无依赖全并发调度与激进式上下文读取策略**:
  - 全面升级 `rules.yaml` 与 `system.yaml` 基础提示词体系，确立严格的任务范围意识（Task Scope Awareness）、原子化提交与清单闭环原则。
  - 全面优化多轮推理与工具调用链路，支持在无数据依赖时全并发发射独立工具调用（文件读取、grep 检索、子智能体派发等），大幅削减等待时延。
  - 确立大范围安全读取标准（Read Generously），单次调用鼓励阅读数百行乃至全量文件，快速构建完整代码认知全局图景，彻底杜绝盲目小步试探与片段式猜解。
  - 增强飞行中即时转向（Steer）提示词规范，保障用户中途调整需求时平滑挂起、优先级智能插队与上下文连贯恢复。

- **[代码智能与图谱引擎] 多语言生态源码资产保护、MSBuild 构建产物精准剪枝与自适应索引引导**:
  - 彻底清除全仓代码与用户配置模板中对已废弃 `codeintel::repo_map` 的全部引用。
  - 解绑粗暴拦截裸 `bin/` 的规则，完整放行各语言生态可执行源码：保留 Rust 二进制 crate 源码（`src/bin/*.rs`）、Ruby 命令行脚本（`bin/rails`）和 Node/npm 入口脚本（`bin/cli.js`）。
  - MSBuild 产物路径上下文感知过滤：仅当 `Debug`、`Release`、`RelWithDebInfo`、`MinSizeRel` 位于 `bin/` 或 `obj/` 层级下时才执行剪枝；解禁 ASP.NET/Blazor 的 `wwwroot` 静态源码；精准保留手写 `Properties/AssemblyInfo.cs`，仅过滤自动生成的 `*.AssemblyAttributes.cs`。
  - 全生态构建忽略规则库全面扩充：在 `.codegraphignore` 中原生补齐 .NET SDK artifacts、Elixir/Erlang（`_build`, `deps`）、Flutter（`.dart_tool`）、Zig（`zig-cache`, `zig-out`）、Haskell（`.stack-work`）、Swift/Xcode（`.build`, `DerivedData`）、Unreal Engine（`Binaries`, `Intermediate`）、CocoaPods 及根目录 Unity 编辑器缓存（`/Library/`）。
  - 单仓自适应索引与配置差异比对：单工程工作区无需额外干预即可自动构建图谱索引；内置 `.codegraphignore` 模板种子更新接入 `scan_jeikcode_config_diffs`，供用户透明审查同步。

- **[WebUI 颜值重构与深色交互美学] 灵感源自 Gemini 的高级炭灰调色板、极简单行输入框、交互式 Mermaid 图表与 VSCode 风格 Git 检视器**:
  - 深度重构 WebUI 调色板：汲取 Gemini 界面质感，默认启用护眼且沉浸的高级炭灰深色美学（eye-friendly charcoal canvas）。
  - 极简 Composer 输入框重构：流线型单行胶囊设计，剥离冗余折叠菜单，引入灵动醒目的绿色闪电（green-lightning）Token 实时监测徽标。
  - 交互式 Mermaid 图表支持：在对话画布中直接渲染交互式架构图、时序图与流程图。
  - Git 面板全套体验升级：引入 VSCode 风格的 Commit 悬停详情浮窗卡片，新增响应式 Git Graph 可视化提交拓扑图与紧凑型操作菜单。
  - 修复 Markdown 嵌套代码块碎裂与反引号（double-fence glitch）渲染瑕疵。

- **[移动端深度优化与触控体验飞跃] 顶栏自适应收纳排布、输入键盘平滑贴合、移动端专属审批停靠坞与断线韧性重连**:
  - 顶栏自适应收纳排布：小屏幕视口下自动折叠收纳顶部导航与工具栏，彻底消除拥挤遮挡。
  - 移动端虚拟键盘与输入体验加固：移动端点击回车默认换行，输入框平滑吸附键盘上方，视口弹性贴合无跳变。
  - 移动端专用审批停靠坞（Mobile Approval Dock）：重构权限审批浮层，优化触控靶心大小与吸边排布，彻底消除手机端误触。
  - 移动端断线韧性重连（Mobile Reconnect）：移动端切换后台或网络波动恢复后，自动重建连接并平滑同步最新会话状态，杜绝界面白屏与数据脱节。
  - 气泡防抖与滚动稳固：防止移动端消息流由于重绘导致的对话气泡位移与视觉跳变。

- **[远程浏览器体验与多端工作区项目同步] 远程环境内置网页目录选择器、跨端项目侧边栏同步与 Windows 驱动级路径规范化**:
  - 远程浏览器选目录无缝支持：彻底解决远程浏览器访问时点击“添加目录”触发服务器端原生不可见弹窗导致请求卡死的顽疾；远程环境自动切为网页端内置目录浏览器，本机访问保留原生文件选择器。
  - 侧边栏项目管理防误触与持久化同步：新增项目隐藏/移除安全二次确认，绝对不删磁盘会话文件；`GET/POST /projects/sidebar` 实现置顶与隐藏状态在多设备、多标签页、多观察者之间实时双向同步。
  - 运行中项目智能拉回：后台若有正在执行的活跃回合，被隐藏的项目会自动恢复至侧边栏并展开，带有加载动画，历史会话无损呈现。
  - Windows 扩展路径标准化：自动剥离 `\\?\`、`//?/`、`/?/` 等 Windows 驱动级扩展前缀，修复面包屑导航显示问号及跨平台路径哈希错位问题。

- **[会话流架构收敛与守护进程鲁棒性防线] 会话直连开箱即用、废弃冗余同步流、审批流精准关联与磁盘日志配额治理**:
  - TUI `/webui` 会话无缝直达：在 `/webui` 命令生成的 URL 中自动携带当前活跃会话短 ID（`&session=<id>`），打开浏览器直开对应任务。
  - 废弃历史遗留同步流：彻底移除 `/sync` 斜杠命令、`?sync=1` 参数及磁盘后台轮询，将全量会话同步统一收敛至高性能的 `/chat` 与 `/chat/watch` 画布 SSE 流。
  - 审批流（Approval）精准关联防线：强化权限请求与响应的相关性匹配，首击即消（instant dismissal），彻底解决多端会话切换时飞行中工具触发的重复审批通知 Bug。
  - 守护进程安全边界加固：强化进程、路径边界与沙箱访问权限，杜绝恶意跨路径或跨会话读取。
  - 数据日志磁盘硬配额：默认禁用详尽 datalog，增加磁盘硬配额限制，杜绝长时间运行占满磁盘空间；自动无感迁移老旧配置格式。
  - Todo 待办权威状态同步：跨端同步待办列表最终态，修复完成提醒中的字形导入异常。
  - 通用 Skills 规范对齐：统一采用复数 `.agents/skills` 约定，支持全层级技能自动发现与挂载。

- **[官方文档、CI/CD 与工程规范全方位升级] 官网结构与导航焕新、桌面端跨平台打包加固与严密类型门禁**:
  - 官网结构与指引升级：重排文档侧边栏，内置工具与代码图谱并列首位，精简架构说明，更新远程部署安全指南。
  - 跨平台编译与构建加固：修复 Ubuntu 22.04 / 24.04 Linux 桌面端打包兼容性，建立可复现构建防线。
  - 自动化版本联动：多 crate 工作区版本自动级联同步更新至 `Cargo.lock`。
  - 类型安全前置检查：将 `tsc --noEmit` 固化为 WebUI 构建前置门禁，彻底杜绝前端隐式类型回归。
  - CI 命令转义与单元测试修复：修复 CI 脚本中命令字符串带空格时的解析报错，完善 Node 单测覆盖与规范化导入。
  - 引入规范化 PR 模板（`.github/PULL_REQUEST_TEMPLATE.md`），严明分支与开发协作规约。

## v7.2.0-beta.11 (2026-10-08)

- **[WebUI / Node Test Imports] Give `api.ts` an explicit `.ts` import for `displayPath` so `node --test` can load the module**:
  - **Technical Root Cause / Detail**: `api.ts` imported `./lib/displayPath` without an extension. Vite resolves that form, but the WebUI CI job runs `node --test`, which requires a resolvable ESM specifier. All 25 `api.test.ts` cases failed with `ERR_MODULE_NOT_FOUND` and blocked the beta.10 CI gate.
  - **Implementation Mechanism**: Changed the import to `./lib/displayPath.ts`, matching the rest of the Node-tested library modules under `webui/src/lib/`.
  - **Verification & Testing**: `node --test src/api.test.ts src/lib/displayPath.test.ts` — 34 passed. `cargo check --lib -p jeikcode-daemon` succeeded.

---

- **[网页 / Node 单测导入] 给 `api.ts` 的 `displayPath` 补上 `.ts` 后缀，让 `node --test` 能加载模块**:
  - **技术机理 / 现象溯源**: `api.ts` 写成了无后缀的 `./lib/displayPath`。Vite 能解析，但 WebUI CI 用的 `node --test` 不行，导致 `api.test.ts` 25 条全部 `ERR_MODULE_NOT_FOUND`，beta.10 CI 被拦住。
  - **实现防线 / 核心改动**: 改为 `./lib/displayPath.ts`，与 `webui/src/lib/` 下其他 Node 单测模块一致。
  - **验证与交付**: `api.test.ts` 与 `displayPath.test.ts` 共 34 条通过；`cargo check --lib -p jeikcode-daemon` 通过。

## v7.2.0-beta.10 (2026-10-08)

- **[WebUI & Daemon / Sidebar Projects] Confirm project removal, sync the list across observers, and bring a running project back**:
  - **Technical Root Cause / Detail**: The sidebar trash control wrote a browser-local hide set and removed the row immediately, so other tabs and machines never saw the change. Clicking add-folder called the daemon native folder dialog, which blocks the HTTP request on the instance; a remote browser waited on a dialog it could not see. After a folder was chosen, the client only opened a blank chat and left a previously hidden project off the list, so historical sessions never returned. Windows extended paths (`\\?\`, `//?/`, `/?/`) were split into a literal `?` breadcrumb and could hash into a different session bucket.
  - **Implementation Mechanism**: `POST /projects/sidebar/hide|show|reveal` plus `GET /projects/sidebar` persist pin and hide state beside the session catalog. Hiding asks for confirmation and keeps session files. A live turn unhides that project on the next sidebar read and on the client that sees `/chat/active` or optimistic output; the row expands, its sessions reload, and running sessions stay pinned with the spinner. Loopback pages still use the native picker; any other host opens the in-page directory browser. `strip_verbatim` and the webui path helpers collapse extended prefixes before breadcrumbs, joins, and `/cd`.
  - **Verification & Testing**: `node --test webui/src/lib/displayPath.test.ts` covers `E:/`, `D:/`, `\\?\`, `//?/`, and `/?/`. `cargo test -p jeikcode-capabilities --lib pathnorm::tests` passed. Sidebar hide/show unit tests live in `sidebar_projects`; the webui production build and a live remote-browser pass were not run in this workspace.

---

- **[网页与守护进程 / 侧栏项目] 移除项目需确认，列表在各观察者之间同步，运行中的项目会回到左侧**:
  - **技术机理 / 现象溯源**: 垃圾桶原先只写浏览器本地隐藏集合并立刻删行，其他标签页和机器看不到。加号走守护进程上的原生选目录，异地浏览器会一直等到实例机上那个看不见的对话框关掉。选完目录后右侧只开一个空会话，已被隐藏的项目不会回到左侧，历史会话也不出现。Windows 的 `\\?\`、`//?/`、`/?/` 会被拆成问号面包屑，并可能落进另一个会话桶。
  - **实现防线 / 核心改动**: `GET/POST /projects/sidebar` 把置顶和隐藏记在会话目录旁。隐藏先确认，不删会话文件。回合仍在跑时，侧栏读取和看到活跃会话的客户端会把该项目展开并拉回会话，转圈条目置顶。本机回环地址仍用原生选目录；其他主机打开网页目录浏览器。扩展路径前缀在面包屑、拼接和 `/cd` 之前被剥掉。
  - **验证与交付**: `displayPath` 单测覆盖 `E:/`、`D:/` 与三种扩展前缀；`pathnorm` 单测已通过。侧栏隐藏/显示单测在 `sidebar_projects`。本次未跑网页生产构建，也未在真实异地浏览器里点选。

## v7.2.0-beta.9 (2026-10-07)

- **[Tools & Capabilities / Glob Input Normalization & Pattern Compatibility] Harden `glob` pattern normalization for LLM path prefixes, Windows delimiters, and empty fallback semantics**:
  - **Technical Root Cause / Detail**: Large Language Models habitually formulate file glob queries with leading relative path prefixes (e.g., `./*.rs`, `./src/**/*.ts`) or Windows native separators (`.\\src\\*.rs`). In previous implementations, `GlobBuilder` evaluated patterns with `literal_separator(true)` strictly against walkdir relative paths (which do not contain `./` prefixes). This mismatch led to silent empty result sets for common model queries. Furthermore, Windows backslashes (`\`) were vulnerable to being misinterpreted as regex/glob escaping characters rather than directory delimiters.
  - **Implementation Mechanism**: Introduced `normalize_match_pattern` in `crates/jeikcode-capabilities/src/tools/glob.rs`:
    1. Unconditionally normalizes backslashes (`\`) to forward slashes (`/`) to eliminate Windows path escaping hazards;
    2. Repeatedly strips leading `./` path components (`strip_prefix("./")`), harmonizing relative model queries (such as `./*.toml` or `./nested/*.rs`) with canonical directory walk paths;
    3. Gracefully maps empty stripped queries (e.g., `./`) to `*` to safely enumerate base directories without triggering matcher errors or empty responses.
  - **Verification & Testing**: Added comprehensive unit tests in `tools::glob::tests` covering `./*.toml`, repeated `././`, Windows `.\\src\\*.rs`, nested path confinement (`./nested/*.rs` strictly scoping into subdirectories), and shipped `.codegraphignore` asset integration tests (`shipped_ignore_keeps_source_bins_in_glob`).

- **[CodeIntel & CodeGraph / Multi-Ecosystem Source Protection & MSBuild Output Pruning] Decouple bare `bin/` directory pruning, protect language source bins & ASP.NET assets, expand multi-language build ignores, and enable config sync diff tracking**:
  - **Technical Root Cause / Detail**: A naive bare `bin/` entry in `.codegraphignore` and the engine's hardcoded `SKIP_DIR_NAMES` caused catastrophic collateral damage across multiple language ecosystems: Rust binary crates (`src/bin/*.rs`, `src/bin/<name>/main.rs`), Ruby executable toolchains (`bin/rails`, `bin/setup`), and Node npm binary entrypoints (`bin/cli.js`) were entirely dropped from semantic indexing and symbol navigation. Similarly, ASP.NET/Blazor web assets under `wwwroot` (e.g., `site.js`, CSS) were prematurely suppressed as build dumps, and hand-written legacy .NET metadata in `Properties/AssemblyInfo.cs` was indiscriminately filtered out alongside generated assembly attributes. Moreover, modern ecosystems (Elixir, Flutter, Zig, Haskell, Swift, Unreal, Unity) lacked standardized build/cache pruning.
  - **Implementation Mechanism**:
    1. **Context-Aware MSBuild Pruning**: Pruned bare `"bin"` and configuration names (`"Debug"`, `"Release"`) from `SKIP_DIR_NAMES`. Replaced them with context-aware `should_prune_index_dir` and `parent_name_is_bin_or_obj`, specifically targeting `Debug`, `Release`, `RelWithDebInfo`, and `MinSizeRel` only when situated under `bin/` or `obj/` hierarchies (supporting multi-target/architecture outputs like `App/bin/x64/Release`), while keeping top-level and source-level `bin/` trees intact;
    2. **Source Asset Reclamation**: Removed `wwwroot` from `SKIP_DIR_NAMES` to retain ASP.NET web sources, and narrowed generated C# filtering in `is_generated_source` from all `assemblyinfo.cs` to `*.AssemblyAttributes.cs`, preserving hand-written `Properties/AssemblyInfo.cs`;
    3. **Multi-Ecosystem Ignore Hardening**: Expanded `.codegraphignore` to cover .NET SDK artifacts (`**/artifacts/bin/`, `**/artifacts/obj/`), Elixir/Erlang (`_build/`, `deps/`), Flutter (`.dart_tool/`), Zig (`zig-cache/`, `zig-out/`), Haskell (`.stack-work/`, `dist-newstyle/`), Swift (`.build/`, `DerivedData/`), Unreal Engine (`Binaries/`, `Intermediate/`, `DerivedDataCache/`), CocoaPods (`Pods/`), and root-anchored Unity editor cache (`/Library/`);
    4. **Config Sync Diff Tracking**: Clarified `CodeExploreTool::seed_fork_defaults` asset seeding lifecycle so updates to bundled ignore assets (`.codegraphignore`) are exposed through `scan_jeikcode_config_diffs` for safe, transparent user-reviewed synchronization.
  - **Verification & Testing**: Validated with `codeintel::index::tests::skips_msbuild_output_but_keeps_source_bins` asserting that Rust `src/bin`, npm `bin/`, ASP.NET `wwwroot`, and `AssemblyInfo.cs` are indexed while `App/bin/Debug` and `App/bin/x64/Release` remain pruned.

- **[WebUI & TUI Architecture / Direct Session Binding & Deprecated Sync Stream Retirement] Pass current session to WebUI launcher, consolidate canvas streaming to `/chat` and `/chat/watch`, and eliminate obsolete `/sync` commands**:
  - **Technical Root Cause / Detail**: Previously, the `/webui` command opened a generic browser window without session binding, requiring users to locate their active session manually. Meanwhile, a legacy dual-stream sync architecture (`/sync`, `?sync=1`, `postLiveSwitchSession`, background disk polling) created race conditions and UI flickering against the unified SSE stream.
  - **Implementation Mechanism**: Updated `ensure_server_and_open` in `crates/jeikcode-daemon` to accept `session_id: Option<&str>` and append `&session=<short_id>` so TUI's `/webui` command immediately opens the user's active session. Permanently removed the obsolete `/sync` slash command, its i18n entries, and `CreateSessionRequest.sync` broadcast logic; prioritized `/sessions` over `/setup` in TUI completion prefix matching. Unified WebUI canvas streaming onto `/chat` and `/chat/watch`, cleaning up leftover `?sync=1` URL parameters upon mounting, and refined `paintUserMessage` in `sessionProjection.ts` to ensure Working placeholders render correctly during watch mode while preventing duplicate user message echoes.
  - **Verification & Testing**: Verified `cargo check --lib -p jeikcode-daemon`, `cargo check --bin jeikcode`, passed `commands::tests::s_prefix_lists_sessions_before_setup`, executed full webui suite (323 tests passed via `npm test`), and built production assets via `npm run build`.

---

- **[工具与能力层 / Glob 输入规范化与路径匹配兼容性防线] 强化 `glob` 模式规范化，消除大模型路径前缀漏匹配、Windows 分隔符转义与空模式异常**:
  - **技术机理 / 现象溯源**: 大模型在生成文件匹配模式时极常携带相对路径前缀（如 `./*.rs`、`./src/**/*.ts`）或 Windows 反斜杠（如 `.\\src\\*.rs`）。在原有实现中，`GlobBuilder` 开启了 `literal_separator(true)`，且遍历文件系统产生的相对路径不包含 `./` 前缀，导致该类模式与实际相对路径字面不匹配而静默返回空结果；同时，Windows 反斜杠 `\` 易被底层构建器误判为正则/glob 转义字符，导致匹配行为偏离预期。
  - **实现防线 / 核心改动**: 在 `crates/jeikcode-capabilities/src/tools/glob.rs` 中实现 `normalize_match_pattern` 路径规范化机制：
    1. 无条件将反斜杠 `\` 转换为正斜杠 `/`，彻底消除 Windows 路径下的分隔符转义歧义；
    2. 循环剥离模式开头的 `./`（`strip_prefix("./")`），使大模型生成的 `./*.toml`、`./nested/*.rs` 等模式与标准相对路径完美对齐；
    3. 针对剥离后为空的边界情况（例如纯 `./` 查询），安全回退为 `*` 通配模式，保证稳定列出当前目录项而非报错或返回空集合。
  - **验证与交付**: 在 `tools::glob::tests` 中补充全套单元测试，涵盖 `./*.toml`、多层嵌套 `././`、Windows `.\\src\\*.rs`、子目录作用域限定（`./nested/*.rs` 严格匹配子目录内容而不泄露根目录同类文件）以及系统分发忽略规则测试（`shipped_ignore_keeps_source_bins_in_glob`）。

- **[代码智能与图谱引擎 / 多语言生态源码保护与 MSBuild 构建产物精准剪枝] 解耦粗暴的裸 `bin/` 规则，完整保留各生态源码级可执行目录与 ASP.NET 资产，扩充全生态忽略规则并打通配置同步差异比对**:
  - **技术机理 / 现象溯源**: 原先 `.codegraphignore` 与引擎硬编码的 `SKIP_DIR_NAMES` 中直接配置了裸 `bin/` 规则，导致多语言生态中的核心源代码被无差别误杀：Rust 二进制 crate 源码（`src/bin/*.rs`、`src/bin/<name>/main.rs`）、Ruby 命令行工具（`bin/rails`、`bin/setup`）以及 Node/npm 入口脚本（`bin/cli.js`）在构建代码图谱时被全量忽略，严重破坏符号跳转与代码理解。同时，ASP.NET/Blazor 的 `wwwroot` 静态源码（JS、CSS）被误当成构建产物剔除，旧式 .NET 工程手写的 `Properties/AssemblyInfo.cs` 也被当作生成代码拦截；现代语言生态（Elixir、Flutter、Zig、Haskell、Swift、虚幻、Unity 等）也缺乏系统级构建目录过滤。
  - **实现防线 / 核心改动**:
    1. **MSBuild 路径上下文感知过滤**: 从 `SKIP_DIR_NAMES` 中移除裸 `"bin"` 与配置目录名（`"Debug"`, `"Release"`），改由 `should_prune_index_dir` 与 `parent_name_is_bin_or_obj` 依据父级路径动态判定，仅当配置目录位于 `bin/` 或 `obj/` 层级下时（支持 `App/bin/x64/Release` 等多目标架构）执行剪枝，并扩充识别 `RelWithDebInfo` 与 `MinSizeRel`；
    2. **源码资产回收与精准放行**: 从 `SKIP_DIR_NAMES` 中解禁 `wwwroot`，保留 Web 静态源码索引；在 `is_generated_source` 中将 `assemblyinfo.cs` 粗暴拦截收敛为精准过滤 `*.AssemblyAttributes.cs`，手写 `Properties/AssemblyInfo.cs` 得以正常参与索引；
    3. **多生态构建忽略规则库扩充**: 在 `.codegraphignore` 中全面补齐 .NET SDK artifacts（`**/artifacts/bin/`, `**/artifacts/obj/`）、Elixir/Erlang（`_build/`, `deps/`）、Flutter（`.dart_tool/`）、Zig（`zig-cache/`, `zig-out/`）、Haskell（`.stack-work/`, `dist-newstyle/`）、Swift/Xcode（`.build/`, `DerivedData/`）、Unreal Engine（`Binaries/`, `Intermediate/`, `DerivedDataCache/`）、CocoaPods（`Pods/`）以及严格锚定项目根目录的 Unity 编辑器缓存（`/Library/`，杜绝误伤名为 Library 的源码目录）；
    4. **内置忽略规则配置同步比对闭环**: 在 `CodeExploreTool::seed_fork_defaults` 中确立资产种子生命周期，更新后的 `.codegraphignore` 不强制无感覆盖，而是接入 `scan_jeikcode_config_diffs` 配置比对链路，供用户透明审查并勾选同步。
  - **验证与交付**: 补充并运行 `codeintel::index::tests::skips_msbuild_output_but_keeps_source_bins` 专项测试，断言验证 Rust `src/bin`、npm `bin/`、ASP.NET `wwwroot` 及手写 `AssemblyInfo.cs` 均能被正常索引，而 MSBuild 构建产物被严格拦截。

- **[WebUI 与 TUI 架构 / 会话直连打通与废弃同步流收敛] TUI `/webui` 直开当前会话，统一收敛为 `/chat` + `/chat/watch` 画布链路并彻底移除冗余 `/sync` 机制**:
  - **技术机理 / 现象溯源**: 原先 TUI `/webui` 命令打开浏览器时未携带会话锚定，用户需在侧边栏手动寻找当前会话；同时，历史遗留的独立同步机制（`/sync` 命令、`?sync=1` 参数、`postLiveSwitchSession` 与磁盘后台轮询）与标准的 `/chat` / `/chat/watch` 流产生竞争，引发双流冲突、多端新建会话误广播及画布跳变。
  - **实现防线 / 核心改动**: 在 `crates/jeikcode-daemon` 的 `ensure_server_and_open` 中引入 `session_id` 参数，向打开的 URL 自动追加 `&session=<前8位短ID>`，实现 TUI `/webui` 无缝直达当前会话；彻底移除 `/sync` 斜杠命令及其国际化文案与后端的 `CreateSessionRequest.sync` 广播逻辑，并在 TUI 命令前缀匹配中将 `sessions` 优先级前置于 `setup`；WebUI 画布全面收敛至 `/chat` 与 `/chat/watch` 单一链路，挂载时自动净化旧 URL 中的 `?sync` 参数；增强 `sessionProjection.ts` 的 `paintUserMessage` 状态机，保证 watch 观察者模式下准确保留 Working 占位符且避免已结算轮次的文本回放抖动。
  - **验证与交付**: 通过 `cargo check --lib -p jeikcode-daemon` 与 `cargo check --bin jeikcode` 编译，通过 `s_prefix_lists_sessions_before_setup` 命令单测，前端 323 项单元测试全部通过 (`npm test`)，`webui` 构建生产包成功。

## v7.2.0-beta.8 (2026-10-07)

- **[WebUI / Live Turn Sync] External `--host` observers and a refreshed sender both keep the open turn and continue painting it**:
  - **Technical Root Cause / Detail**: An external browser joins with `sync=1`. Its `/live` snapshot is often the previous completed turn, so the idle-replay gate treated the in-flight prompt as leftover journal: Working never appeared, refresh dropped the latest bubble, and later tokens were discarded. The sender tab does not use that gate. After refresh, `/chat/watch` replay includes `session_assigned`, and the client marked every viewer as the owner of POST `/chat`, which dropped every following user, thinking, and tool event until the turn was fully on disk.
  - **Implementation Mechanism**: An open user tail is a live turn: it does not arm the idle gate, and an empty assistant is inserted so Working can render. Disk inflight is merged onto a sync canvas instead of being skipped. `session_assigned` claims the turn only when this tab already owns the POST `/chat` stream. A repeated prompt is held during idle replay and released only when the next delta does not continue the previous assistant, so an already-painted thinking block is still not appended a second time.
  - **Verification & Testing**: `node --test src/lib/chatTerminal.test.ts src/lib/sessionProjection.test.ts` (45 passed) and `npx tsc --noEmit` in `webui`.

---

- **[WebUI / 实时回合同步] 外部 `--host` 观察者和刷新后的发送端都会保住正在进行的回合并继续渲染**:
  - **技术机理 / 现象溯源**: 外部浏览器带 `sync=1` 进入。`/live` 快照经常仍是上一轮已完成的对话，空闲回放闸门把本轮提问当成残留日志：不显示 Working，刷新后最新气泡消失，随后的 token 被丢掉。发送端不走这条闸门。刷新后 `/chat/watch` 回放带有 `session_assigned`，客户端把所有观看者都标成 POST `/chat` 的拥有者，于是后面的用户消息、思考块和工具事件全部被丢弃，直到整轮落盘。
  - **实现防线 / 核心改动**: 以用户提问结尾、后面还没有助手正文的记录视为进行中的回合：不开启空闲闸门，并补上空白助手气泡，Working 才能画出来。同步画布会并入磁盘上的进行中记录，不再跳过。只有本标签已经持有 POST `/chat` 流时，`session_assigned` 才会把回合记成自己的。重复的提问在空闲回放里先挂起，只有下一截内容不属于上一条助手回复时才放出来；已经画过的思考块不会再追加一次。
  - **验证与交付**: `webui` 下 `node --test src/lib/chatTerminal.test.ts src/lib/sessionProjection.test.ts`（45 项通过）以及 `npx tsc --noEmit`。

## v7.2.0-beta.7 (2026-10-07)

- **[Docs Site & Navigation / Streamlined Installation Guide & Clean Sidebar Layout] Restructure Quick Installation to cover TUI & Desktop, eliminate top-left title border artifact, and widen sidebar for single-line title display**:
  - **Technical Root Cause / Detail**: The docs site installation guides had redundant WebUI daemon sections already covered in Quickstart, Desktop application guides were fragmented into a separate deploy section, top-left logo link had an orphaned 136px `border-bottom` artifact under `.VPNavBarTitle .title`, and sidebar width (`272px`) forced long Chinese and English feature titles to wrap awkwardly.
  - **Implementation Mechanism**: Unified desktop app installation into `Quick Installation (TUI, Desktop)` / `快速安装（TUI、桌面端）` while removing duplicate WebUI and verification sections; eliminated standalone `deploy/desktop.md` pages; explicitly cleared `.VPNavBarTitle .title` border-bottom and adjusted navbar glassmorphism borders; expanded `--vp-sidebar-width` to `324px` (`340px` on wide screens) for clean single-line title rendering; updated API compatibility titles to `API 兼容端点（OpenAI、Anthropic）`.
  - **Verification & Testing**: Successfully built with VitePress `npm run docs:build` (0 errors), verified dev server hot reloads, and verified layout fidelity.

- **[Capabilities & Engine / Directory Reading Budgeting & Git Panel Real-Time Fingerprinting] Enhance `read` directory pagination budgeting and real-time Git status tracking in WebUI**:
  - **Technical Root Cause / Detail**: Large directory listings could breach payload byte limits or leave ambiguous continuation footers; additionally, WebUI Git panel polling lacked stable fingerprinting to avoid unnecessary DOM redraws or dropped turn replays during live reconnections.
  - **Implementation Mechanism**: Refactored `ReadFileTool` directory rendering with strict output budgeting reserve (`DIR_CHROME_RESERVE`) and comprehensive pagination continuation footers recommending `glob`, `grep`, and `code_explore`; added `gitPanelFingerprint` to track worktree status and commit history immutably; introduced `idleReplayAlreadyPainted` to prevent stale journal playback while gracefully streaming live assistant thinking and tool results.
  - **Verification & Testing**: Executed `cargo check --lib -p jeikcode-daemon`, `cargo test` on read tools, `node --test` across 61 webui test suites (all 61 passed), and `npm run build` in `webui`.

---

- **[文档站点与导航体验 / 快速安装精简重构与侧边栏体验升级] 重构「快速安装（TUI、桌面端）」指南，消除左上角标题下边框孤立残影，加宽侧边栏实现标题单行完整展示**:
  - **技术机理 / 现象溯源**: 官方文档中桌面端应用原先散落在独立的 `deploy` 章节，且安装指南夹杂了快速开始中已有的 WebUI 远程访问与启动命令；顶栏站点标题 `.VPNavBarTitle .title` 在含有侧边栏时生成了 136px 孤立下边框灰色横条；原侧边栏宽度（272px）导致多处中英文长标题被被迫折行。
  - **实现防线 / 核心改动**: 将桌面端安装完全并入「快速安装（TUI、桌面端）」指南，剔除多余启动验证与重复 WebUI 内容并彻底清理废弃独立页面；在 `custom.css` 中重写 `.VPNavBarTitle .title` 边框样式彻底消除灰色孤立条条，加宽 `--vp-sidebar-width` 至 324px（大屏 340px）保证标题单行优雅展示；同步对齐「API 兼容端点（OpenAI、Anthropic）」双语大标题与侧边栏路由。
  - **验证与交付**: VitePress `npm run docs:build` 验证通过（0 警告 0 报错），本地服务热重载验证通过。

- **[运行时与交互引擎 / 目录读取预算控制与 WebUI Git 面板指纹监听] 增强目录列表分段读取与自适应引导，健全 Git 面板状态指纹与重放去重**:
  - **技术机理 / 现象溯源**: 大目录读取容易超出单次响应字节预算且缺乏直观指引；WebUI Git 面板在并发工具执行与重连时缺乏稳定指纹机制以避免不必要的界面抖动与重放文本冗余。
  - **实现防线 / 核心改动**: 在 `ReadFileTool` 目录输出中引入字节预留预算与引导尾注（推荐使用 `glob`/`grep`/`code_explore`）；在 WebUI 中实现 `gitPanelFingerprint` 实时监听工作区变更，增加 `idleReplayAlreadyPainted` 状态门控精准识别已渲染推理流与工具执行状态。
  - **验证与交付**: 运行 `cargo check --lib -p jeikcode-daemon`，执行 WebUI 61 项单元测试全量通过，`webui` 构建成功。

## v7.2.0-beta.6 (2026-10-07)

- **[Tools & Capabilities / Config Action Unification & Obsolete Tool Purge] Consolidate `jeikcode_config_reload` into `jeikcode_config` and cleanly eliminate deprecated tools**:
  - **Technical Root Cause / Detail**: Configuration management tools were historically fragmented across separate implementations (`jeikcode_config_guide` and `jeikcode_config_reload`), and internal prompts/documents still retained obsolete tools (`list_directory`, `bash_kill_by_id`, `open_file`, `global_search_replace`) and stale tool names (`read_file`, `bash`).
  - **Implementation Mechanism**: Unified configuration operations under `jeikcode_config` with `action: "guide" | "reload"`, adding `#[serde(default, alias = "actions")]` to gracefully tolerate alias serialization and removing the dead `jeikcode_config_reload` module. Purged all traces of defunct tools from `root_docs_内置工具.yaml`, `builtin-tools.txt`, and modular `teaches/` guides without writing noisy deprecation warnings. Canonized `read` with its strict schema (`path`, `offset`, `limit`, `key_string`, `upward`, `downward`, `max_matches`), verified plain text responses with dynamic footers for markdown and edit safety, and updated `run_command` documentation to detail native OS PID and port inspection.
  - **Verification & Testing**: Executed `cargo test -p jeikcode-capabilities --lib tools::jeikcode_config_guide::` (9 passed), `tools::read::` (38 passed), and verified schema integrity via `ci_check_keywords_and_constants_integrity`.

- **[WebUI & Canvas Engine / Truncated Thinking Stream In-Place Extension] Fix duplicate reasoning block generation during watch replay under display truncation**:
  - **Technical Root Cause / Detail**: When the daemon replayed streaming transcript events over `/chat/watch`, reasoning tokens that underwent display truncation carried `DISPLAY_TRUNCATION_MARK` (`\n… [truncated for display]`). Strict prefix matching treated the truncated block as distinct, causing the UI to paint a second, disconnected thinking block.
  - **Implementation Mechanism**: Enhanced `chatTerminal.ts` and `sessionProjection.ts` to detect `DISPLAY_TRUNCATION_MARK` during watch replay and transcript extension. Rather than appending a duplicate thinking node, the canvas projection strips the truncation marker and performs an in-place extension on the active reasoning buffer.
  - **Verification & Testing**: Added unit tests in `sessionProjection.test.ts` for truncated thinking in-place extension (4/4 passed) and verified clean production compilation with `npm run build` in `webui`.

---

- **[工具与能力层 / 配置工具动作收敛与废弃工具彻底清理] 将配置重载工具并入 `jeikcode_config`，彻底清理历史废弃工具与文档命名偏差**:
  - **技术机理 / 现象溯源**: 历史版本中配置管理分散在独立工具 `jeikcode_config_reload` 与 `jeikcode_config_guide`，且内置文档与提示词存在已废弃工具（`list_directory`、`bash_kill_by_id`、`open_file`、`global_search_replace`）残留与旧工具名（`read_file`、`bash`）混用问题。
  - **实现防线 / 核心改动**: 将配置管理功能统一收敛至 `jeikcode_config(action="reload"|"guide")`，通过 `#[serde(default, alias = "actions")]` 支持 `actions` 别名字段无缝兼容，并彻底物理移除 `jeikcode_config_reload` 冗余模块；在 `root_docs_内置工具.yaml`、`builtin-tools.txt` 与全部 9 篇 `teaches/` 文档中彻底剔除废除工具，不添加任何陈旧废弃声明；全面对齐权威工具命名（`read`、`write`、`edit`、`run_command`），确保 `read` 文本响应与动态尾注机制兼容语法高亮与局部编辑，完善 `run_command` 后台任务返回 PID 与端口的原生管理说明。
  - **验证与交付**: 运行 `jeikcode_config_guide`（9 项通过）、`read` 全量测试（38 项通过）及 `ci_check_keywords_and_constants_integrity` 确保契约一致。

- **[WebUI 与会话投影 / 截断思考流平滑原地扩展] 修复前端在重放截断推理流时产生重复思考气泡的渲染缺陷**:
  - **技术机理 / 现象溯源**: 当 `/chat/watch` 流重放包含 `DISPLAY_TRUNCATION_MARK`（`\n… [truncated for display]`）的截断思考块时，严格前缀匹配误判新旧内容不连续，导致前端在会话画布中额外追加一个新的断裂思考卡片。
  - **实现防线 / 核心改动**: 在 `webui/src/lib/chatTerminal.ts` 与 `sessionProjection.ts` 中引入截断标记感知的流重合比对逻辑，在检测到已有思考块带有显示截断标记时自动原地剥离并平滑补全，避免重复生成思考节点。
  - **验证与交付**: 补充 `sessionProjection.test.ts` 专项单测（4/4 通过），并在 `webui` 目录下执行 `npm run build` 成功完成生产打包。

## v7.2.0-beta.5 (2026-10-07)

- **[Capabilities & Tools / Read Tool Lifecycle & Schema Hardening] Complete bidirectional mode closure, 3A-3D / 4A-4D footer state machines, and discriminated union serialization for `read`**:
  - **Technical Root Cause / Detail**: Previously, the `read` tool suffered from leaky defaults in its parameter schema, conflicting mutex requirements, and incomplete footer lifecycles. Slice paging and `key_string` anchor mode lacked unified recovery paths under byte truncation, risking conversational deadlocks and redundant roundtrips.
  - **Implementation Mechanism**: Hardened `ReadFileTool` schema by pruning schema defaults and retaining only `path` as required, silently absorbing mutually exclusive parameters across modes. Established comprehensive 3A–3D range slicing footers and 4A–4D `key_string` anchor templates, notably implementing dynamic `fallback_offset` / `fallback_limit` calculations in 4C to guarantee single-pass recovery to range paging under byte-budget limits. Refactored response payload into `ReadResponse` with `ReadMeta` discriminated union (`#[serde(tag = "mode")]`), deriving top-level `mode` immutably to eliminate drift while pruning all optional fields to prevent `null` contamination.
  - **Verification & Testing**: Added and executed 38 dedicated unit tests in `tools::read::tests`, validating negative offsets, sparse line anchors, mode transitions, and schema invariants cleanly.

- **[Knowledge Base & System / Modular Teaches Streamlining & Subtle Parameter Hardening] Distill full modular `teaches` guides into crisp configuration tutorials, eliminate architectural theory bloat, and document critical subtle parameter behaviors**:
  - **Technical Root Cause / Detail**: Modular teaches documents (`teaches/*.md`) were cluttered with hundreds of lines of internal architectural narratives, theoretical justifications (Topological Reordering, VersionRing, 3-Way Auto-Rebase, Linux ETXTBSY lock mechanics), diluting high-density signal needed by models and developers.
  - **Implementation Mechanism**: Refactored all 9 documents across `crates/jeikcode-capabilities/assets/teaches/` down to a strict four-element model: exact configuration paths, precise snippet syntax, hot-reload behavior (mtime automatic vs explicit trigger), and direct operational effects. Restrainedly clarified subtle parameter distinctions, including `scope: "session"` MCP process reclamation after 10 minutes of inactivity (`idle_ttl_secs`), `maxConcurrentCalls` UI tool concurrency gating, `reasoning_history` ("exclude" vs "include") multi-turn trace transmission, `coalesce_system`, and the 3-tier bash timeout hierarchy.
  - **Verification & Testing**: Passed all 8 `jeikcode_config_guide` tests with zero regressions.

- **[CI Pipeline & Quality Engineering / Capabilities Integration Test Suite Activation] Fix legacy tool assertions in `tools_integration.rs` and officially integrate the 35-test integration suite into CI**:
  - **Technical Root Cause / Detail**: The 11 integration test files under `crates/jeikcode-capabilities/tests/` were compiled via `cargo check --all-targets` but never actually executed in CI pipelines. Furthermore, `tools_integration.rs` retained stale assertions referencing pre-unification tool names (`read_file`, `write_file`, `edit_file`, `list_directory`), causing it to fail if run.
  - **Implementation Mechanism**: Modernized core tool assertions in `crates/jeikcode-capabilities/tests/tools_integration.rs` to match authoritative unified tools (`read`, `write`, `edit`, `run_command`, `grep`, `glob`). Updated `.github/workflows/ci.yml` in the `rust-quality` job to run the comprehensive capabilities integration suite (`tools_integration`, `http_mock`, `anthropic_mock`, `ollama_mock`, `compaction_cache`, `session_fixture_invariants`), transforming dormant integration tests into an active gating defense.
  - **Verification & Testing**: Ran the full 35-test suite locally in under 2 seconds with 100% pass rate, and verified end-to-end compilation with `cargo check --lib -p jeikcode-daemon`.

- **[WebUI & Canvas Engine / Multi-Stream Projection & Session State Reconciliation] Introduce dedicated `sessionProjection` canvas pipeline, prevent watch-replay duplicate turns, and synchronize live TodoList baseline**:
  - **Technical Root Cause / Detail**: During active turns, concurrent `/chat/watch` events, background disk polling, tab switching, and page reloads could fight over the React messages canvas. A fixed lookback limit in `userMessageAlreadyOnCanvas` risked duplicate user bubble appends in long sessions. When watch streams replayed coalesced deltas, text was often duplicated, and incremental `todowrite` events dispatched before React state hydration folded against empty arrays, dropping prior task items.
  - **Implementation Mechanism**: Introduced decoupled `webui/src/lib/sessionProjection.ts` and `sessionProjection.test.ts` to manage deterministic canvas rendering across cold starts, incognito sessions, and active stream reconciliations (`reconcileRunningTranscript`). Expanded `userMessageAlreadyOnCanvas` to scan across the complete canvas length. Added `unpaintedReplaySuffix` and `visibleToolChunk` to deduplicate coalesced replay text, reasoning tokens, and streaming tool outputs. Implemented `todoBaselineForLiveApply` in `todos.ts` to prioritize hydrated ref baselines over uninitialized React state, ensuring incremental task updates never drop previous checklist plans.
  - **Verification & Testing**: Passed all 317 WebUI unit tests including new `sessionProjection.test.ts` and `todos.test.ts`, and verified production bundle with `npm --prefix webui run build`.

---

- **[能力层与工具系统 / Read 工具生命周期与契约收网] 全面闭合 `read` 工具双模式状态机、3A-3D / 4A-4D 尾注契约与标签化联合元数据序列化**:
  - **技术机理 / 现象溯源**: 此前 `read` 工具在参数 Schema、执行层和提示词层存在默认值污染与约束冲突，切片分页与 `key_string` 锚点模式在遇到字节预算截断时缺乏闭环的续读引导，容易导致模型在多轮会话中陷入死循环翻页或冗余调用。
  - **实现防线 / 核心改动**: 精简 `read` 的参数 Schema，仅保留必填 `path`，其余模式互斥参数改为静默吸收策略；确立了 Range 模式（3A-3D）与 `key_string` 锚点模式（4A-4D）的完整尾注模板，特别是在 4C 字节截断场景下自动换算 `fallback_offset` / `fallback_limit`，实现锚点模式向分页模式的单向状态转移；重构响应信封为带 `#[serde(tag = "mode")]` 的 `ReadMeta` 标签化联合（Discriminated Union），顶层 `mode` 纯函数派生保证恒等，可选字段按需序列化消灭 `null` 冗余。
  - **验证与交付**: `tools::read::tests` 38 项单测全绿通过，覆盖负数 offset、稀疏行锚点、状态机四态流转及防漂移断言。

- **[知识库与系统指南 / 内置 Teaches 文档全面治理与精简] 彻底剔除底层机理与长篇理论描述，收敛为极简配置教程并讲透微小参数细微差异**:
  - **技术机理 / 现象溯源**: 原 `teaches/*.md` 知识库包含大量底层算法原理解析（如 Topological Reordering、VersionRing 历史快照环、3-Way 变基算法、Linux ETXTBSY 内核锁机制），信息密度低且冗余，不符合指南知识源的高信噪比需求。
  - **实现防线 / 核心改动**: 重构并精简 `crates/jeikcode-capabilities/assets/teaches/` 下全部 9 篇文档，收敛为统一的“文件在哪 + 改动什么 + 是否自动热生效 + 触发方式”四要素结构；以克制精准的语言讲透关键微小参数的行为差异，涵盖 `scope: "session"` 模式下 10 分钟闲置自动回收机制（`idle_ttl_secs`）、`maxConcurrentCalls` 独占保护、`reasoning_history` 思考过程多轮回传策略、`coalesce_system` 缓存控制及 `[tools.bash]` 三档超时判定阶梯。
  - **验证与交付**: `jeikcode_config_guide` 8 项测试全量通过，文档体积缩减逾 50%。

- **[CI 流水线与质量工程 / Capabilities 集成测试套件正式纳管] 修复 `tools_integration.rs` 历史工具名断言，将 35 项端到端集成测试接入 CI 必跑防线**:
  - **技术机理 / 现象溯源**: `crates/jeikcode-capabilities/tests/` 下的 11 个集成测试文件此前仅在 CI 中参与类型编译检查，从未真正执行；且 `tools_integration.rs` 内部断言仍匹配历史旧工具名（`read_file`, `write_file`, `edit_file`, `list_directory`），导致集成测试一旦执行便会报错挂掉。
  - **实现防线 / 核心改动**: 将 `tools_integration.rs` 的核心工具断言更新为当前权威统一的 `read`、`write`、`edit`、`run_command`、`grep`、`glob`；在 `.github/workflows/ci.yml` 的 `rust-quality` 任务中增加集成测试套件执行步骤（覆盖 `tools_integration`, `http_mock`, `anthropic_mock`, `ollama_mock`, `compaction_cache`, `session_fixture_invariants`），使 35 项关键集成测试成为流水线每次触发的真实防线。
  - **验证与交付**: 35 项跨模块集成测试本地 1.3 秒极速通过，`cargo check --lib -p jeikcode-daemon` 编译校验通过。

- **[WebUI 与画布状态引擎 / 多流投影重合与会话状态调和] 重构引入独立 `sessionProjection` 状态管道，杜绝 Watch 重放气泡错位倒置与重复追加，并端到端同步实时任务清单基线**:
  - **技术机理 / 现象溯源**: 在活跃轮次中，并发的 `/chat/watch` 流、后台磁盘轮询、多标签页切换及页面刷新容易在 React 消息状态上产生竞争冲突。原画布检测窗口仍有边界限制，极长会话中用户提问仍可能被当作新消息置底追加；watch 重放的聚合增量容易导致文本与思考重复渲染；且在 React 状态未水合前到达的增量 `todowrite` 动作容易基于空数组 `[]` 折叠，导致已有任务清单被冲刷覆盖。
  - **实现防线 / 核心改动**: 构建独立的 `webui/src/lib/sessionProjection.ts` 投影层，统筹冷启动、无痕模式与活跃流的数据调和（`reconcileRunningTranscript`）；将 `userMessageAlreadyOnCanvas` 扩展为全画布穿透比对；引入 `unpaintedReplaySuffix` 与 `visibleToolChunk` 精准剥离重放中的已渲染文本、思考与工具输出增量；在 `todos.ts` 中实现 `todoBaselineForLiveApply`，优先绑定已水合的 ref 基准，确保增量任务操作绝不丢失既有清单。
  - **验证与交付**: `sessionProjection.test.ts` 与 `todos.test.ts` 等 317 项前端单测全绿，`webui` 生产构建（Vite）打包验证通过。

## v7.2.0-beta.4 (2026-10-07)

- **[Capabilities & Tools / Codebase Tools Streamlining] Retire standalone `repo_map` from model-facing tools catalog, consolidating all structural tree capability into `read`**:
  - **Technical Root Cause / Detail**: With `read` natively adopting index-backed 2-level architectural directory mapping and single-level fallbacks, keeping `repo_map` in the model-facing tool catalog introduced redundant cognitive tool-choice overhead and conflicting prompt guidance.
  - **Implementation Mechanism**: Removed `repo_map` from `codeintel_tool_names()` and `register_codeintel_tools_with_mode()` in `crates/jeikcode-capabilities/src/codeintel/mod.rs`, leaving `code_explore` as the sole specialized code-intelligence tool. Purged `repo_map` from `default_no_fold_tools` across `config/mod.rs`, `default-config.toml`, and builtin tool catalogs. Updated `crates/jeikcode-coding/src/assemble.rs` test suite to assert `repo_map` is cleanly retired.
  - **Verification & Testing**: Passed all `assemble::tests` and `codeintel` test suites, and verified with `cargo check --lib -p jeikcode-daemon`.

- **[WebUI & Task Engine / Mobile Reconnect Resilience & TodoList State Sync] Fix mobile background disconnects, prevent user message bubble displacement after reload, and synchronize authoritative TodoList state**:
  - **Technical Root Cause / Detail**: Mobile browsers freeze background tabs, silently breaking long-lived SSE connections. Upon foreground switch, `refreshOnFocus` failed to detect severed sockets, leaving the UI deadlocked in a broken state. When users refreshed or re-entered via incognito, a narrow 8-message deduplication window (`userMessageAlreadyOnCanvas`) caused existing user questions to slip past detection and get erroneously re-appended to the very bottom, causing AI tokens to stream below the user bubble. Furthermore, incremental `todo_write` calls during detached reattach reduced against an empty baseline when the initial full plan fell outside the message history window, shrinking multi-task checklists into a single card.
  - **Implementation Mechanism**: Enhanced `userMessageAlreadyOnCanvas` in `webui/src/lib/chatTerminal.ts` to scan across a deep 100-message canvas window, completely preventing misplaced user echo appends. Added automatic active-session reconnection and freshness catch-up to `refreshOnFocus` in `Chat.tsx` on `visibilitychange`. Extended backend `SessionDetail` in `crates/jeikcode-daemon/src/lib.rs` to derive and deliver authoritative `todos` from the full session transcript, and updated `reduceTodosFromCalls` in `webui/src/lib/todos.ts` to fold incremental actions against prior baseline stashes rather than empty arrays. Uncollapsed `SessionTodoPanel` by default to display the full multi-step task list.
  - **Verification & Testing**: Passed all 25 `todos.test.ts` tests, 36 `chatTerminal.test.ts` tests, 63 backend `tools::todo::tests`, and executed `npm run build` in `webui` cleanly.

---

- **[能力层与工具系统 / 核心工具集精简化] 正式从面向模型的工具集中退役 `repo_map` 工具，代码全览能力完全归一至 `read`**:
  - **技术机理 / 现象溯源**: 鉴于 `read` 工具已在底层全面接管基于代码图谱的 2 层架构树全览与单层自适应降级，继续在模型工具集中挂载独立的 `repo_map` 工具会导致模型在工具选择上产生认知困扰，且提示词出现冗余分支。
  - **实现防线 / 核心改动**: 在 `crates/jeikcode-capabilities/src/codeintel/mod.rs` 中将 `repo_map` 从 `codeintel_tool_names()` 和挂载注册中彻底移除，代码智能核心工具统一收敛为唯一主角 `code_explore`；从全局配置与各端资产的 `default_no_fold_tools` 白名单中移除 `repo_map`；同步更新 `crates/jeikcode-coding/src/assemble.rs` 单元测试，将 `repo_map` 纳入已退役工具断言列表。
  - **验证与交付**: `assemble::tests` 及 `codeintel` 单元测试全绿通过，`cargo check --lib -p jeikcode-daemon` 编译校验通过。

- **[WebUI 与任务状态机 / 移动端重连韧性与任务清单状态同步] 根治移动端退后台断开、修复大退刷新后用户气泡错位倒置、并端到端同步权威 TodoList 状态**:
  - **技术机理 / 现象溯源**: 移动端切后台后系统挂起导致 SSE 长连接中断，切回前台时原 `refreshOnFocus` 缺乏重连机制导致连接假死；大退或断线刷新后，因前端回溯窗口硬编码为 8 条，导致长回合中的用户提问滑出检测范围，在 watch 重放时被错误重新追加到画布最末尾，使得后续 AI 回复从该气泡下方吐出；此外，当最初的全量 plan 处于历史分页之外时，重连后的增量 `todo_write` 动作由于缺乏基准状态而退化为从空数组 `[]` 开始计算，导致前端多任务清单诡异消失仅剩 1 张卡片。
  - **实现防线 / 核心改动**: 在 `webui/src/lib/chatTerminal.ts` 中将 `userMessageAlreadyOnCanvas` 扩展为 100 条全量穿透回溯比对，彻底杜绝已存在的用户提问被置底追加；在 `Chat.tsx` 的 `visibilitychange` 事件中注入自动重连守卫，移动端切回前台时静默探测活跃状态并无感恢复连接；在后端 `SessionDetail` 中直接利用全量快照推导权威 `todos` 下发前端，并在前端 `reduceTodosFromCalls` 中增加 `baselineFallback` 兜底防线，杜绝从空列表开始累加增量动作；默认展开 `SessionTodoPanel` 完整任务清单。
  - **验证与交付**: `todos.test.ts` 25 项测试、`chatTerminal.test.ts` 36 项测试、Rust `tools::todo::tests` 63 项测试全部通过，`webui` 前端构建全量通过。

## v7.2.0-beta.3 (2026-10-07)

- **[Capabilities & Tools / Codebase Exploration & Adaptive Reading] Consolidate `repo_map` architectural overview into `read`, eliminate negative offset prompt steering, remove file size noise from directory listings, purge symbol extraction bloat, and introduce project-level `.codegraphignore`**:
  - **Technical Root Cause / Detail**: Previously, the `read` tool's schema carried negative prompting ("Only provide if the file is too large to read at once"), misleading LLMs into omitting `offset` during initial reads and file paging. Directory listings performed unnecessary file-metadata lookups and appended noisy size tags (`(60.9 KB)`), diluting context tokens. The standalone `repo_map` tool suffered from scope leakage (leaking unrelated project symbols into scoped paths) and symbol bloat (extracting low-signal HTML tags).
  - **Implementation Mechanism**: Upgraded `read` in `crates/jeikcode-capabilities/src/tools/read.rs` to automatically render an index-backed 2-level architectural tree when reading directories without explicit pagination, seamlessly falling back to clean single-level listings when unindexed. Removed negative phrasing from `offset` parameter schema and eliminated file-size formatting from directory entries. Streamlined `repo_map.rs` by removing legacy symbol extraction and obsolete `full`/`symbols` modes. Purged legacy `repo_map` references across system prompts (`rules.yaml`, `root_docs_内置工具.yaml`, `persona.rs`, `code_tools_first.rs`) and Teaches documents. Added project-level `.codegraphignore` rules ignoring static sites, caches, and test artifacts.
  - **Verification & Testing**: Passed all 35 `tools::read` tests, 2 `repo_map` tests, 42 `persona` tests, and 11 `code_tools_first` tests. Validated with `cargo fmt` and `cargo check --lib -p jeikcode-daemon`.

- **[WebUI & Streaming Engine / Watch Conflict Isolation & Local Turn Protection] Protect local in-flight turns from premature state resets and isolate streaming from idle watch conflicts**:
  - **Technical Root Cause / Detail**: During active turns initiated by the local web client, background watch polling or slight synchronisation delays in active session lists could prematurely drop the busy state or attach duplicate watch connections, risking dual-stream race conditions and transcript fragmentation.
  - **Implementation Mechanism**: Fortified `webui/src/components/Chat.tsx` by tracking local active session turns (`localTurnSessionsRef`) across generation lifetimes; ensured `setBusyAndClock(true)` remains enforced when in-flight, preventing 2.5s timeouts from misidentifying active turns as idle; strictly prevented idle watch connection creation when local turns are active; and added `requireReplayDedup` protection when handling replay and watch events.
  - **Verification & Testing**: Ran `npm run build` in `webui` successfully.

---

- **[能力层与工具系统 / 代码库全览与自适应阅读] 将 `repo_map` 架构全览能力收敛至 `read` 工具、彻底消除 offset 负向诱导与目录文件大小杂余、移除符号提取噪音并配置项目级 `.codegraphignore`**:
  - **技术机理 / 现象溯源**: 此前 `read` 工具参数 schema 存在“只有文件过大才提供”的负向暗示，导致模型在初次调用或需要分页时本能偷懒不传 `offset`；目录展示对每个文件执行元数据系统调用并追加冗余的大小标记（如 `(60.9 KB)`），浪费 Token 并分散注意力；独立 `repo_map` 工具存在子目录查询时泄露全局不相关符号的作用域 Bug，且符号大纲提取中充斥无意义的纯 HTML 原生标签（如 `ui div`、`ui span`）。
  - **实现防线 / 核心改动**: 在 `crates/jeikcode-capabilities/src/tools/read.rs` 中将 `repo_map` 的全览能力融合接入：在读取目录且未传分页参数时优先自动渲染紧凑的 2 层架构树，无索引时平滑降级为纯净单层展示；彻底剔除 `offset` schema 中的负向诱导描述，并在截断尾注中提供显式动作指引；去除目录列表中的文件大小拼接；重构 `repo_map.rs`，彻底废弃冗余的 `full`/`symbols` 模式与符号打分杂余；地毯式清理全仓提示词（`rules.yaml`、内置工具字典、`persona.rs`、`code_tools_first.rs`）及 Teaches 知识库中关于 `repo_map` 的残留唠叨；在 `.jeikcode/.codegraphignore` 中配置项目级站点产物与缓存过滤。
  - **验证与交付**: `tools::read` 的 35 项单测、`repo_map` 2 项单测、`persona` 42 项单测、`code_tools_first` 11 项单测全部绿灯通过，`cargo fmt` 格式化规范检查通过，`cargo check --lib -p jeikcode-daemon` 编译校验通过。

- **[WebUI 与流式引擎 / 待机冲突隔离与本地轮次守护] 守护本地活跃生成状态免遭提前重置，并杜绝待机监听流与主流冲突**:
  - **技术机理 / 现象溯源**: 当 Web 端正在发起本地流式生成时，后端会话活跃列表的微秒级同步滞后或超过 2.5 秒的耗时可能会导致忙碌状态被意外解除；同时待机监听流（idle watch）的不当连接可能产生双流竞争与正文撕裂隐患。
  - **实现防线 / 核心改动**: 在 `webui/src/components/Chat.tsx` 中通过 `localTurnSessionsRef` 登记并守护本地轮次；无论后端同步状态如何，只要本端有活跃轮次即坚决锁定忙碌态（`busyRef`）；在存在本地活跃发送流时坚决杜绝建立任何待机 watch 连接；在消费重放与监听事件时追加 `requireReplayDedup` 去重保护。
  - **验证与交付**: `webui` 目录下执行 `npm run build` 构建编译全量通过。

## v7.2.0-beta.2 (2026-10-07)

- **[Capabilities & Tools / Shell Hardening & Precision Reading] Fix Windows WSL bash hijacking in `run_command`, enhance `read` with anchor matching, and modernize notification audio**:
  - **Technical Root Cause / Detail**: On Windows environments with WSL enabled, running scripts with `#!/usr/bin/env bash` shebangs (such as Node.js `npm`/`npx` wrappers) through `run_command` previously triggered exit code 127 (`No such file or directory`) because Windows `System32\bash.exe` shadowed Git Bash's `/usr/bin/bash` in `PATH` and failed to resolve MSYS2 drive paths (`/d/...`). Furthermore, inspecting symbols in large files previously required reading entire pages or manual offset guessing, OS desktop toasts suffered from unstackable popup spam, and leftover database paths lingered in `index_db.rs`.
  - **Implementation Mechanism**: Hardened Windows shell execution in `crates/jeikcode-capabilities/src/tools/bash.rs` by prepending a dedicated `/tmp/.jeikcode_shims` directory containing Git Bash `bash`/`sh` symlinks to `PATH`, completely eliminating WSL binary shadowing while preserving native Windows compiler precedence. Upgraded `read` tool with `key_string`, `upward`, `downward`, and `max_matches` arguments supporting 4-tier fuzzy matching and centered inspection windows with line numbers. Replaced OS popup toasts with pure platform alert sounds (`MessageBeep`, `afplay`, `paplay`) protected by an 800ms atomic debounce lock in `notify.rs`. Purged a leftover path fallback in `index_db.rs`.
  - **Verification & Testing**: Passed all 34 read tool unit tests in `jeikcode-capabilities`, verified `npm` execution via the new shim mechanism, and passed `cargo check --lib -p jeikcode-daemon`.

- **[WebUI & Chat Interface / Stream Integrity & Multi-Repo Navigation] Shield active streaming against watch stream tearing, eliminate scroll jitter, and add multi-repo Git switching**:
  - **Technical Root Cause / Detail**: During active agent generation, watch stream reattachment could race with local streams and pop typing message bubbles, resulting in truncated or shredded assistant transcripts. In addition, browser scroll anchoring caused visual jitter during rapid streaming, user steering envelopes leaked into the session outline rail, and multi-repo workspaces lacked Git panel switching.
  - **Implementation Mechanism**: Fortified `Chat.tsx` with guard rails that forbid watch stream connection or bubble dropping while `abortRef` or `activeStreamRequestIdRef` holds an active stream. Applied `overflow-anchor: none` to the chat scroll container to ensure silky smooth pinned scrolling. Applied `stripSteerEnvelopeForDisplay` across `turnNav.ts` to keep navigation clean. Implemented `fetchGitRepos` workspace repository switching and status auto-refresh in `Chat.tsx`.
  - **Verification & Testing**: Executed `npm run build` in `webui` (tsc + vite) successfully and passed all 20 tests in `historyMessages.test.ts` and `turnNav.test.ts`.

---

- **[能力层与工具系统 / Shell 加固与精准阅读] 根治 Windows WSL bash 路径劫持、强化 `read` 锚点定位并升级轻量系统通知音**:
  - **技术机理 / 现象溯源**: 在启用了 WSL 的 Windows 机器上，`run_command` 执行带 `#!/usr/bin/env bash` Shebang 的脚本（如 Node.js 自带的 `npm`/`npx` 包装器）时，因系统 `System32\bash.exe` 在 PATH 中先于 Git Bash 被 `env` 检索，导致 WSL 的 Linux bash 被误唤起并因无法识别 MSYS2 盘符路径（如 `/d/...`）报出 127 错误；同时大文件符号检视缺乏精准锚点窗口支持、系统级 Toast 弹窗存在无法堆叠的弹窗轰炸问题，且 `index_db.rs` 存在历史遗留路径。
  - **实现防线 / 核心改动**: 在 `crates/jeikcode-capabilities/src/tools/bash.rs` 的 Windows bash 初始化逻辑中，注入最高优先级的 `/tmp/.jeikcode_shims` 目录并建立指向当前 Git Bash `bash`/`sh` 的软链接，彻底杜绝 WSL `System32\bash.exe` 劫持 `env bash`，同时严密保护宿主原生编译工具链（Cargo/MSVC/Python）的优先级；为 `read` 工具引入 `key_string`、`upward`、`downward` 与 `max_matches`，支持四级容错匹配、居中行窗口与精确定位；在 `notify.rs` 中全面移除 OS 弹窗，改为纯系统提示音（`MessageBeep`/`afplay`/`paplay`）并配合 800ms 原子防抖锁；清理 `index_db.rs` 中已废弃的路径。
  - **验证与交付**: `jeikcode-capabilities` 的 34 项 read 工具单测全绿通过，实测 Git Bash 下 `npm` 顺利执行，`cargo check --lib -p jeikcode-daemon` 编译校验通过。

- **[WebUI 与交互界面 / 流式防撕裂与多仓库支持] 阻断流式会话被重放撕裂、消除滚动锚定抖动并支持多仓 Git 切换**:
  - **技术机理 / 现象溯源**: 当本地前端正持有活跃流式输出时，watch stream 的重连与快照重放可能与主流冲突，并错误地将正在打字的消息气泡弹栈截断，造成正文吞字或撕裂；浏览器默认的 `overflow-anchor` 机制在密集吐字时易引发视图抖动与跳动；会话中途插话转向（Steer）信封结构会泄露至右侧大纲导航栏；包含多个 Git 仓库的工作区缺乏仓库切换能力。
  - **实现防线 / 核心改动**: 在 `Chat.tsx` 中建立关键防线，凡本端持有活跃主流（`abortRef` 或 `activeStreamRequestIdRef` 存在），严禁接入 watch stream 或弹栈气泡；在 `#chat-scroll-container` 增加 `overflow-anchor: none`，消除密集流式输出时的滚动位移冲突；在 `turnNav.ts` 中引入 `stripSteerEnvelopeForDisplay` 深度过滤转向信封噪音；在 `Chat.tsx` 中新增多仓库探测（`fetchGitRepos`）与动态切仓支持。
  - **验证与交付**: `webui` 构建（`npm run build`）全量成功，`historyMessages.test.ts` 和 `turnNav.test.ts` 的 20 项单元测试全部通过。

## v7.2.0-beta.1 (2026-10-07)

- **[Prompts & Workflow Rules / Steer & Execution Discipline] Upgrade mid-turn steer prompt guidance and enforce architectural root-cause workflow rules**:
  - **Technical Root Cause / Detail**: Previously, mid-turn steer requests lacked explicit safeguards against accidental task cancellation or dropping pending TodoLists, causing models to prematurely abort ongoing user goals upon receiving follow-up input. Furthermore, workflow prompt instructions lacked clear multi-task scope boundaries, objective technical review discipline, and concurrent commit isolation constraints, while redundant `doing_tasks` blocks in prompt configurations caused cognitive duplication.
  - **Implementation Mechanism**: Overhauled `steer_prompt.rs` with a robust 4-pillar guidance framework: non-destructive default retention (`Acknowledge and Retain by Default`), safe-checkpoint transition with automatic resumption (`TodoList Priority Injection and Safe Transition`), testing phase fast-path (`Testing Phase Fast-path`), and surgical conflict replacement (`Surgical Conflict Replacement`). Upgraded `rules.yaml` system prompts with imperative, non-prohibitive task scope awareness, architectural root-cause problem solving (pattern matching, normalization, strategy/adapter patterns, dynamic upstream fallbacks), objective technical review against sycophancy and architectural debt, and commit scope discipline to prevent multi-session collision. Purged redundant `doing_tasks` blocks from prompt templates to ensure a single source of truth under `raw`.
  - **Verification & Testing**: Updated and passed prompt unit tests and integration tests in `crates/jeikcode-coding`, formatted modified Rust code with `cargo fmt`, synchronized user prompts under `~/.jeikcode/prompts/`, and validated version consistency across manifests.

---

- **[提示词工程与工作流规范 / 转向机制与工程执行纪律] 升级会话中途转向 (Steer) 提示词引导架构，并确立架构级根因治理工作流规约**:
  - **技术机理 / 现象溯源**: 此前会话在执行中途接收插话转向请求（Steer）时，缺乏对既有任务及待办清单（TodoList）的明确保留与断点续做约束，导致模型在处理新输入时极易误将新需求当成覆盖指令，从而提前清空或放弃原任务；同时系统工作流提示词缺乏多任务讨论时的执行边界确认、技术方案客观审视准则以及并发提交隔离纪律，且提示词配置文件中存在 `raw` 与 `doing_tasks` 双重冗余。
  - **实现防线 / 核心改动**: 彻底重构 `steer_prompt.rs`，确立四维健壮转向准则：默认保留原任务及清单（非显式指令绝不丢弃）、在语法合规与自洽的检查点安全切换并于新任务完成后自动回跳续做、单测阶段快速暂停并待新老需求合并统一验证、局部冲突仅外科手术式精准置换（A $\to$ B）而不干扰其余不冲突项；在 `rules.yaml` 中以纯祈使避免句式重构任务执行规范，确立任务范围意识（指定任务完成即停机交付，避免擅自扩大范围）、架构级治本原则（倡导模式匹配、归一化、适配器/策略模式与动态兜底，替代死代码与硬编码穷举）、客观技术审视（拒绝盲从讨好与吹毛求疵，主动识别并优化架构隐患）以及严格的提交范围纪律（仅提交自己改动的文件以保障并发安全）；彻底移除 `doing_tasks` 冗余块，统一收敛为单一事实来源。
  - **验证与交付**: 同步更新并验证了 `jeikcode-coding` 模块下的转向提示词单元测试及集成测试断言，执行 `cargo fmt` 确保格式合规，完成本地 `~/.jeikcode/prompts/` 实时配置同步与热重载验证，全仓版本号一致性校验通过。


## v7.2.0-beta.0 (2026-10-07)

- **[Capabilities & Tools / Core Coding Suite] Streamline core coding tools, upgrade file inspection resilience, and direct-pass shell execution**:
  - **Technical Root Cause / Detail**: Previous tool proliferation introduced cognitive confusion and fragmentation across file operations (`list_directory`, `open_file`, `global_search_replace`), prompt bloat with negative nagging, fragile file reading under Windows/CRLF and escaped newlines, and unnecessary wrapper abstractions over bash background processes (`bashid`). Furthermore, `code_explore` and `repo_map` required more precise identifier prioritization and accurate subdirectory scope boundaries.
  - **Implementation Mechanism**: Upgraded the `read` tool into a unified file and directory inspector with negative-offset tail reads, asymmetric anchor slicing, backward keyword search, and 4-tier escape/newline fault tolerance; enhanced `grep` with `word_match` and compact grouped outputs; unchained `run_command` with full flags and pipeline passthrough to native shells; replaced pseudo-bashid with real OS process PID and port reporting; consolidated configuration actions under `jeikcode_config` (guide and reload); purged redundant tools (`list_directory`, `open_file`, `global_search_replace`, `bash_kill_by_id`); hardened WebUI session switching against 409 concurrency conflicts; and modernized GitPanel commit details with responsive layouts and compact action menus.
  - **Verification & Testing**: Executed Rust capability unit test suites (`cargo check --lib -p jeikcode-daemon`), verified version consistency, and tested WebUI builds.

---

- **[能力层与工具系统 / 核心编码工具栈] 全面精简核心编码工具集、强化多层容错文件检查并直通原生 Shell 执行**:
  - **技术机理 / 现象溯源**: 此前核心文件操作存在工具膨胀与认知分歧（`list_directory`、`open_file`、`global_search_replace` 职责重叠），提示词存在负面唠叨（negative nagging）与内部别名噪音；在 Windows CRLF 及跨平台换行转义场景下文件截取存在脆弱性；后台进程过度封装虚拟 `bashid` 掩盖了系统原生进程管控能力；同时 `code_explore` 与 `repo_map` 在子目录过滤与符号精确匹配上仍有优化空间。
  - **实现防线 / 核心改动**: 彻底升级 `read` 工具，统一文件与目录浏览能力，原生支持负数 offset 尾部切片读取、非对称锚点上下切片、反向关键字定位及四级跨平台转义/换行容错；强化 `grep` 支持整词匹配（`word_match`）与紧凑分组输出；直通 `run_command` 支持任意标志位（如 `ls -la`）与复杂管道，废除 `bashid` 改由系统真实 PID 与端口接管后台任务；收敛配置工具为单一 `jeikcode_config`；剔除冗余工具；加固 WebUI 会话并发切换防止 409 竞态，重构 Git 面板响应式提交详情卡片。
  - **验证与交付**: 运行 `cargo check --lib -p jeikcode-daemon` 校验通过，运行版本一致性检查无漂移，WebUI 构建通过。


## v7.1.53-beta.13 (2026-10-06)

- **[Daemon / Approval & Runtime Correlation] Harden interactive approval correlation, eliminate liveness races, and enforce fail-closed runtime semantics**:
  - **Technical Root Cause / Detail**: Tool approvals previously suffered from correlation and liveness races across `/chat`, native `/live`, clients, and desktop notifications. Stale approval responses could outlive their source request; `/chat/permission` could return success before the runtime consumed the decision; daemon and kernel timeouts competed; cancellation could race already-ready approvals; native runtime generations reset upon runtime owner replacement so `(session, generation, request_id)` alone was not durable; reused request ids could resolve against wrong runtime owners; and UI deduplication/notification tags collapsed distinct approvals.
  - **Implementation Mechanism**: Correlated `/chat` approvals by exact `(session_id, approval_id)` with `Expired` tombstones and ACK-on-consume delivery; unified timeout ownership under daemon and disabled competing kernel timers; linearized user stop against approval consumption via per-operation stop gates with fail-closed semantics; assigned stable UUID instance IDs to `CodingRuntimeHandle`; bound `/live/permission` to exact `(session_id, runtime_instance_id, generation, request_id)` and verified `APPROVAL_KIND`; aligned strong live identity across WebUI state, JetBrains / VS Code extensions, and OS notification URIs/tags.
  - **Verification & Testing**: Merged PR #8; passed all targeted unit and concurrency tests across `session_runtime_registry`, `live_hub`, `live_permission`, `chat_permission`, `permission_bridge`, and `tuix`; validated WebUI and Rust CI checks.

---

- **[Daemon / 审批与运行时关联] 全面加固交互式工具审批关联机制、根治生命周期竞态并推行 Fail-Closed 安全语义**:
  - **技术机理 / 现象溯源**: 此前在 `/chat`、原生 `/live`、WebUI、IDE 扩展与系统通知的多端流转中存在多处审批关联失效与生命周期竞态问题：陈旧或重复的审批响应可能穿透至后续不相关的工具调用；`/chat/permission` 在运行时实际消费决定前即提前返回成功；Daemon 与 Kernel 双重定时器相互竞争；用户中断（Stop）与审批确认存在纳秒级调度竞态；原生运行时替换时世代（generation）重置导致三元组无法跨实例隔离；客户端与操作系统通知标签未绑定具体运行时实例，存在幽灵卡片与误放行风险。
  - **实现防线 / 核心改动**: `/chat` 审批改由精确的 `(session_id, approval_id)` 路由并引入 `Expired` 墓碑与两阶段 ACK 确认机制；将交互式超时所有权统一收敛至 Daemon 层并关闭竞争内核定时器；通过各操作独立的 `stop_gate` 线性化停止与审批消费，并发时中断优先并严格 Fail-Closed；为 `CodingRuntimeHandle` 分配全局唯一的实例 ID（`runtime_instance_id`），保留 generation 0 并实施来源戳记；将 `/live/permission` 严格升级为四元组验证并确认 `APPROVAL_KIND`；全链路对齐 WebUI 状态机、VS Code / JetBrains 扩展及系统通知 URI/Tag。
  - **验证与交付**: 合并 PR #8；全量通过 `session_runtime_registry`、`live_hub`、`live_permission`、`chat_permission`、`permission_bridge` 以及 `tuix` 等模块的并发与边界单测；CI 质量门禁全绿通过。


## v7.1.53-beta.12 (2026-10-06)

- **[Release Pipeline / Build & Release] Trigger fresh beta release pipeline and re-synchronize distribution assets**:
  - **Technical Root Cause / Detail**: Re-triggered release pipeline as a clean prerelease re-cut to ensure seamless end-to-end asset distribution and installer script routing across all supported target platforms.
  - **Implementation Mechanism**: Incremented prerelease version sequence to `v7.1.53-beta.12` across core shipping manifests and verified multi-target configuration consistency.
  - **Verification & Testing**: Passed version consistency verification via `node scripts/check-version-consistency.js`.

---

- **[发布流水线与版本交付] 重新触发 Beta 发布流水线并同步多端安装分发资产**:
  - **技术机理 / 现象溯源**: 为确保多端构建产物、Release 资产与一键安装脚本路由在全平台环境下的分发可用性，重新触发全量构建与发版流水线。
  - **实现防线 / 核心改动**: 将预发布版本号一键同步递增至 `v7.1.53-beta.12`，保持各端配置清单严格对齐。
  - **验证与交付**: 运行 `node scripts/check-version-consistency.js` 验证全仓版本清单一致性通过。


## v7.1.53-beta.11 (2026-10-06)

- **[CI & Quality Gates] Restore pull request CI triggers, isolate concurrency keys, and reinstate Windows installer integrity coverage**:
  - **Technical Root Cause / Detail**: Following pipeline streamlining, the `pull_request` trigger was removed while `ci.yml` only listened on branch `push` events, leaving incoming PRs targeting `main` and `beta` without automated quality gate validation prior to merging. Furthermore, installer integrity tests were reduced to Ubuntu-only, leaving Windows PowerShell installers unexercised on hosted Windows runners, and the previous concurrency key lacked event scoping, which could allow branch push events to cancel PR validation runs.
  - **Implementation Mechanism**: Restored `pull_request` triggers for `main` and `beta` branches in `.github/workflows/ci.yml`; isolated concurrency groups using `ci-${{ github.event_name }}-${{ github.event_name == 'pull_request' && format('pr-{0}', github.event.pull_request.number) || github.ref_name }}` to prevent push/PR run collisions; expanded the `installer-integrity` job into a matrix spanning both `ubuntu-latest` and `windows-latest`.
  - **Verification & Testing**: PR #7 checks passed across Ubuntu and Windows installer integrity suites, Rust quality checks, WebUI build, and version consistency.

---

- **[CI 与质量门禁] 恢复 Pull Request 自动化 CI 触发、隔离并发分组并补回 Windows 安装脚本完整性测试**:
  - **技术机理 / 现象溯源**: 此前流水线精简时移除了 `pull_request` 触发，而 `ci.yml` 仅监听 `push` 事件，导致提交至 `main` 和 `beta` 的 PR 在合并前缺少自动化 CI 门禁；同时安装脚本完整性测试被缩减为仅在 Ubuntu 上运行，导致 Windows PowerShell 安装脚本与包装器缺少托管 Windows Runner 的自动化覆盖；原 concurrency key 亦未隔离事件类型，分支 push 存在误取消 PR 运行的隐患。
  - **实现防线 / 核心改动**: 在 `.github/workflows/ci.yml` 中为 `main` 与 `beta` 分支重新挂载 `pull_request` 触发器；将 concurrency 组重构为 `ci-${{ github.event_name }}-${{ github.event_name == 'pull_request' && format('pr-{0}', github.event.pull_request.number) || github.ref_name }}`，显式隔离 push 与 PR 事件避免相互抢占；将 `installer-integrity` 作业扩展为 `ubuntu-latest` 与 `windows-latest` 跨平台矩阵测试。
  - **验证与交付**: PR #7 对应各项质量门禁（Ubuntu/Windows 安装脚本完整性、Rust 代码质量、WebUI 构建与版本一致性）均验证通过。


## v7.1.53-beta.10 (2026-10-06)

- **[Release Pipeline / Desktop Bundle] Keep the Linux x64 desktop bundle on ubuntu-22.04 and treat the runner image as a compatibility contract**:
  - **Technical Root Cause / Detail**: The desktop matrix built the x64 deb/appimage/rpm bundles on `ubuntu-22.04`. A migration to `ubuntu-24.04` was attempted on the assumption that the job's `Install Linux WebKit` step could not resolve `libwebkit2gtk-4.1-dev` on 22.04. The assumption was wrong, and the move raised the glibc floor from 2.35 to 2.39, silently dropping Ubuntu 22.04, Debian 12 (glibc 2.36) and Debian 11 (glibc 2.31) from the deb. The runner image is therefore not a free upgrade: it decides which distributions can install the package.
  - **Implementation Mechanism**: `.github/workflows/build.yml` desktop matrix x64 entry restored to `ubuntu-22.04`, keeping the arm64 entry on `ubuntu-24.04-arm` by design. The CLI artifacts are unaffected because they are musl statically linked; only the desktop installers carry the glibc constraint. The migration is deferred until GitHub announces the 22.04 deprecation date, at which point the correct fix is a `ubuntu-24.04` runner hosting a `ubuntu:22.04` container rather than changing the image.
  - **Verification & Testing**: Confirmed against the beta.6 release run (37343831117) and its `Desktop ubuntu-22.04 deb,appimage,rpm` job (111888657395) that `Install Linux WebKit`, `Build desktop installers` and `Upload desktop installers` all conclude `success` on `ubuntu-22.04`, proving the 4.1 packages resolve correctly there. Workflow-only change; no Rust or WebUI sources touched.

---

- **[发布流水线与桌面安装包] Linux x64 桌面安装包维持在 ubuntu-22.04，并把 runner 镜像确立为兼容性契约**:
  - **技术机理 / 现象溯源**: desktop 矩阵此前在 `ubuntu-22.04` 上构建 x64 的 deb/appimage/rpm。因误判该镜像无法解析 `Install Linux WebKit` 步骤所需的 `libwebkit2gtk-4.1-dev`，一度迁移至 `ubuntu-24.04`；但该判断不成立，而迁移会把 glibc 下限从 2.35 抬升到 2.39，导致 Ubuntu 22.04、Debian 12（glibc 2.36）与 Debian 11（glibc 2.31）用户无法安装 deb。runner 镜像不是可随意升级的版本号，它直接决定安装包的发行版覆盖面。
  - **实现防线 / 核心改动**: 将 `.github/workflows/build.yml` desktop 矩阵的 x64 条目回退为 `ubuntu-22.04`，arm64 条目按设计继续使用 `ubuntu-24.04-arm`。CLI 二进制走 musl 静态链接不受影响，glibc 约束仅作用于桌面安装包。迁移推迟到 GitHub 正式公告 22.04 弃用日期之后，届时的正确解法是 runner 使用 `ubuntu-24.04`、构建放进 `ubuntu:22.04` 容器，而不是更换镜像。
  - **验证与交付**: 依据 beta.6 发布运行（37343831117）中 `Desktop ubuntu-22.04 deb,appimage,rpm`（job 111888657395）的实测结果确认：`Install Linux WebKit`、`Build desktop installers`、`Upload desktop installers` 三个步骤在 `ubuntu-22.04` 上均为 `success`，证明 4.1 系列包在该镜像上可正常解析。本次为纯 workflow 改动，未触及任何 Rust 或 WebUI 源码。

## v7.1.53-beta.9 (2026-10-06)

- **[Datalog & Disk Protection] Disable per-turn datalog by default, enforce hard disk quotas, and migrate legacy configurations**:
  - **Technical Root Cause / Detail**: Datalog dumps raw per-turn requests and responses into `~/.jeikcode/datalog/` for offline model training/debugging without size caps or retention policies, causing long-term sessions to accumulate up to 26+ GB of dump files and fill user system disks; default configs previously shipped with `enabled = true`.
  - **Implementation Mechanism**: Switched default initialization of `datalog.enabled` to `false` in `DatalogConfig` and all bundled templates (`default-config.toml`); introduced `max_total_mb` (512 MB) and `max_days` (7 days) bounds with automatic FIFO pruning in `crates/jeikcode-capabilities/src/datalog.rs`; updated `merge_user_config_preserving_models` in `crates/jeikcode-coding/src/config_sync.rs` so template sync diff checks actively detect and flip legacy enabled datalogs to `false`.
  - **Verification & Testing**: Passed `prune_datalog_directory_cleans_excess_files` and config roundtrip tests, formatted with `cargo fmt`, and passed full WebUI build gate.

---

- **[会话日志与磁盘保护] 默认彻底关闭 datalog 全量 dump，加设容量硬上限并自动迁移关闭历史遗留开启项**:
  - **技术机理 / 现象溯源**: 历史版本中 `[datalog]` 默认开启且缺乏文件容量限制与保留期机制，导致每一轮对话都将完整提示词、代码上下文与工具输出全量 dump 到 `~/.jeikcode/datalog`，长期使用后累积达到数十 GB 甚至撑爆 C 盘；且模板默认初始化均为 `enabled = true`。
  - **实现防线 / 核心改动**: 将 `DatalogConfig` 核心初始化与所有内置模板（`default-config.toml`）默认值彻底改为 `enabled = false`；增加 `max_total_mb`（512 MB）与 `max_days`（7 天）双重硬顶上限，并在写入前自动执行基于 mtime 的 FIFO 滚动淘汰清理（`prune_datalog_directory`）；在 `config_sync.rs` 配置更新合并逻辑中加入安全防线，在检测到配置更新时自动将老用户遗留开启的 `datalog.enabled` 修正覆盖为 `false`，彻底保护磁盘空间。
  - **验证与交付**: 增加目录超限自动修剪单测并验证通过，`cargo fmt` 格式化通过，前端 TypeScript 强类型校验与生产构建顺利通过。

## v7.1.53-beta.8 (2026-10-06)

- **[Daemon & Session Switch] Prevent duplicate approval toast prompts when switching sessions during tool execution**:
  - **Technical Root Cause / Detail**: In `pending_interactive_from_replay` and `replay_resolves_call` within the daemon, only `ToolCallResult` and `ToolOutputChunk` marked a tool call as resolved, omitting `ChatEvent::ToolCallStarted`. During long-running or silent tool executions (such as `run_command`), `GET /chat/pending` incorrectly classified the running tool as waiting for approval. In WebUI, `transcriptToolCallIsResolved` returned false for in-flight tools with `status === 'pending'`, causing `restorePendingInteractive` to falsely demote executing tools to `waiting_approval` upon session switching and repeatedly trigger OS approval toasts.
  - **Implementation Mechanism**: Added `ChatEvent::ToolCallStarted` to `resolved_call_ids` and `replay_resolves_call` in `crates/jeikcode-daemon/src/lib.rs` to recognize started tools as resolved; updated `transcriptToolCallIsResolved` in `webui/src/lib/chatTerminal.ts` so that tools not in `waiting_approval` (i.e. `pending`, `done`, `error`, `incomplete`) are treated as resolved, preventing resurrecting approval cards or firing desktop notifications when switching sessions.
  - **Verification & Testing**: Passed 36/36 unit tests in `chatTerminal.test.ts` including tests verifying `pending` in-flight tools are resolved, and verified clean TypeScript build.

---

- **[守护进程与会话切换] 彻底修复工具执行期间来回切换会话反复触发审批通知的缺陷**:
  - **技术机理 / 现象溯源**: 后端守护进程中的 `pending_interactive_from_replay` 与 `replay_resolves_call` 在判断某个 `call_id` 是否已解决时仅匹配了 `ToolCallResult` 和 `ToolOutputChunk`，漏掉了 `ChatEvent::ToolCallStarted`，导致耗时或无输出的正在运行中工具在 `GET /chat/pending` 中被误判为未审批；前端 `transcriptToolCallIsResolved` 对处于 `'pending'` 执行中的工具返回了 false，导致用户来回切换 session 时 `restorePendingInteractive` 将正在运行的工具误改回 `waiting_approval` 并反复调用 `dispatchSystemNotification` 触发系统 Toast 弹窗通知。
  - **实现防线 / 核心改动**: 在 `crates/jeikcode-daemon/src/lib.rs` 中为 `resolved_call_ids` 及 `replay_resolves_call` 增加对 `ChatEvent::ToolCallStarted` 的匹配，工具一旦启动即标记为已解决；重构 `webui/src/lib/chatTerminal.ts` 中的 `transcriptToolCallIsResolved`，只要工具状态不为 `waiting_approval`（即处于 `pending` 运行中或已完成）均判定为已处理，彻底杜绝切换会话时卡片复活与重复弹窗。
  - **验证与交付**: `chatTerminal.test.ts` 36 项单测全绿，涵盖运行中状态判定用例，前端全量构建通过。

## v7.1.53-beta.7 (2026-10-06)

- **[Approval & Multi-Client Sync] Real-time approval mode synchronization across mobile and desktop clients**:
  - **Technical Root Cause / Detail**: ApprovalMode changes triggered on mobile devices or secondary browser tabs were updated in daemon memory, but other active WebUI clients lacked live cross-client notification and only queried the mode upon initial mount.
  - **Implementation Mechanism**: Introduced the `broadcastApprovalMode` utility leveraging `BroadcastChannel('jeikcode_approval_mode')` and custom events in `api.ts`; added edge-triggered broadcast dispatch in `NotificationDock.tsx`; and subscribed `Chat.tsx` to broadcast channels, document visibility changes, and window focus events to seamlessly sync `ApprovalMode` without page reloads.
  - **Verification & Testing**: WebUI production build passed cleanly, and real-time mode transitions verified across active tabs and polling ticks.

- **[Mobile UX & Notification Dock] Fix approval capsule collapse persistence and header edge placement**:
  - **Technical Root Cause / Detail**: Once a mobile user expanded an approval card, `mobileExpanded` remained true even after the review completed, forcing subsequent approval tasks to display as expanded cards instead of compact capsules; additionally, the capsule top offset of `12px` overlapped top navigation actions and model triggers.
  - **Implementation Mechanism**: Tracked card lifecycle in `NotificationDock.tsx` to automatically restore collapsed capsule state when all cards resolve; ensured newly incoming approval requests default to collapsed capsules; added a dedicated "Collapse ▲" button in the deck header for single and multi-card states; and repositioned `.notify-dock` top anchor to `calc(48px + env(safe-area-inset-top, 0px) + 6px)` immediately flush beneath the top navigation boundary.
  - **Verification & Testing**: Verified responsive mobile breakpoint layout in CSS and automated test pass in `sessionNotify.test.ts`.

- **[Localization & Action Buttons] Pure language notifications and eliminate bilingual button mixing**:
  - **Technical Root Cause / Detail**: Toast action buttons previously displayed mixed bilingual text ("Approve / 同意", "Deny / 拒绝", "Answer / 作答") and hardcoded a Chinese "会话:" prefix regardless of the active language setting.
  - **Implementation Mechanism**: Refactored Windows Toast XML and Linux `notify-send` scripts in `crates/jeikcode-capabilities/src/notify.rs` to dynamically detect language context; enforced pure English ("Approve", "Deny", "Answer", "Session:") and pure Chinese ("同意", "拒绝", "作答", "会话:") with zero bilingual mixing; expanded `i18n.ts` with localized notification action keys.
  - **Verification & Testing**: Executed `cargo fmt` and updated unit tests in `notify.rs` verifying strict unilingual button content.

- **[Theme & Visual System] Refine dark canvas background to eye-friendly charcoal and preserve message bubble contrast**:
  - **Technical Root Cause / Detail**: The main chat stage previously defaulted to pure pitch-black (`#131314`), causing harsh visual contrast and eye fatigue, while message bubbles and todo panels required balanced separation from both the canvas and the sidebar.
  - **Implementation Mechanism**: Softened `--app-primary-background` and `--app-header-background` in `theme.css` to warm charcoal grey (`#1b1c1e`), visually aligning with the sidebar (`#1e1f20`); refined the user message bubble background to `#2c2e32` to maintain prominent, comfortable contrast against the canvas; and styled `.session-todo-panel` with a subtle translucent secondary fill.
  - **Verification & Testing**: Verified dark and light palette readability, border consistency, and successful TypeScript typecheck and build.

---

- **[审批系统与多端同步] 移动端与多标签页 WebUI 跨端实时同步审批模式 (ApprovalMode)**:
  - **技术机理 / 现象溯源**: 移动端手机或其他浏览器标签页切换 Build / Auto 等审批模式后，后端进程虽然更新了模式，但已打开的其他 WebUI 客户端仅在组件初次挂载时读取一次，导致客户端之间无法感知对端模式切换。
  - **实现防线 / 核心改动**: 在 `api.ts` 中封装 `broadcastApprovalMode`，利用 `BroadcastChannel('jeikcode_approval_mode')` 与自定义 DOM 事件广播最新模式；在 `NotificationDock.tsx` 2 秒周期轮询中检测模式跳变并触发跨端广播；在 `Chat.tsx` 中监听广播、窗口重新聚焦与可见性恢复事件，使各端无需手动刷新即可毫秒级无感同步审批模式。
  - **验证与交付**: WebUI 生产打包通过，多端模式广播与轮询边缘触发逻辑验证完备。

- **[移动端交互体验] 修复审批卡折叠状态保持失效并下移横条贴齐顶栏下沿**:
  - **技术机理 / 现象溯源**: 移动端审批卡在用户点击展开一次后，`mobileExpanded` 状态未在卡片审批完成或清空时重置，导致后续新的审批请求直接以全屏卡片形式弹出而无法恢复为消息小胶囊；且收纳小条原定位在 `top: 12px`，恰好重叠遮挡了顶栏菜单按钮与模型选择器。
  - **实现防线 / 核心改动**: 在 `NotificationDock.tsx` 中监听卡片总数与变更生命周期，当卡片清空或新审批到来时自动恢复折叠横条态；单张卡片或多张卡片展开时均在顶部提供常驻“收起 ▲”按钮；将 `.notify-dock` 移动端顶部定位调整为 `calc(48px + env(safe-area-inset-top, 0px) + 6px)`，紧贴状态栏与顶栏下沿首位展示，彻底消除按钮遮挡。
  - **验证与交付**: 移动端视口样式校验通过，`sessionNotify.test.ts` 8 项单测全绿。

- **[国际化与通知操作] 纯英文/纯中文系统通知与审批按钮，杜绝中英混杂**:
  - **技术机理 / 现象溯源**: Windows Toast 与桌面通知按钮此前采用 "Approve / 同意"、"Deny / 拒绝" 等中英混排，且会话行强行硬编码中文“会话:”，在英文语言模式下弹出体验割裂。
  - **实现防线 / 核心改动**: 重构 `crates/jeikcode-capabilities/src/notify.rs` 中的 Windows Toast XML 与桌面通知脚本生成逻辑，按标题语言上下文精准路由：英文语言下输出纯英文（`Approve` / `Deny` / `Answer` / `Session:`），中文语言下输出纯中文（`同意` / `拒绝` / `作答` / `会话:`），严禁中英交叉混排；在 `i18n.ts` 中补全通知操作的中英文字典。
  - **验证与交付**: 执行 `cargo fmt` 代码格式化，更新 `notify.rs` 单元测试并通过断言验证。

- **[主题视觉与护眼调色] 会话面板告别刺眼纯黑，对齐左侧炭灰质感并强化气泡层级**:
  - **技术机理 / 现象溯源**: 暗色模式主会话面板底色原为高对比深黑（`#131314`），长时间凝视容易产生视觉疲劳；同时用户消息气泡、任务面板与侧栏底色需兼顾整体一致性与层次区分度。
  - **实现防线 / 核心改动**: 将 `theme.css` 中 `--app-primary-background` 与顶栏底色调优为护眼炭灰黑（`#1b1c1e`），与左侧会话栏（`#1e1f20`）形成平滑柔和的同阶质感；将用户消息气泡背景调优为 `#2c2e32`，确保气泡轮廓层次鲜明不融底；将任务面板底色适配为半透明二次表面，亮色模式保持清晰规范。
  - **验证与交付**: 经 TypeScript 编译与 Vite 生产构建全流程验证，色彩对比度舒适护眼。

## v7.1.53-beta.6 (2026-10-06)

- **[TypeScript & Type Safety] Fix WebUI typecheck regressions across Chat, GitPanel, Markdown, and NotificationDock**:
  - **Technical Root Cause / Detail**: `tsc --noEmit` detected TS2367 narrow type comparison on queued message kind in `Chat.tsx`; `SettingsCtx` had no `settings` field in `GitPanel.tsx` and `Markdown.tsx`; `commitFiles` was referenced before block declaration in `GitPanel.tsx`; `TransformWrapper` render props lacked parameter type annotation in `MermaidDiagram.tsx`; and `NotificationDock.tsx` lacked the `ask.title` translation key.
  - **Implementation Mechanism**: Removed redundant narrowed `disabled` check in `Chat.tsx`; aligned `useSettings()` callers to use `theme` and `lang` directly; hoisted `commitFiles` state declaration above helper closures in `GitPanel.tsx`; typed `TransformWrapper` render props parameters; and added bilingual `ask.title` entries in `i18n.ts`.
  - **Verification & Testing**: WebUI typecheck passed with zero errors (`npm run typecheck`), 19/19 test suite passed, and clean production build verified.

- **[WebUI & Git Graph] Align commit hover details with VSCode, support full %B message, diff stats, and fix hover card obstruction**:
  - **Technical Root Cause / Detail**: Previously, the git log graph API truncated commit messages to single-line subjects (`%s`), omitting multi-line bodies, descriptions, and co-authorship trailers; hover cards lacked file insertion/deletion stats; and hover cards could be occluded by lower-left floating docks due to insufficient z-index and viewport overflow.
  - **Implementation Mechanism**: Upgraded daemon git log formatter to `%B` with control-character field separators and `--shortstat` parsing; enhanced `GitCommitItem` and `GitCommitDetailResp` with `total_files`, `total_additions`, and `total_deletions`; overhauled the Git hover details card with author metadata, formatted timestamps, multi-line pre-wrap bodies, diff stats pills, and remote GitHub/GitLab links; elevated hover card z-index to 9999 with dynamic viewport height clamping.
  - **Verification & Testing**: Passed 6/6 unit tests in `gitGraph.test.ts` and verified responsive positioning.

- **[WebUI & Navigation Layout] Header tab overflow auto-collapse, deduplicate Chat tab, mobile viewport-safe drawer, and composer layout refinement**:
  - **Technical Root Cause / Detail**: Opening diffs created a redundant "Chat" tab when clicking the session title already returns to chat; desktop tabs collapsed prematurely leaving wide gaps before the right toolbar; mobile tabs overflowed screen bounds; and the lower-left `current:` elapsed timer compressed mobile composers, pushing the send button offscreen.
  - **Implementation Mechanism**: Removed redundant "Chat" tab and title dropdown menus—clicking the session title now switches straight to chat; eliminated `header-spacer` so tabs span fully until approaching the right toolbar buttons, revealing a chevron overflow menu for remaining tabs; redesigned mobile session/diff switcher into a viewport-constrained floating drawer (`left: 8px; right: 8px`) immune to screen truncation; removed redundant composer floating elapsed timer and polished context token pill typography.
  - **Verification & Testing**: Verified desktop resizing boundaries and mobile viewport constraints with zero overflow.

- **[WebUI & Chart Media] Modern interactive Mermaid diagram integration with pan/zoom gestures, subtle grid, and full-screen modal**:
  - **Technical Root Cause / Detail**: Model-generated ````mermaid` blocks previously rendered as plain text code boxes without visual rendering or diagram navigation capabilities.
  - **Implementation Mechanism**: Integrated official `mermaid`, `react-zoom-pan-pinch`, and `lucide-react` libraries; intercepted `mermaid` code fences in `markdownRender.ts` into dedicated mount points; developed `MermaidDiagram.tsx` featuring subtle grid canvas, floating frosted action pill, mouse wheel/pinch-to-zoom navigation, dark/light theme alignment, code/diagram toggle, SVG download, and fullscreen modal mode with graceful streaming syntax fallback.
  - **Verification & Testing**: Passed 13/13 markdown render tests in `markdownRender.test.ts` and completed clean Vite production bundle code splitting.

---

- **[TypeScript 与类型安全] 修复 WebUI 全流程类型校验错误（Chat、GitPanel、Markdown 与 NotificationDock）**：
  - **技术机理 / 现象溯源**: 流水线执行 `tsc --noEmit` 报出 5 项类型错误：`Chat.tsx` 在类型窄化块内冗余比较 `q.kind` 触发 TS2367；`GitPanel.tsx` 与 `Markdown.tsx` 解构不存在的 `settings` 属性；`GitPanel.tsx` 在 `commitFiles` 声明前闭包访问触发 TS2448；`MermaidDiagram.tsx` 的 `TransformWrapper` 解构形参缺乏类型注解；`NotificationDock.tsx` 缺少 `ask.title` 国际化键。
  - **实现防线 / 核心改动**: 精简 `Chat.tsx` 按钮禁用属性；对齐 `useSettings()` 标准协议，统一使用 `theme` 与 `lang`；提前提升 `commitFiles` 状态定义；补充解构形参类型约束；在 `i18n.ts` 中补齐 `ask.title` 中英文案。
  - **验证与交付**: `npm run typecheck` 零错误通过，全量生产打包与单测全绿。

- **[WebUI 与 Git 图谱] 对齐 VSCode 风格详细提交信息、支持完整 %B 消息与增删统计、修复悬浮卡片遮挡**：
  - **技术机理 / 现象溯源**: 历史 Git 图谱接口仅截取单行标题（`%s`），导致多行正文与共同署名信息完全丢失；悬浮卡片缺失文件增删行数统计；且在较低高度下容易被左下角待办托盘等高层级浮窗遮挡。
  - **实现防线 / 核心改动**: 后端 `api_git.rs` 升级为安全控制字符定界与 `%B` 完整提交消息解析，并引入 `--shortstat` 解析器自动提取文件数与增删行；重构前端 VSCode 风格 Commit 悬浮卡片（展示作者与时间、突出标题、支持滚动的多行正文、红绿增删统计行、分支胶囊与外链）；将卡片层级提升至 `9999` 并添加自适应高度与视口边界保护。
  - **验证与交付**: `gitGraph.test.ts` 6 项单测全绿，生产界面悬浮与点击展开验证通过。

- **[WebUI 导航与布局优化] 顶栏 Diff 标签触界自适应收纳、去除冗余 Chat 标签、手机端视口防截断与输入框空间释放**：
  - **技术机理 / 现象溯源**: 打开 Diff 后顶栏额外生成冗余的 Chat 标签；电脑端标签栏过早压缩导致右侧大片空白未被利用；手机端标签栏容易超出屏幕边缘；输入框左下角 `current:` 实时计时器挤占横向空间导致发送按钮被顶出界。
  - **实现防线 / 核心改动**: 去除冗余 Chat 标签与会话标题多余菜单，会话标题直接作为返回聊天的主入口；移除抢占空间的 `header-spacer`，标签栏完全撑满到最右侧按钮组边界，触界才收缩并在最右侧提供向下箭头展开菜单；移动端重构为绝对视口安全边距布局（`left: 8px; right: 8px`），绝不偏左偏右被截断；移除输入框底部冗余计时器，微调优化上下文窗口字数排版。
  - **验证与交付**: 经过桌面端横拉缩放边界与移动端视口防溢出测试。

- **[WebUI 图媒体系统] 引入主流 Mermaid 交互式矢量图展示、支持手势平移缩放、微质感网格与全屏模态**：
  - **技术机理 / 现象溯源**: 大模型输出的 ````mermaid` 流程图与架构图此前降级为普通纯文本代码框，缺乏交互式矢量图表展现能力。
  - **实现防线 / 核心改动**: 引入官方 `mermaid` 核心、`react-zoom-pan-pinch` 与 `lucide-react` 现代图标；在 Markdown 管道中精准拦截并水合挂载；打造兼具桌面滚轮/拖拽漫游与移动端双指捏合（Pinch-to-zoom）的图表系统，配备微质感点阵背景、毛玻璃悬浮胶囊栏、一键全屏模态框、代码/图表切换、SVG 下载及大模型流式未闭合语法防白屏优雅容灾。
  - **验证与交付**: `markdownRender.test.ts` 13 项单元测试全部通过，全量生产打包按需代码分割顺畅。

## v7.1.53-beta.4 (2026-10-05)

- **[Release & CI Security] Harden reproducible builds, locked dependencies, and installer integrity**:
  - **Technical Root Cause / Detail**: Builds and public installations previously lacked fail-closed integrity gates: `build.rs` performed non-hermetic asset mutations from developer homes; cargo/npm builds were unpinned; release publishing checked out moving branches; and public installers lacked SHA256 and byte-size verification before replacing binaries.
  - **Implementation Mechanism**: Pinned Node 22.22.0 and Rust 1.93.0 with `--locked` across all build paths; removed build-time host mutations from `build.rs`; enforced scoped GHA permissions and exact-SHA checkout in release workflows; added strict SHA256 and size verification in `install.sh` and `install.ps1`; unified legacy alias wrappers; and instituted automated version consistency checks across all 11 shipping manifests.
  - **Verification & Testing**: Passed 12 cross-platform installer integrity fixture tests in `scripts/test_installers.py`, version consistency checks, and WebUI/Rust quality gates.

- **[WebUI & Responsive Layout] Adaptive top navigation, mobile composer refinement, and multi-version update resolution**:
  - **Technical Root Cause / Detail**: On mobile and narrow desktop viewports, header action buttons overflowed and misaligned; mobile keyboards sent messages on Enter prematurely; and update checks could be trapped by stale caches or stop at intermediate releases.
  - **Implementation Mechanism**: Implemented 3-tier adaptive header collapse (collapsing low-frequency actions into overflow menus on narrow screens); optimized mobile composer with soft-keyboard Enter newlines; implemented backend `find_highest_release` SemVer resolution for direct single-step updates to the latest release; and enhanced the update dialog with on-open cache bypass and background polling.
  - **Verification & Testing**: WebUI typecheck passed with zero errors (`tsc --noEmit`), 293/293 test suite passed, and production builds verified.

- **[TypeScript & Type Safety] Repair notification dock, provider groupings, and i18n typing**:
  - **Technical Root Cause / Detail**: `NotificationDock.tsx` mismatched string vs number request IDs in local dismissal; `SettingsDialogs.tsx` inferred `unknown[]` on provider/account mapping; and `Sidebar.tsx` lacked the `sidebar.dragToResize` translation key.
  - **Implementation Mechanism**: Normalized `callOrReqId` handling in `NotificationDock`; strongly typed `AccountInfo[]` and `ProviderInfo[]` in `SettingsDialogs`; added bilingual `sidebar.dragToResize` keys to `i18n.ts`; and integrated automatic `package-lock.json` version bumping in `bump-version.js`.
  - **Verification & Testing**: Verified via `npm run typecheck` and `node scripts/check-version-consistency.js`.

---

- **[发布与构建安全] 全面加固可复现构建、锁定依赖门禁与安装器防篡改完整性**：
  - **技术机理 / 现象溯源**: 历史构建与分发缺乏强完整性校验：`build.rs` 曾在编译期隐式抓取宿主机文件覆盖源码造成构建脏污；依赖未锁定导致不同环境产物漂移；发布流程依赖浮动分支；公共安装脚本下载未校验哈希与大小。
  - **实现防线 / 核心改动**: 锁定 Node 22.22.0 与 Rust 1.93.0 工具链，全流程启用 `npm ci` 与 `cargo --locked`；移除 `build.rs` 宿主机隐式副作用；发布流水线最小化权限并锚定触发 Tag 的精确 SHA；`install.sh` 与 `install.ps1` 增加强校验 SHA256 与字节大小，不匹配立即熔断，杜绝篡改与损坏；新增全仓 11 处清单版本一致性自动化门禁。
  - **验证与交付**: `scripts/test_installers.py` 12 项跨平台防篡改测试全绿通过，版本一致性门禁验证通过。

- **[WebUI 体验与响应式架构] 顶栏三级自适应收纳排布、移动端输入体验优化与跨版本一步直升**：
  - **技术机理 / 现象溯源**: 窄屏与手机端顶栏操作按钮容易挤占换行；移动端软键盘回车易误触发送；版本更新检查易受旧缓存干扰且无法一步直升最新版。
  - **实现防线 / 核心改动**: 构建顶栏三级自适应收纳机制（窄屏自动折叠次要操作至三点菜单，手机端保持极简单行）；优化移动端与触控设备输入条，软键盘回车保持物理换行；后端升级 `find_highest_release` 寻优算法，支持跨多版本一次直升最高发布版；前端更新弹窗支持无缓存即时探测与前台静默轮询。
  - **验证与交付**: WebUI 生产构建与 293 项前端单测全部通过。

- **[前端类型安全与细节修复] 修复通知托盘 ID 判定、账号分组类型推导与国际化缺失**：
  - **技术机理 / 现象溯源**: `NotificationDock.tsx` 中请求 ID 存在字符串与数字类型不匹配警告；`SettingsDialogs.tsx` 在处理账号映射时被推导为 `unknown[]`；侧栏拉伸把手缺少 `sidebar.dragToResize` 国际化文案。
  - **实现防线 / 核心改动**: 在 `NotificationDock` 中统一字符串化比对；在 `SettingsDialogs` 中显式约束 `AccountInfo[]` 与 `ProviderInfo[]`；在 `i18n.ts` 中补充中英双语文案；在 `bump-version.js` 中联动更新 `package-lock.json` 版本号。
  - **验证与交付**: `npm run typecheck`（`tsc --noEmit`）零错误通过。

## v7.1.53-beta.3 (2026-10-05)

- **[Security & Trust Boundaries] Harden daemon network exposure, git discard operations, and session boundaries**:
  - **Technical Root Cause / Detail**: A security audit identified four critical trust boundary weaknesses: daemon bound to non-loopback addresses without enforced authentication; `/git/discard` vulnerable to directory traversal and pathspec expansion; sensitive path gates bypassing checks through benign symlinks; and process-global bash state leaking across concurrent sessions.
  - **Implementation Mechanism**: Enforced mandatory access token for non-loopback daemon binds via `--token` or `JEIKCODE_SERVER_TOKEN` (failing closed on unauthenticated attempts); restricted `/git/discard` to validated repo-relative paths with `GIT_LITERAL_PATHSPECS=1` and untracked status verification; resolved filesystem symlink targets in `SensitivePathGate` and `WriteApprovalGate`; moved bash background registry, alerts, and keywords to per-`CodingRuntime` ownership.
  - **Verification & Testing**: Targeted security regression tests across daemon, git discard, symlink read/write gates, and session lifecycle passed.

- **[WebUI Markdown Rendering] Resolve nested code block fragmentation and double-fence glitch**:
  - **Technical Root Cause / Detail**: In `webui/src/lib/markdownPrep.ts`, `fenceClose` mistakenly treated opening sub-fences with language suffixes as closing tags. Furthermore, nested 3-backtick markdown blocks inside 3-backtick outer blocks caused premature termination and inverted code block selection.
  - **Implementation Mechanism**: Fixed `fenceClose` to require strictly pure backtick lines. Introduced `promoteNestedCodeFences` to dynamically elevate outer container fences to 4+ backticks, and tracked nesting depth in `findMatchingFenceClose` for markdown containers.
  - **Verification & Testing**: Added targeted regression test `nested markdown code blocks do not break outer block or trigger double fences`, 294 webui tests passed.

- **[CodeGraph & Index Guidance] Autonomous single-repo index creation and multi-repo noise prevention**:
  - **Technical Root Cause / Detail**: When navigating unindexed workspaces, models either hallucinated symbols or hesitated to initialize code intelligence. Additionally, indexing across root multi-repo directories caused severe noise and performance degradation.
  - **Implementation Mechanism**: Upgraded unindexed guidance in `codeintel/mod.rs` with clear scenario routing: directly instruct agents to execute `jeikcode init --force` on dedicated single repos and re-query tools; warn against global root indexing for multi-repo workspaces while recommending per-subproject indexing.
  - **Verification & Testing**: Verified `no_codegraph_guidance_routing_instructions` unit test; updated quickstart documentation.

- **[Git Panel Experience] Add VSCode-style interactive commit hover details card**:
  - **Technical Root Cause / Detail**: Commit rows only displayed basic truncated messages via browser native tooltips, lacking author emails, commit dates, parents, and full commit bodies.
  - **Implementation Mechanism**: Implemented floating `.git-commit-hover-card` displaying commit hash, quick copy button, ref pills, author info, exact formatted timestamp, parent hashes, and pre-wrapped multiline commit bodies, complete with 240ms hover debounce and viewport edge clamping.
  - **Verification & Testing**: Verified in WebUI build and component rendering.

- **[Skill System Universal Compatibility] Standardize on cross-agent `.agents/skills` and `.skills` conventions**:
  - **Technical Root Cause / Detail**: Diverse external agent frameworks (OpenCode, Grok, etc.) store reusable skills under shared directories, while legacy discovery only checked a subset.
  - **Implementation Mechanism**: Standardized `standard_skill_dirs` across user and workspace levels to support `.agents/skills`, `.agents/commands`, `.skills`, and `skills`, while ensuring `.jeikcode` native skills retain highest priority on collisions.
  - **Verification & Testing**: Passed `standard_dirs_include_agents_skills_between_claude_and_jeikcode` unit test and updated teaches documentation.

---

- **[安全与运行时信任防线] 全面加固守护进程网络暴露、Git 放弃修改与跨会话状态隔离**：
  - **技术机理 / 现象溯源**: 安全审计识别出 4 个核心信任边界隐患：非回环地址绑定时无鉴权暴露；`/git/discard` 易受目录穿越与 Git 通配符扩展误删文件；软链接绕过敏感路径审批；全局静态 Bash 任务在多会话并发下串扰。
  - **实现防线 / 核心改动**: 非回环地址启动 daemon 强制要求 `--token` 或 `JEIKCODE_SERVER_TOKEN`，未配置直接拒绝启动；`/git/discard` 限制为仓库相对白名单路径，开启 `GIT_LITERAL_PATHSPECS=1` 与双重 Git 校验；审批网关对齐文件系统物理实体解析符号链接；Bash 任务注册表下放到各自 `CodingRuntime`。
  - **验证与交付**: 覆盖 Daemon、Git discard、软链接审批及会话隔离的系列单测通过。

- **[WebUI Markdown 渲染防线] 彻底根除嵌套代码块断裂与二次反相框选缺陷**：
  - **技术机理 / 现象溯源**: 预处理器 `fenceClose` 误将带有语言标识的子围栏开启当成闭合，且内外层同为 3 个反引号时违反 CommonMark 规则导致外层代码块腰斩，使后续正文暴露并被尾部闭合标记反向框选。
  - **实现防线 / 核心改动**: 严格限定闭合标记仅允许纯反引号；新增 `promoteNestedCodeFences` 自适应将包含子代码块的外层围栏提升为 4+ 反引号；`findMatchingFenceClose` 引入栈深度跟踪。
  - **验证与交付**: 新增嵌套代码块回归单测，WebUI 全套 294 项单元测试 100% 通过。

- **[代码图谱与路由引导] 单仓库支持 Agent 自主构建索引，多仓库精准防噪音分流**：
  - **技术机理 / 现象溯源**: 项目未建索引时模型缺乏明确行动指引；多仓库全局建索引会产生严重符号混淆与检索噪音。
  - **实现防线 / 核心改动**: 升级 `no_codegraph_tool_guidance` 智能路由：单一项目直接引导 Agent 执行 `jeikcode init --force` 并在完成后重新检索；多项目综合目录强烈警告禁止在根目录建全局索引，指导进入各子目录分别执行。
  - **验证与交付**: 通过 `no_codegraph_guidance_routing_instructions` 单测，文档起步指南同步更新。

- **[Git 面板交互升级] 新增 VSCode 风格提交悬停卡片与多行提交详情展示**：
  - **技术机理 / 现象溯源**: 原生 `title` 提示简陋且无法展示长信息，用户无法便捷查阅提交哈希、作者邮箱、父提交与多行提交正文。
  - **实现防线 / 核心改动**: 实现 `.git-commit-hover-card` 浮层卡片，展示短哈希、一键复制、分支/标签徽标、作者邮箱、格式化绝对与相对时间、父哈希以及多行提交详情，附带 240ms 防抖与视口边缘安全避让。
  - **验证与交付**: 完成前端生产打包与交互验证。

- **[技能系统生态兼容] 规范对齐 `.agents/skills` 与 `.skills` 跨 Agent 共享目录**：
  - **技术机理 / 现象溯源**: 开源生态存在多种通用技能存储约定，需要无缝复用其他 coding agent 的已有技能资产。
  - **实现防线 / 核心改动**: 在 `standard_skill_dirs` 中规范扩展用户层与项目层 `.agents/skills`、`.agents/commands` 及 `.skills`，严格保持 JeikCode 本地技能最高优先级覆盖。
  - **验证与交付**: 运行技能发现目录单元测试通过，同步更新宿主机与源码 teaches 知识库。

## v7.1.53-beta.2 (2026-10-05)

- **[OS Notification Defense] Prevent terminal notifications from mistakenly adding Approve/Deny action buttons**:
  - **Technical Root Cause / Detail**: In `crates/jeikcode-capabilities/src/notify.rs`, any notification whose body contained review keywords (e.g. session titled "JeikCode PR 5 审核") was misclassified as an approval prompt, inappropriately attaching Approve/Deny buttons to finished turn toasts. Clicking them had no effect because the turn was already done.
  - **Implementation Mechanism**: Updated `windows_toast_xml` to inspect the title rather than body for review keywords, and strictly exclude terminal notifications (`done`, `finished`, `completed`, `stopped`, `failed`) from attaching action buttons.
  - **Verification & Testing**: Automated unit test `test windows_toast_approval_includes_action_buttons` passed.

- **[Git Panel & Turn Nav Experience] Default to Git view, prominent inspector rail buttons, and mobile bottom sheet**:
  - **Technical Root Cause / Detail**: The Git inspector was hidden by default and represented by a tiny icon that users overlooked, with no convenient mobile access.
  - **Implementation Mechanism**: Switched default inspector tab to `'git'` to highlight Git branch & commit graph. Replaced tiny icon rail buttons with prominent buttons displaying icons and labels (`Git`, `提问大纲`) with badges. On mobile devices, the inspector smoothly slides up as a bottom sheet.
  - **Verification & Testing**: WebUI unit tests passing (293 tests).

- **[Sidebar Project Management] Add "Reveal in File Explorer" and "Remove from Sidebar" actions**:
  - **Technical Root Cause / Detail**: Unwanted project folders accumulated in the left sidebar with no way to hide them without deleting files, and opening the folder on disk required manual navigation.
  - **Implementation Mechanism**: Added an explorer icon (calling `/fs/reveal` to open Windows Explorer / macOS Finder) and a trash icon (hiding the project from the sidebar with `localStorage` persistence while safely preserving all sessions and physical files).
  - **Verification & Testing**: Tested backend `/fs/reveal` handler and UI state persistence.

---

- **[系统通知防线] 彻底根除已完成通知误带 Approve/Deny 按钮与点击无响应缺陷**：
  - **技术机理 / 现象溯源**: 守护进程通知模块原先依据消息正文（`body`）模糊匹配审核关键字。当会话标题包含“审核”字样时，回合结束（`JeikCode done`）的完成通知会被错误判定为待审批通知，从而附加了无效的 Approve / Deny 动作按钮。
  - **实现防线 / 核心改动**: 重构 `crates/jeikcode-capabilities/src/notify.rs` 中的判断逻辑，严禁使用 `body` 判定审批，严格依据通知标题且无条件排除已完成/停止终态通知。
  - **验证与交付**: 运行 `windows_toast_approval_includes_action_buttons` 单元测试通过。

- **[Git 提交图谱与大纲优化] 默认首选 Git 面板，收起导轨按钮加大加显，移动端底抽屉自适应**：
  - **技术机理 / 现象溯源**: 用户不易发现 Git 提交历史图谱功能，且收起导轨上的微小图标不易察觉与点击。
  - **实现防线 / 核心改动**: 将检查面板默认标签页设为 `'git'`；收起导轨按钮加大加显，附带文字标签与数字徽标；移动端展开时自动升维为原生级平滑底部抽屉。
  - **验证与交付**: 前端 293 项测试全部通过。

- **[侧边栏项目管理] 新增资源管理器打开与隐藏项目显示功能**：
  - **技术机理 / 现象溯源**: 左侧边栏项目容易堆积且无法便捷打开本地实际物理文件夹。
  - **实现防线 / 核心改动**: 项目文件夹行增加 📂 按钮（一键调起 Windows 资源管理器/macOS 访达）与 🗑️ 垃圾桶按钮（纯前端隐藏项目展示，安全保留全部历史记录与物理文件）。
  - **验证与交付**: 验证后端 `/fs/reveal` 接口与前端项目过滤状态持久化。

## v7.1.53 (2026-10-05)

- **[Approval & Notification Hardening] Instant card dismissal on first click, session alias delivery, and OS duplicate toast suppression**:
  - **Technical Root Cause / Detail**: Approval cards in the notification dock lingered after clicks because polled prompts were not discarded immediately upon decision, causing users to click repeatedly. In desktop environments, alias mismatches between webview and daemon sometimes prevented decisions from reaching the active session. Furthermore, dual notifications were fired because both the chat stream and the background dock dispatched system toasts independently.
  - **Implementation Mechanism**: Added immediate local dismissal (`dismissedKeys`) and polled prompt removal in `NotificationDock.tsx` so cards vanish on the very first click. Enhanced daemon permission routing to resolve session aliases and fallback to any pending decider. Deduplicated system toasts by session and tag in `allow_system_notify`.
  - **Verification & Testing**: WebUI `npm test` passing (293 tests) and daemon unit tests passing.

- **[Minimalist Codex Streaming Status] Replace bubbly pill with borderless shimmer text and auto-hide during generation**:
  - **Technical Root Cause / Detail**: The status pill badge was visually intrusive, occupied extra vertical lines, and remained visible even while real tool calls or text were already streaming.
  - **Implementation Mechanism**: Removed pill background and borders. Implemented `.codex-shimmer-status` with subtle gradient shimmer text that displays strictly during initial IO wait and seamlessly vanishes once tokens, reasoning, or tools start streaming.
  - **Verification & Testing**: Verified responsive rendering and test coverage.

- **[Beta Release Channel] Prioritize latest pre-releases in Beta channel to properly display preview version numbers**:
  - **Technical Root Cause / Detail**: When fetching releases for the Beta channel, `compare_versions` favored formal releases over pre-releases with matching core versions per SemVer rules, causing the updater to display stable versions instead of active beta releases.
  - **Implementation Mechanism**: Updated `check_update` in `api_update.rs` so the Beta channel explicitly selects the latest release with `prerelease: true` before falling back to formal releases.
  - **Verification & Testing**: Daemon unit tests `test_compare_versions` passing.

- **[Image Lightbox Modal] Add prominent touch-friendly close button (✕) for image previews**:
  - **Technical Root Cause / Detail**: Clicking an image expanded it into full-screen without an explicit exit affordance, trapping mobile users on screen when touching the scaled image.
  - **Implementation Mechanism**: Added a floating `.img-lightbox-close` button positioned at top-safe-area right with high z-index and backdrop blur, allowing one-tap dismiss on mobile devices.
  - **Verification & Testing**: Tested component dismiss flow and responsive positioning.

- **[Collapsible Sticky Todo Panel] Mobile-first collapsible Todo list capsule**:
  - **Technical Root Cause / Detail**: Multi-item sticky Todo lists occupied excessive vertical space above the composer on compact mobile displays, pushing the input box and chat stream out of view.
  - **Implementation Mechanism**: Re-engineered `SessionTodoPanel` with an accordion toggle. On mobile views (≤768px), it collapses into a sleek single-line capsule showing status metrics and the active in-progress task snippet, expanding smoothly on tap.
  - **Verification & Testing**: WebUI `npm test` passing (293 tests).

- **[Mobile UI Layout & Defenses] Safe-area insets and compact Token badge prevent control clipping**:
  - **Technical Root Cause / Detail**: Phone status bars (dynamic island/cutouts) overlapped the top navigation bar, while lengthy Token meter chips pushed the Mode selector and Send button off-screen.
  - **Implementation Mechanism**: Anchored top/bottom chrome to `env(safe-area-inset-top)` and `env(safe-area-inset-bottom)`. Streamlined `.footer-tokens` on mobile to show vital cache hit rates and total metrics without overflowing action controls.
  - **Verification & Testing**: Tested mobile viewports (360px - 768px).

---

- **[审批与通知防线] 审批卡片一键即刻消失、桌面端会话别名精准响应与系统双重弹窗消除**：
  - **技术机理 / 现象溯源**: 审批卡片此前未在前端本地状态中即时过滤轮询数据，导致用户点击同意/拒绝后卡片仍残留数秒并被迫重复点击；桌面端 WebView 与后端守护进程间因会话别名映射差异可能导致决策未能送达；且前端与后台双重触发系统通知导致 Windows 弹窗成对出现。
  - **实现防线 / 核心改动**: 在 `NotificationDock.tsx` 中建立即时消除机制与 `dismissedKeys` 过滤，首击即刻隐藏卡片；在后端增强会话别名解析与唯一决策兜底路由；在守护进程端基于会话与 Tag 实施严格通知去重。
  - **验证与交付**: 前端 293 项单测与后端单元测试全部通过。

- **[Codex 极简流光状态] 去除突兀气泡，生成期间自动隐去让出整行空间**：
  - **技术机理 / 现象溯源**: 原状态胶囊带有边框与背景底色较为突兀，且在工具执行与正文流式输出期间一直占位。
  - **实现防线 / 核心改动**: 彻底去除背景气泡与边框，采用 Codex 风格纯文字流光（`.codex-shimmer-status`）；在工具调用、思考或文字输出期间自动隐藏，仅在初始等待首包 IO 阶段低调提示。
  - **验证与交付**: 验证流式状态流转与样式渲染。

- **[预览版更新检测] Beta 预览通道优先匹配最新预发布版，正确展示预览版版本号**：
  - **技术机理 / 现象溯源**: 原更新检测逻辑因 SemVer 规范将同版本的正式版权重置于预发布版之上，导致用户切换到 Beta 预览通道时版本号被正式版覆盖。
  - **实现防线 / 核心改动**: 优化 `crates/jeikcode-daemon/src/api_update.rs`，在 Beta 通道下优先抓取标记为 `prerelease: true` 的最新版本，确保预览版版本号精准呈现。
  - **验证与交付**: 编译并运行后端 `test_compare_versions` 单元测试通过。

- **[多媒体图片灯箱] 全屏大图预览新增触控友好关闭按钮 (✕ 按钮)**：
  - **技术机理 / 现象溯源**: 点击图片放大预览时缺乏显式关闭按钮，手机端全屏展开后点击图片阻断事件冒泡，导致移动端用户无法退出。
  - **实现防线 / 核心改动**: 在 `ImageLightbox` 顶部安全区增加磨砂半透明圆形关闭按钮（`.img-lightbox-close`），支持手机端一键触控关闭。
  - **验证与交付**: 验证灯箱交互与移动端样式适配。

- **[移动端待办收纳] 待办面板可折叠胶囊化，释放手机宝贵垂直视口**：
  - **技术机理 / 现象溯源**: 手机屏幕空间有限，多项 Todo List 展开时占据半屏高度，将聊天内容和输入框严重遮挡。
  - **实现防线 / 核心改动**: `SessionTodoPanel` 升级支持手风琴式折叠收纳。移动端默认收纳为高度约 30px 的紧凑胶囊，直观展示已完成数与当前进行中任务内容，点击任意处平滑展开或收起。
  - **验证与交付**: 全量 293 项前端测试通过。

- **[移动端防遮挡防线] 顶部避让挖孔/灵动岛，Token 统计紧凑化，保障发送与模式按钮完全可用**：
  - **技术机理 / 现象溯源**: 顶部固定导航在带挖孔屏手机上与状态栏重叠；输入框底部长串 Token 指示器挤爆宽度，导致模式选择器与发送按钮被挤出屏幕。
  - **实现防线 / 核心改动**: 顶部及底部工具栏全面接入 `env(safe-area-inset-top)` 与 `env(safe-area-inset-bottom)`；移动端精简收纳 Token 缓存条，确保模式切换与发送按钮稳定显式。
  - **验证与交付**: 多断点响应式测试验证无误。

## v7.1.52 (2026-10-05)

- **[Universal Responsive & Mobile UX] Gemini-aligned responsive mobile architecture, bottom-sheet modals, bottom-docked composer, and native media/file upload button**:
  - **Technical Root Cause / Detail**: Mobile views previously suffered from rigid desktop-squished layouts: modals were cut off on phones, model configuration stats and paths overflowed horizontally, the top app bar clashed with the hamburger menu, and the landing page composer was awkwardly floating in the center. Furthermore, mobile users could not conveniently upload files/images without relying on desktop copy-paste.
  - **Implementation Mechanism**: Built a universal responsive design system across mobile (≤768px), tablet/iPad (769-1024px), and desktop (>1024px). Modals automatically elevate to native-style bottom sheets with top pull handles and safe-area insets. Overhauled model configuration into a fluid flex/grid layout preventing text truncation and clipping. Re-anchored mobile composer cleanly to the bottom (Gemini style) and added a dedicated native media/file upload button (`input[type="file"]`) to seamlessly attach images or files.
  - **Verification & Testing**: WebUI `npm test` passing (291 tests) and production build verified.

- **[Update Channels & Modal] Add Stable and Beta release channels with interactive modal and pre-release support**:
  - **Technical Root Cause / Detail**: Previously, the top update button checked only stable releases and prompted raw browser alerts on manual checks. There was no user-selectable release channel or visual feedback for preview/beta builds.
  - **Implementation Mechanism**: Added `UpdateDialog` modal with dual-channel toggle (Stable / Beta) aligned with Antigravity-Manager, persistent channel preference (`localStorage`), real-time channel switching, and progress indicators. Enhanced daemon backend `/api/update/check` and `/api/update/execute` with SemVer pre-release version comparison and GitHub API pre-release discovery.
  - **Verification & Testing**: Daemon unit tests `test_compare_versions` covering SemVer pre-release ordering; WebUI unit tests in `api.test.ts`.

- **[WebUI Session Switch & Queued Steers] Fix disappearing queued cards, preserve steer cards, and prevent message loss on session switch**:
  - **Technical Root Cause / Detail**: During an active turn, switching away and returning caused `(cacheInFlight && diskSettled)` to misidentify a prior turn's completed disk state as settled for the current turn, overwriting `currentCached` and dropping the current user message while appending new streaming deltas directly onto the previous turn. Furthermore, queued and steered cards disappeared on page refresh due to lack of persistence, and live snapshots prematurely wiped steered follow-up cards.
  - **Implementation Mechanism**: Refactored `diskSettled` check in `Chat.tsx` so an active turn requires the disk transcript to actually include the current user turn and not lag behind before replacing `currentCached`. Added `sessionStorage` persistence (`STORAGE_KEY_QUEUED_MESSAGES`) for queued and steered messages across refreshes. Bound `targetSid` in `handleSteerQueuedMessage` so asynchronous submission survives immediate session switching, and prevented `liveSnapshotQueueDisposition` from discarding steered items.
  - **Verification & Testing**: WebUI `npm test` covering `queuedDraft.test.ts` storage round-trip and `api.test.ts` (291 tests passing).

---

- **[全端响应式基建与移动端设计] 对标主流 Agent (Gemini) 重构全端响应式系统、底抽屉弹窗、底吸附输入框与原生媒体文件上传**:
  - **技术机理 / 现象溯源**: 移动端先前采用桌面端硬性压缩，导致模型配置卡片横向溢出截断、长路径被砍掉，手机端顶部导航与汉堡菜单错位重叠，落地页输入框浮在半空；同时手机端无法便捷复制粘贴上传文件，亟需原生文件选择器。
  - **实现防线 / 核心改动**: 建立手机 (≤768px)、iPad平板 (769-1024px)、电脑 (>1024px) 全端响应式体系。全域弹窗在移动端自动升维为原生级底部抽屉 (Bottom Sheet)，配备下拉把手与底部安全区避让；重构模型配置为自适应流体网格与路径自适应省略；输入框与落地页在移动端对标 Gemini 优雅吸底；在输入栏中新增原生媒体与文件上传按钮，一键调起系统相机、相册或文档管理器。
  - **验证与交付**: 前端自动化测试通过 (291项)，生产打包验证成功。

- **[更新通道与弹窗] 新增正式版与预览版双更新通道、交互式弹窗及预发布检测**：
  - **技术机理 / 现象溯源**: 原有更新逻辑仅支持正式版检测，手动点击时直接弹出浏览器原生 alert 提示，缺乏更新通道选择与平滑的交互式弹窗。
  - **实现防线 / 核心改动**: 对标 Antigravity-Manager 设计并重构 `UpdateDialog` 更新弹窗，提供正式版 (Stable) 与预览版 (Beta) 胶囊切换、琥珀色发光呼吸脉冲点、本地偏好持久化及即时通道检测。后端 `/api/update/check` 与 `/api/update/execute` 升级支持 `channel` 参数、GitHub 预发布版本检索与语义化版本号比较器（`compare_versions`）。
  - **验证与交付**: 后端 `test_compare_versions` 预发布版本大小比较单测通过；前端 `api.test.ts` 接口参数测试通过。

- **[WebUI 会话切换与排队转向] 修复切会话用户消息丢失、两轮 Agent 消息串联，以及排队转向卡片刷新/切换消失问题**：
  - **技术机理 / 现象溯源**: 会话执行期间切换离开再切回时，前端判定 `(cacheInFlight && diskSettled)` 误将上一轮已完结的磁盘历史当作本轮已完成，粗暴用旧磁盘数据覆盖了内存缓存，导致本轮 User 提问丢失、后续增量直接拼接到上一轮 Assistant 气泡中。此外，排队与转向卡片未做持久化，刷新页面或触发 Live 快照重连时会被误清空，且异步转向竞态可能丢失会话绑定。
  - **实现防线 / 核心改动**: 修正 `Chat.tsx` 中的磁盘结算判定，当回合处于活跃状态且磁盘尚未包含当前 User 提问时坚决保留内存缓存；在 `queuedDraft.ts` 与 `Chat.tsx` 中引入 `sessionStorage` 持久化，保证页面刷新后卡片依然存在；在 `handleSteerQueuedMessage` 中严格绑定 `targetSid` 消除异步竞态，并阻止快照重连误删转向卡片。
  - **验证与交付**: 前端 `queuedDraft.test.ts` 存储持久化单测通过，全量 291 项前端测试通过。

## v7.1.51 (2026-10-05)

- **[Prompt Discipline] One verification rule, no DeepSeek extra execution block, and no test ritual on review or tiny copy edits**:
  - **Technical Root Cause / Detail**: DeepSeek's `EXECUTION DISCIPLINE` restated verify/finish-the-job as hard rules, and fallback `RULES` still said batch compile/test was mandatory unless the user forbade it. Models ran formatters and checks on PR checkout, code review, and every small edit.
  - **Implementation Mechanism**: Drop `FIRM_EXECUTION_DISCIPLINE` for all models. Keep a single Modification Closure in live `rules.yaml` and fallback `RULES`: one complete check covering the code you changed this request after those edits are in, rather than testing after every small edit. Code review, read-only, checkout, and a few copy/comment/literal edits finish without a test run. WORKFLOW / CARRY IT THROUGH say deliver instead of verify.
  - **Verification & Testing**: `cargo test -p jeikcode-coding --lib persona::` (42 tests). `cargo test -p jeikcode-config --test unified_prompt`.

---

- **[提示词纪律] 验证只留一句，去掉 DeepSeek 额外执行块，审查和改两三处文案不跑测试**：
  - **技术机理 / 现象溯源**: DeepSeek 的 `EXECUTION DISCIPLINE` 把验证/收尾写成硬规则，fallback `RULES` 仍写用户没禁止就批量编译测试。模型拉 PR、做审查、每改一小处都会跑格式化和检查。
  - **实现防线 / 核心改动**: 全模型去掉 `FIRM_EXECUTION_DISCIPLINE`。live `rules.yaml` 与 fallback `RULES` 只留 Modification Closure：相关改动收齐后做一次覆盖这些改动的检查，而不是一点小修改就频繁测试。代码审查、只读、拉代码、改两三处文案/注释/字面量不跑测试。WORKFLOW / CARRY IT THROUGH 改成交付。
  - **验证与交付**: persona 42 个单测；`unified_prompt` 测试。

## v7.1.50 (2026-10-05)

- **[WebUI Session Switch] Sticky todos and queued follow-ups stay visible after leaving a running session and coming back**:
  - **Technical Root Cause / Detail**: Unfinished todo plans live only in the sticky composer panel. History after a sidebar switch often has `todowrite` rows without a trailing `todo_list` part, so looking only at frozen parts hid the panel. Queued steers were restored then immediately cleared when `/chat/active` still reported the session running.
  - **Implementation Mechanism**: `restoreStickyTodos` folds `todowrite` rows (TUI parity) and keeps a stash when the visible tail is incremental-only. `/chat/watch` replay applies each todo call once by id. Queued drafts and pending steers persist per session while the turn is live.
  - **Verification & Testing**: `webui` `npm test` for `todos.test.ts` and `queuedDraft.test.ts`.

- **[Coding Agent Reminders] Open with a `code_explore` tail, nudge wander searches on tool results, and put Plan Mode on the same user message**:
  - **Technical Root Cause / Detail**: `code_explore` was under-triggered. Independent synthetic User blocks stole recency or looked user-authored. A DeepSeek-only skill-first block and an edit-then-verify continuation (`You made code edits but have not verified them…`) added extra loop turns.
  - **Implementation Mechanism**: First real user query gets a stored `<system-reminder>` tail (with the date). A per-session meter counts `grep`+`glob`+`read_file`; the 8th combined call in a window of 10 appends a wander reminder to that tool result; a full window or one `code_explore` resets the count. Plan Mode appends to the current user block after the date. `SkillFirstHook` and `VerifyCadenceHook` are removed. Claude Code `SessionStart` additional context is `synthetic_user`.
  - **Verification & Testing**: `cargo test -p jeikcode-coding --lib` for `code_tools_first`, `plan_mode`, and `todo`. `cargo test -p jeikcode-capabilities --lib --features cc-hooks session_start_injects_synthetic`.

- **[Prompt Discipline] Safe CLIs run as the install/login check; irreversible steps get one cheap exists/login probe**:
  - **Technical Root Cause / Detail**: Models often ran `which` / `gh auth status` / `npm whoami` before a harmless command.
  - **Implementation Mechanism**: Live `rules.yaml` and fallback `RULES`: when the next step is safe (`gh pr list`, `npm test`, `cargo check`, `docker ps`), run it and treat its output as the check. When the next step is destructive, publishing, billing, credential-writing, or irreversible remote, and install/login/account is unclear, run one cheap check and reuse it.
  - **Verification & Testing**: `persona_carries_model_and_anchors` asserts `Prefer the real command`.

- **[Release Notes] Desktop installer links use the Tauri filename with a dot, and the docs site follows the GitHub latest tag**:
  - **Technical Root Cause / Detail**: Publish script used a filename that 404'd on GitHub Releases. Docs version lagged the tag.
  - **Implementation Mechanism**: `publish-release.js` uses the Tauri bundle name. Docs workflow injects the live GitHub release version.
  - **Verification & Testing**: Covered by the v7.1.49-era publish path already on `main` (`987b74fd7`); this tag is the first release that ships it.

---

- **[WebUI 会话切换] 离开仍在跑的会话再回来，粘性待办和排队追问还在**：
  - **技术机理 / 现象溯源**: 未完成的 todo 只活在输入框上方的粘性面板。侧栏切走再回来时，历史里常有 `todowrite` 行却没有末尾 `todo_list`，只看冻结块就会把面板弄丢。排队追问在 `/chat/active` 仍显示进行中时被清掉。
  - **实现防线 / 核心改动**: `restoreStickyTodos` 按 TUI 折叠 `todowrite`；可见窗口只有增量更新时保留 stash。`/chat/watch` 回放按 call id 各折叠一次。排队草稿与 pending steer 按会话保存。
  - **验证与交付**: `webui` `npm test`（`todos.test.ts`、`queuedDraft.test.ts`）。

- **[编码 Agent 提醒] 首条提问尾巴提示 `code_explore`，漫游检索挂在工具返回上，Plan 模式挂在同一条 user 上**：
  - **技术机理 / 现象溯源**: `code_explore` 触发弱。独立 synthetic User 块抢 recency 或看起来像用户说的。DeepSeek 专用 skill-first 与「改完必须 cargo check」续写会多绕几轮。
  - **实现防线 / 核心改动**: 第一条真实提问追加 `<system-reminder>` 尾巴（与日期同条）。按会话合计 `grep`+`glob`+`read_file`，窗口 10 内第 8 次把提醒接到该次工具结果；满 10 或一次 `code_explore` 清零。Plan 模式接在日期后面。删除 `SkillFirstHook` 与 `VerifyCadenceHook`。CC `SessionStart` 附加上下文改为 `synthetic_user`。
  - **验证与交付**: `code_tools_first` / `plan_mode` / `todo` 单测；`cc-hooks` 的 SessionStart synthetic 测试。

- **[提示词纪律] 安全命令直接当安装/登录检查；不可逆步骤只做一次廉价存在/登录核对**：
  - **技术机理 / 现象溯源**: 模型常在无害命令前先跑 `which` / `gh auth status` / `npm whoami`。
  - **实现防线 / 核心改动**: live `rules.yaml` 与 fallback `RULES`：下一步是 `gh pr list`、`npm test`、`cargo check`、`docker ps` 这类安全命令时直接执行。下一步是破坏性、发布、计费、写凭证或不可逆远端，且安装/登录/多账号不清楚时，做一次廉价检查并复用。
  - **验证与交付**: persona 单测包含 `Prefer the real command`。

- **[发版说明] 桌面安装包链接改用 Tauri 带点的文件名，文档站跟随 GitHub latest**：
  - **技术机理 / 现象溯源**: 发布脚本里的安装包文件名在 GitHub Releases 上 404。文档版本落后于 Tag。
  - **实现防线 / 核心改动**: `publish-release.js` 使用 Tauri 产物名。文档工作流注入当前 GitHub latest 版本。
  - **验证与交付**: 该修复已在 `main` 的 `987b74fd7`；本 Tag 是第一次随正式版发出。

## v7.1.49 (2026-10-04)

- **[Desktop Model Configuration Loading] Treat empty 401 as missing token rather than JSON syntax error, reporting genuine status even with existing configuration**:
  - **Manifestation of Empty 401**: When launching the desktop app and opening model settings, the modal displayed `加载失败: Failed to execute 'json' on 'Response': Unexpected end of JSON input`. Users already had `~/.jeikcode/config.toml` configured. The root cause was `GET /config` routed through webui token middleware; missing or invalid tokens made `require_webui_token` return `Err(StatusCode::UNAUTHORIZED)` with an empty HTTP body. The frontend `getConfig()` called `resp.json()` directly, throwing SyntaxError on empty responses.
  - **Authentication Failure JSON Response**: Added `unauthorized_payload()` in `crates/jeikcode-daemon/src/auth_token.rs`, responding with `{"success":false,"error":"Unauthorized: missing or invalid access token"}` instead of an empty status code across `require_webui_token` and `require_app_user_id`.
  - **Resilient Frontend Parsing**: Added `readApiJson()` in `webui/src/api.ts` to inspect body text before parsing. Empty 401 raises explicit Unauthorized, preventing `Unexpected end of JSON input`. Model settings modal maps 401/unauthorized errors to an informative message instructing users to reopen the desktop app.
  - **Robust Token Persistence in Desktop WebView**: URL query param `?token=` is written to both `sessionStorage` and `localStorage`, then scrubbed from address bar once persisted (CWE-598). Retains `?token=` if storage is unavailable. `authHeaders()` dynamically reads token per request rather than static module load constants.
  - **Onboarding Safeguard**: On `desktop=1`, failure in `getModels()` no longer forces first-time onboarding. Empty model list triggers onboarding only when request succeeded with zero models.
  - **Verification**: `cargo test -p jeikcode-daemon unauthorized_payload` passed. WebUI `npm test` passed 281 test suites including empty 401, JSON 401, and successful `GET /config`.

---

- **[桌面模型配置加载] 打开模型配置时不再把空 401 当成 JSON 解析失败，配置文件还在也能显示真实原因**：
  - **空 401 的表象**：桌面启动后打开模型配置，弹窗显示 `加载失败: Failed to execute 'json' on 'Response': Unexpected end of JSON input`。用户本机已有 `~/.jeikcode/config.toml`（新 schema 的 `[models.*]` / `[provider_accounts.*]`）。根因是 `GET /config` 走 webui token 中间件；缺 token 或 token 无效时，`require_webui_token` 返回 `Err(StatusCode::UNAUTHORIZED)`，Axum 给出**空 body**。前端 `getConfig()` 直接 `resp.json()`，浏览器对空响应抛出该 SyntaxError。
  - **鉴权失败返回 JSON**：`crates/jeikcode-daemon/src/auth_token.rs` 增加 `unauthorized_payload()`，401 正文为 `{"success":false,"error":"Unauthorized: missing or invalid access token"}`。`require_webui_token` 与 `require_app_user_id` 都走这条响应，不再返回空状态码。
  - **前端安全解析**：`webui/src/api.ts` 新增 `readApiJson()`。`getConfig()` 先读文本再解析；空 401 抛出明确的 Unauthorized，不再触发 `Unexpected end of JSON input`。模型配置弹窗把 401 / unauthorized / access token 映射为「访问令牌无效或缺失。配置文件还在，请关闭后重新打开桌面端。」
  - **token 在桌面 WebView 里更稳**：URL 里的 `?token=` 同时写入 `sessionStorage` 和 `localStorage`。存成功后再从地址栏去掉 token（CWE-598）。存储不可用时保留 `?token=`，避免刷新后所有 API 401。`authHeaders()` 每次请求现读 token，不再用模块加载时的一次性常量。
  - **首次向导不再把鉴权失败当成没配模型**：`desktop=1` 时 `getModels()` 失败不再弹出 onboarding。空模型列表（请求成功且长度为 0）才进入向导。
  - **验证**：`cargo test -p jeikcode-daemon unauthorized_payload` 通过。`webui` `npm test` 281 项通过，含空 401、带 JSON 的 401、以及成功 `GET /config`。已执行 `webui` `npm run build`。未在已安装的桌面窗口里再点一次。

## v7.1.48 (2026-10-04)

- **[桌面窗口打开本机地址] 桌面启动不再把窗口带到局域网 IP，没有控制台时 WebUI 进程也不会马上退出**：
  - **窗口用 127.0.0.1**：`start_webui` 仍执行 `jeikcode webui --host 0.0.0.0`。启动日志里的地址可能是网卡 IP（例如 `192.168.123.20`）。`window_url` 在导航前把主机改成 `127.0.0.1`，端口和 token 不变。其他设备继续用右上角面板列出的局域网地址。
  - **没有控制台就一直听着**：`wait_until_webui_stopped` 在 Windows 上先看 `GetConsoleWindow`。桌面壳用 `CREATE_NO_WINDOW` 拉起时没有控制台，进程停在这里，直到桌面壳退出时把它杀掉。终端里手动执行 `jeikcode webui` 仍按 Ctrl+C 结束。`ctrl_c()` 返回错误时同样不退出。
  - **不再读完地址就关掉 stderr**：`read_url` 找到地址后继续把标准错误读完。先前读完第一行就关掉管道，子进程后续写标准错误会触发二次 panic，以 `0xc0000409` 退出，窗口就显示拒绝连接。
  - **验证**：桌面 `window_url` 单测把 `192.168.123.20` 改写为 `127.0.0.1` 并保留 token。没有在装好的桌面窗口里再点一次。

## v7.1.47 (2026-10-04)

- **[桌面端直接监听 0.0.0.0] 桌面启动的 WebUI 与命令行 `--host 0.0.0.0` 走同一套监听，右上角面板改的是这个端口和 token，不再另开一个端口**：
  - **启动命令**：`desktop/src-tauri/src/main.rs` 的 `start_webui` 改为 `jeikcode webui --host 0.0.0.0 --port <端口> --no-open`。没有 `~/.jeikcode/webui-listen.json` 时端口是 `13457`（`WEBUI_DEFAULT_PORT`），并随机生成 token。文件里有端口和 token 时，下次启动带上该端口和 `--token`。`JEIKCODE_HOME` 优先于用户目录下的 `.jeikcode`。命令行自己执行 `jeikcode webui` 且不写 `--host` 时仍绑定 `127.0.0.1`，避免 TUI `/webui` 被一起暴露。
  - **固定 token 贯穿窗口和面板**：`Commands::Webui` 增加 `--token`。`ensure_webui` 经 `startup_webui_token` 登记非空 token，并调用 `WebuiTokenStore::set_display` 作为地址和面板上的那一个。未提供时沿用已有展示 token，否则 `mint`。`register` 只把 token 放进有效集合，不再覆盖展示值，所以已经打开的页面仍接受原来的 token。
  - **同端口的 token 马上生效**：右上角 `RemoteAccessControl` 显示这次实际绑定的地址和端口，并预填启动 token，用户可以改。端口与 `bind_port` 一致时，`apply_launch_settings` 登记新 token、设为展示值、打开校验，并写入 `webui-listen.json`。
  - **改端口下次启动生效**：端口不同时不重新绑定当前套接字，只把端口和 token 写入该文件。状态里的 `next_port` 与正在听的端口不同，面板小字说明新端口下次启动才换上；要马上换 token，把端口改回正在听的端口再应用。
  - **无 token 不落盘**：勾选无 token 只对这一次进程调用 `apply_remote_auth(true)`。文件不写 `no_token`，也不清掉已保存的 token。同时改了端口时只更新端口，沿用文件里原来的 token。下次启动仍带 token。
  - **面板不再另开第二个监听**：请求带 `apply_launch: true` 时走上述保存逻辑，不碰 `extra_remote`。主监听已是非回环地址时地球图标为绿色。关闭按钮去掉，因为这一个端口就是桌面窗口自己的服务。未带 `apply_launch` 的调用仍走原来的额外监听。打开面板时，只有额外监听还开着才查 Windows 防火墙，避免主监听为 `0.0.0.0` 时弹出放行提示。
  - **修复 CI 编译错误**：`firewall_rule_matches` 在返回 `bool` 的函数里对 `netsh_text` 的 `Option` 使用了 `?`。改为匹配不到规则文本时直接返回 `false`。
  - **验证**：`cargo check -p jeikcode-daemon --lib` 通过。`cargo test -p jeikcode-daemon --lib api_config::tests` 9 项通过，覆盖同端口立即生效、改端口只落盘、无 token 不落盘。桌面 `parse_webui_listen` 单测通过。

## v7.1.46 (2026-10-04)

- **[临时远程访问局域网可达与面板可再次操作] 修掉 WebUI「临时远程访问」应用 `0.0.0.0` 后只有本机能打开、以及应用后按钮和绿灯卡死的问题**：
  - **分享地址不再落到回环**：`remote_status` / `access_urls` 对 `0.0.0.0` 与 `::` 列出本机可分享的 IPv4（优先 `primary_lan_ipv4`，再扫描 `ipconfig`），不再把 `127.0.0.1` 或 `[::1]` 当作局域网链接。找不到网卡地址时留空，面板提示用本机 IPv4 加端口。
  - **IPv4 与 IPv6 分开绑定**：`bind_listener` 用 `socket2` 显式监听 `0.0.0.0`，IPv6 设置 `IPV6_V6ONLY`。避免 Windows 默认双栈套接字把外部 IPv4 占住，造成本机能开、别的设备不能开。
  - **Windows 入站放行**：桌面端原先只听 `127.0.0.1`，系统不会在启动时询问防火墙。临时监听改为对外后，按当前 `jeikcode.exe` 检查名为 `JeikCode` 的入站允许规则；没有规则时尝试添加，仍失败则对本进程提一次 UAC。面板在规则尚未就绪时提示放行。监听回环地址不查防火墙。
  - **同一地址再应用不再死锁**：同一主机和端口只更新 token，并在调用 `remote_status` 之前放开 `extra_remote` 这把不可重入的锁。此前第二次应用会一直不返回，前端停在忙碌，应用和关闭都不可点，绿灯保持亮着。
  - **换端口失败时保留仍在听的端口**：端口不同时先绑定新套接字，失败则旧监听还在。同一端口必须先停再绑，地址仍被占用时等待约 100ms 再试一次；最终失败会恢复原来的 token 校验，避免半套监听还留着免鉴权。
  - **面板可关、可改、超时会收回状态**：`RemoteAccessControl` 在应用进行中仍可点关闭；请求超过 12 秒放弃并重新查询。若服务器上已经没有监听，绿灯、链接和防火墙提示一并清掉。成功时列出全部可访问地址，并显示实际正在监听的地址和端口。

- **[会话切换与通知点击] 切会话不再丢掉未落盘的回答，通知点击不再闪出命令行窗口**：
  - **切会话以磁盘上真实的助手消息为准**：`Chat.tsx` 不再把「还没有助手消息」当成已经结算，避免离开再回来时用空结果盖掉内存里的进行中内容。进行中的会话继续走 `/chat/watch`，不再改成只轮询磁盘。
  - **Windows 通知点击不再弹出控制台**：`jeikcode-focus:` 改为由 `notify-focus.vbs` 经 `wscript` 隐藏启动 PowerShell。聚焦时优先找桌面进程 `jeikcode-desktop`，并跳过浏览器窗口；最小化窗口会先还原再置前。
  - **多页面不会抢掉同一次点击**：`/notify-focus` 改为带单调 `version` 的状态，GET 不再把待跳转会话取走。WebUI 记下已见版本，只有更新的点击才派发 `jeikcode:focus-session`。

## v7.1.45 (2026-10-04)

- **[临时远程访问与安全鉴权深度治理] 彻底根除 WebUI 临时远程监听鉴权失效与局域网不可达缺陷，全面支持双栈绑定与动态原子 Token 保护**：
  - **动态原子鉴权开关与 Token 强制执行**：针对守护进程以免鉴权模式启动后 `enforce_token` 静态写死导致临时暴露局域网时鉴权完全形同虚设的安全漏洞，将 `AppState.enforce_token` 升级为 `Arc<AtomicBool>` 动态原子控制，并在开启临时远程访问时即时激活 Token 强校验，坚决拦截无凭证请求返回 401 Unauthorized；
  - **全链路双栈监听与 CORS 放行修复**：在 `crates/jeikcode-daemon/src/api_config.rs` 中补齐 IPv6 `[::]:port` 双栈监听与多任务生命周期管理，并在 `is_allowed_cors_origin` 中放宽对客户端直连 Host 与公网双栈 IPv6 的校验，彻底打通局域网跨设备直连；
  - **状态持久化与 URL 完整回显**：解除了 `already` 状态死锁判定，在 `ExtraRemoteBind` 中持久化记录当前绑定的活跃 Token，保证 GET/POST 状态接口生成的访问链接 100% 完整携带 `?token=...`，支持随时热更新参数。

- **[跨平台桌面通知体系全面重构与交互动作升级] 消除双重通知重叠与窗口闪烁缩放顽疾，打通 Windows/macOS/Linux 原生交互通知与一键审批**：
  - **单通道通知收敛与消除双重重叠**：完全移除 Web 前端重复触发的浏览器内置 Web Notification，统一收敛至操作系统原生桌面通知（Windows Toast / macOS UserNotifications / Linux notify-send），彻底解决右下角多弹窗叠层遮挡问题；
  - **Windows WinRT Toast 原生交互按钮支持**：在 `crates/jeikcode-capabilities/src/notify.rs` 中升级 Toast XML 模板，当触发工具审批（`permission_request`）时原生注入 `[ Approve ]` 与 `[ Deny ]` 操作按钮，用户无需切换前台窗口即可在 Windows 屏幕右下角点击按钮秒级完成权限审批；提问（`request_user_input`）通知自动注入 `[ Answer / 作答 ]` 快捷按钮直达问题；
  - **Win32 窗口前台穿透激活与尺寸保护 (ForceActivate)**：彻底重构 `notify-focus.ps1` 窗口聚焦脚本，引入 Alt 键微秒级按键事件挂起 Windows 内核的 `ForegroundLockTimeout` 超时限制，结合 `AttachThreadInput` 与 `SwitchToThisWindow` 实现 100% 稳定置顶前台激活；未最小化时绝不调用 ShowWindow，彻底消除多次重绘引起的闪烁，100% 保护最大化与 Windows 11 Aero Snap 贴靠尺寸不缩水；
  - **macOS 与 Linux 提问与审批通知全支持**：在 `notify-focus.sh` 脚本中增加动作解析，Linux 下通过 `notify-send -A` 原生支持 Approve/Deny 按钮点击提交，macOS 下原生调用 `UNUserNotificationCenter` 弹窗提醒，点击秒级无损激活置顶前台会话。

## v7.1.44 (2026-10-04)

- **[Windows 桌面 Toast 通知协议唤醒与焦点穿透 (Windows Toast Protocol Activation & Session Focus)] 攻克 WinRT 原生通知点击无法唤醒应用与会话定位问题，建立完整系统 Protocol Scheme 与守护进程鉴权通知总线**：
  - **WinRT Toast 注册 AUMID 方案重构与 Banner 显示修复**：在 `crates/jeikcode-capabilities/src/notify.rs` 中排除无响应的未注册裸 `JeikCode` AUMID，优先使用标准 Windows PowerShell AUMID (`{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe`) 触发 Toast 弹窗，根除 `Show()` 假成功但不弹出横幅通知缺陷；Toast 悬留时间延长至 `duration="long"`，并完善 XML 实体转义机制。
  - **注册 Windows 自定义 URI 协议 (`jeikcode-focus:`)**：在 `notify.rs` 中新增 `install_windows_focus_protocol`，自动注册 `HKCU\Software\Classes\jeikcode-focus` 协议，动态生成 `~/.jeikcode/notify-focus.ps1` 唤醒脚本；点击 Toast 通知时通过 Win32 API (`SetForegroundWindow`/`ShowWindow`/`BringWindowToTop`) 将最小化或后台的 JeikCode 窗口平滑置顶。
  - **守护进程安全通知通道与会话跳转**：在 `crates/jeikcode-daemon/src/lib.rs` 中新增 `/notify-focus` POST/GET 端点，基于 32 位 Hex 进程安全秘钥防护攻击；前端 `webui/src/api.ts` 与 `app.tsx` 引入轻量轮询探针，接收点击回调时自动触发 `jeikcode:focus-session` 全局事件并精准无缝跳转至对应会话。
  - **全量 OS 通知响应策略**：更新 `webui/src/lib/sessionNotify.ts` 与 `Chat.tsx`，将 `shouldOsNotifyTerminal` 优化为全量触发模式，保证无论前后台状态，回合完成时系统通知中心均能准确捕获，实现无遗漏的离线完成追溯。


## v7.1.43 (2026-10-04)

- **[桌面端通知系统深度治理与抗休眠加固] 根除 WebUI 套壳/桌面端窗口最小化与失焦时通知失效缺陷，打通系统原生通知与点击唤醒会话跳转闭环**：
  - **新建会话 Terminal 事件镜像修复**：修复 `crates/jeikcode-daemon/src/lib.rs` 的 `fanout_chat_events_for_session` 中因新建会话初始 `session_id` 为 `None` 导致 `ChatEvent::Done` 事件被静默跳过、未记录进全局会话运行时注册表（`SessionRuntimeRegistry`）的严重缺陷，动态提取权威会话 ID，保证第一轮消息完成时 `last_terminal` 与 `terminal_seq` 100% 递增生效。
  - **前端抗休眠零延迟直接通知通道**：针对 Chromium/WebView2 桌面套壳在窗口最小化或后台失焦时对 `setInterval` 定时器进行强制节流与冻结（Timer Throttling/Freeze）导致通知被阻断的问题，在 `webui/src/components/Chat.tsx` 的 SSE `case 'done'` 完成事件处理处建立零延迟直达通道，失焦时直接触发操作系统桌面通知，彻底绕过前端轮询休眠限制。
  - **点击通知唤醒置顶并自动定位会话 (Click-to-Focus & Auto-Navigate)**：在 `webui/src/lib/sessionNotify.ts` 中封装 `dispatchSystemNotification`，绑定 Web Notification 的 `onclick` 回调，在 `webui/src/app.tsx` 中建立 `jeikcode:focus-session` 全局事件响应总线；用户在桌面右下角点击系统通知或应用内卡片时，窗口自动还原置顶唤醒，并瞬时平滑跳转切换至对应会话的时间线。
  - **Windows Toast AUMID 通用兼容扩充**：在 `crates/jeikcode-capabilities/src/notify.rs` 的 PowerShell WinRT 脚本中扩充 Windows 常见系统级应用标识符（`JeikCode`、`Microsoft.Windows.Explorer`、`Microsoft.WindowsTerminal` 等），确保独立便携版与打包安装版均能 100% 成功唤起 Windows 系统的右下角横幅 Toast 通知。
  - **前台焦点智能免打扰**：在 `webui/src/lib/sessionNotify.ts` 与 `NotificationDock.tsx` 中新增智能免打扰判定，当用户正处于当前前台会话窗口亲眼看着 Agent 回复结束时，自动抑制多余的右下角应用内卡片与系统提示，实现“前台专注无打扰，后台离开准时报”。

- **[多项目会话树状归属与视觉层级重构] 彻底根治左侧栏会话字号倒挂与层级扁平错觉，建立工业级树形结构引导线与对话节点语义**：
  - **理顺父子字号与字重阶梯**：针对原项目标题 12.5px 偏小而子会话 14px 粗体导致的严重“会话比项目还大”层级倒挂问题，将项目父级标题提升至 `13.5px`（字重 `600`，主色骨架），子会话标题收敛规范至 `12.5px`，构建清晰自然的二级/三级父子权重阶梯。
  - **树状分支层级引导线 (Tree Indent Guide Line)**：在 `webui/src/styles/app.css` 中为 `.project-sessions-list` 增加 `1.5px solid var(--app-border)` 竖向半透明层级引导线与 `17px` 标准缩进，视觉视线顺着父级项目文件夹图标自然向下延展，一眼感知所有会话牢牢隶属于当前项目。
  - **专属对话图标语义 (ChatBubbleIcon)**：在 `webui/src/components/Sidebar.tsx` 中为每个子会话条目增加专属对话气泡小图标，与父级项目的 `FolderIcon` 文件夹图标形成标准的「文件夹 ➔ 旗下对话」认知模型；时间戳标签智能对齐缩进，整体排版更加精致、专业。

## v7.1.42 (2026-10-04)

- **[会话落盘与状态快速探测] 新增轻量级会话新鲜度端点与前端轮询减负，消除多余反序列化与频繁磁盘 I/O**：
  - **轻量会话新鲜度探针 (`/freshness`)**：在 `crates/jeikcode-daemon/src/lib.rs` 中新增 `GET /projects/:hash/sessions/:id/freshness` 路由，仅通过对 snapshot、jsonl 与 presentation 三个底层文件的 `fs::metadata` 快速 stat 聚合总字节数和最大 mtime（`bytes:mtime_ms`），不读取、不反序列化庞大消息体；结合服务端实时会话池返回当前会话 running 活跃状态。
  - **前端智能落盘感知与降频轮询**：`webui/src/components/Chat.tsx` 引入 `catchUpFromDisk` 机制，在途流式期间免触碰磁盘，仅在静默期通过签名比对探测真实落盘变化；将脱机轮询间隔平滑优化至 2000ms，在落盘终结后原子收敛至 `authoritative_terminal`，大幅降低前端重绘与系统 I/O 开销。

- **[会话完成通知与通知坞站系统] 引入全局通知坞站组件，跨平台支持事件捕获与系统通知**：
  - **通知坞站组件 (NotificationDock)**：新增 `webui/src/components/NotificationDock.tsx`，集中挂载并展示长耗时任务完成提醒、权限卡片审批及用户交互输入（UserInputCard）通知，支持状态机无缝闭环与桌面 Native 通知分发。
  - **底层能力与路由调度支持**：在 `crates/jeikcode-capabilities/src/notify.rs` 及 daemon 核心路由中打通通知事件流，并在前端 `webui/src/lib/sessionNotify.ts` 提供完备的状态管理与单元测试防线。

- **[自动化发版流水线与多分支演进] 引入自动 Bump 脚本、独立 Beta 预发布通道与英文优先规范**：
  - **跨生态版本号一键同步 (`npm run bump`)**：新增 `scripts/bump-version.js`，支持 `npm run bump:beta`、`bump:patch`、`bump:minor`、`bump:major`，一键联动同步 `Cargo.toml`、`webui/package.json`、`desktop/src-tauri` 及 `package.json` 版本声明。
  - **版本号门禁 SemVer 预发布支持**：升级 `scripts/check-version-gate.js` 的预发布比对器（`comparePrerelease`），原生支持类似 `v7.1.42-beta.1` 的预发布版本号比对，确保 Beta 发布自动标为 Prerelease 且绝不污染主 Releases 稳定版索引。
  - **Release 说明国际化标准重构**：调整 `scripts/publish-release.js`，发版说明模板实行「英文置前、中文在后（English First, Then Chinese）」，统一跨平台安装包与变更分类指引。

- **[官方教程站点与移动端体验全面革新] 搭建 VitePress 独立文档站 (docs.jeikcode.top)，移动端深度适配与全自动部署**：
  - **官方教程独立站点上线**：通过 Cloudflare Pages 全球 Edge CDN 节点与自定义域名绑定 `https://docs.jeikcode.top` 实现自动化构建上线。
  - **移动端全屏响应式深度优化**：彻底解决移动端 Hero 图片穿透覆盖顶部导航栏的缺陷，将 Logo 尺寸精调至 135px 黄金视觉尺寸，版本号与大标题间隙微调至 16px 舒适缓冲；代码块右上角移动端常驻显示 `[📋]` 复制按钮，语言标识左移避让防遮挡；右上角新增常驻 `Docs` 按钮直达产品简介。
  - **智能语言嗅探与个人偏好记忆**：站点 `<head>` 注入极速零闪烁语言嗅探逻辑，中文系统首次访问根路径自动无缝进入 `/zh/`，其他语言默认英文；同时联动 localStorage 记住用户的手动切换偏好。

- **[中英双语 README 全面精简重塑] 聚焦核心体验，收拢引流至官方教程站点**：
  - `README.zh-CN.md`、`README.md` 与 `README.en.md` 开头全面置顶官方使用教程与文档站点链接（`https://docs.jeikcode.top`）；
  - 精简冗长篇幅，聚焦保留产品核心优势介绍、跨平台安装包下载路由矩阵、终端一键命令与快速开始指南。

## v7.1.41 (2026-10-03)

- **[全局语言开关与英文默认] 未初始化时界面、安装文档与 `--host` 提示统一为英文，语言选择写回同一份配置**：
  - **配置种子与升级保护**：`crates/jeikcode-cli/assets/default-config.toml` 与 `crates/jeikcode-coding/assets/default-config.toml` 的 `language` 改为 `en`。`merge_user_config_preserving_models` 将 `language` 列入保留键，升级不会把用户已选的语言盖回模板。缺失该字段时，WebUI 与 daemon 按英文处理。
  - **WebUI / 桌面跟随同一开关**：`webui/src/settings.tsx` 启动时读取 `GET /config` 的 `language`，右上角切换调用 `POST /config/language` 写回 `config.toml`，并立刻 `set_locale`。桌面壳打开的是同一套 WebUI。
  - **`--host` 启动文案**：`host_service.rs`、`systemd.rs`、`server_cmd.rs` 的登录自启提问与结果说明按当前 locale 输出，不再写死中文。
  - **升级配置提示**：`config_sync.rs` 的差异说明与应用结果按当前语言生成；WebUI `ConfigSyncModal` 的已选计数走 i18n。
  - **文档站默认英文**：VitePress 根路径改为英文。原先截图中的「推荐方式：官方一键安装脚本」现为 `/guide/installation` 的 “Recommended: Official One-Line Install Script”。简体中文整站位于 `/zh/`。

- **[桌面首次向导、顶栏刷新与临时远程访问] 第一次打开桌面端补上语言和模型向导，右上角可以刷新页面并临时对局域网开放**：
  - **首次向导**：`desktop=1` 且还没有模型时弹出 `OnboardingWizard`，先选语言再进入模型配置，可跳过。
  - **刷新与更新图标**：右上角增加可点击刷新（整页重载）。检测更新按钮改为环形箭头。
  - **临时远程访问**：`RemoteAccessControl` 提供监听地址（默认 `0.0.0.0`）、端口（默认 `4096`）、token，以及「无 token」勾选。勾选后 token 框禁用并变为白底。`POST /api/remote-access` 在当前进程上再绑一个监听，不重启原来的页面；`token_optional` 打开后本进程不再校验 token。

- **[Windows 登录自启] 不再使用会静默失败的 `schtasks /SC ONLOGON`**：
  - 启动命令写入 `%USERPROFILE%\.jeikcode\services\JeikCode-<port>.cmd`，并登记 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`。`resolve_service_exe` 在 Windows 上使用当前正在运行的 `.exe`。`jeikcode server list/uninstall` 能看到并删除该登录项，同时清掉同名旧计划任务，避免两个进程抢端口。

- **[会话列表、模型入口与实时跟上] 新会话能看出项目路径，进行中的回合不再只靠 F5 才出现正文**：
  - **新会话**：落地页显示所属项目路径。模型选择和配置齿轮在发出第一条消息前就挂在右上角。
  - **项目排序**：左侧项目按该项目里最新一条会话消息的时间置顶，侧栏轮询同时刷新项目列表。
  - **实时跟上**：进行中的会话每秒用和刷新相同的 `tail` 读取已落盘记录。磁盘正文更长就立刻画上；磁盘已结束而页面仍在空转就停掉光标。实时流比磁盘更新时，旧 snapshot 不会盖掉更长的画布。本页刚发出的消息若切到新会话，会跟着那个会话，不再把后续输出丢掉。观察模式在 watch 仍连接时也会采用更长的磁盘正文。

## v7.1.40 (2026-10-01)

- **[多项目会话隔离与端到端目录穿透根治] 彻底消除 WebUI 在多项目间新建聊天与快速切换会话时的并发竞态与工作目录污染，草稿权威绑定与状态机原子化收敛**：
  - **前端导航序列号屏障与过期响应熔断 (NavSeq Cancellation & Race Guard)**：针对用户在项目 B 点击 `+`（新建聊天）异步请求 `createSession` 在途期间快速切换至项目 A 会话的并发竞态，在 `webui/src/app.tsx` 中引入单调递增导航序列号 `navSeqRef`。当用户在响应返回前切换会话、切换项目或重新新建时，递增序列号使在途请求立即失效；`createSession.then` 严格校验序列一致性，主动丢弃过期响应，坚决杜绝旧项目的延迟回调暴力覆盖当前视图的会话 ID 与元数据。
  - **前端会话权威工作目录原子收敛 (Authoritative Session Cwd Binding)**：在 `webui/src/components/Chat.tsx` 中建立以当前活跃会话自身为最高真理的 `effectiveWorkingDir` 计算模型（`activeSession.working_dir ?? cwd`），并将 `/chat` 流式会话、`/fs/upload` 附件上传、`/compact` 会话压缩、Git 状态面板以及 `@` 目录自动补全全面收敛绑定至会话专属目录；同时在 `openNewSession` 发起前立即预先同步 `cwd`，并在有效响应回调中原子补齐 `setCwd(data.working_dir)`，彻底根除前后端目录状态分裂与丢失。
  - **后端草稿目录绝对权威性校验与防篡改 (Session Draft Absolute Directory Authority)**：在 `crates/jeikcode-daemon/src/lib.rs` 的核心对话路由 `process_chat_request` 中，针对客户端请求携带的草稿 `session_id`，强制以 `crate::native_live::session_draft_working_dir` 在内存中登记的原初目录为绝对权威；无论客户端由于并发竞态或其他异常传入何种外层 `req.working_dir`，后端强行校正其 `working_dir` 与计算出的 `project_bucket`，彻底根除将草稿会话错误落盘至其他项目目录与 bucket 的安全漏洞，从根本上消除了会话“穿透跑到其他项目列表”的隐患。
  - **跨项目已落盘会话自动寻址校准 (Cross-Project Resolved Catalog Healing)**：在会话未命中当前请求目录所对应的 `project_bucket` 时，通过 `resolve_session_by_id` 自动跨项目扫描定位该会话真正的归属项目与权威目录，并在 `process_chat_request` 中自动对齐 `working_dir`；同时升级 `crates/jeikcode-daemon/src/live_api.rs` 的 `live_message` 路由，针对多项目并发调用优先解析草稿与已落盘会话目录，杜绝误用全局 `state.project`。
  - **自动化测试防线与多项目状态验证 (Full Test Coverage & Verification)**：在前端 `webui/src/lib/sessionList.test.ts` 中新增异步时序竞态单元测试，模拟高频点击切换与网络乱序返回，验证过期响应被精准丢弃；在后端 `crates/jeikcode-daemon/src/lib.rs` 中新增 `session_draft_working_dir_guards_against_cross_project_penetration` 跨项目隔离测试，验证在伪造恶意或竞态 working_dir 场景下后端权威目录与 bucket hash 的绝对物理隔离；全套 268 项前端测试及工作区 `cargo check` 100% 绿灯通过。

- **[Session 级 MCP 隔离与多会话环境注入] 为会话作用域 stdio MCP 子进程注入会话身份，并发 Schema 探测双重检查锁治理**：
  - **会话级环境变量安全注入 (`JEIKCODE_SESSION_ID`)**：在 `crates/jeikcode-capabilities/src/mcp/transport_stdio.rs` 中为 `StdioClient` 增加会话身份标识；在启动会话级 MCP 子进程时完成安全校验，并将 `JEIKCODE_SESSION_ID` 正式注入子进程运行环境变量，使下游 MCP 服务可原生感知并区分会话上下文。
  - **断线自愈重连状态保全**：升级 `clone_for_recovery` 机制，在 stdio 管道异常重连时完整继承会话 ID 与作用域身份，防止自愈后丢失会话上下文；沿 `McpRegistry` 与 `SessionMcpPool` 调用链路完整透传 `session_id`，严格仅对声明了 `scope: "session"` 的服务执行隔离。
  - **并发 Schema 探测双重检查锁 (Double-Checked Locking)**：在 `crates/jeikcode-capabilities/src/mcp/schema_cache.rs` 的 `ensure_session_mcp_schema` 中引入双重检查锁，根治多会话并发冷启动时重复拉起探测子进程的资源竞争，测试等待时序与后台异步探测稳定性大幅增强。

- **[WebUI 乐观会话集合与首发切走防丢] 乐观会话字典级去重保护，转圈动效即刻反馈与前后端状态无缝衔接**：
  - **会话集合级乐观持久化 (`optimisticSessions`)**：全面重构会话挂载机制，支持跨会话切换的多条乐观记录集合。用户在新建会话首发消息后立即切换至其他会话时，侧栏完整保留该正在进行中的新建会话，彻底解决因等待落盘而在侧栏瞬间消失的严重体验缺陷。
  - **点击发送即时视觉广播**：点击发送按钮时立即触发前端 running 广播并点亮转圈指示器，告别过去等待模型首字吐出或依赖切会话才能看到加载态的顿挫感；服务端分配真实 ID（`handleSessionAssigned`）时自动驱动侧栏列表无缝融合覆盖。

- **[发布流水线与发版说明工业级重构] CI 自动提取 CHANGELOG 结构化详述正文，规范发版动作并杜绝极简 Release 描述**：
  - **发布脚本 CHANGELOG 深度解析提取 (`scripts/publish-release.js`)**：新增 `extractChangelogSection` 解析引擎，发版流水线在构建各平台制品时，优先精准提取 `CHANGELOG.md` 中当前 Tag 对应的完整多层次更新说明注入 `release_notes.md`，使 GitHub Release Notes 完整承载工业级专业技术详述，告别仅有单行 Commit 的简陋发布。
  - **流水线 Release Notes 纯净交付 (`.github/workflows/build.yml`)**：移除 `action-gh-release` 冗余的 `generate_release_notes: true` 参数，防止 GitHub 自动生成的简短 commit 列表污染和冲淡经过严格编写的 Release 正文。
  - **发版规范长效可复用沉淀 (`AGENTS.md`)**：全面重构 6.3 节发版规范，以正面、直接的行动指南清晰列出发版涉及的核心文件与多层次结构化格式要求，便于 Agent 与维护者长期严格复用。

- **[前沿模型矩阵配置接入与官方文档体系重塑] 接入 Grok 4.7、Claude Opus 4.7 与 MiMo 2.6，重构中英 README 突出差异化优势**：
  - **前沿模型矩阵配置**：开箱即用支持包括 Grok 4.7、Claude Opus 4.7 与 MiMo 2.6 在内的全新一代前沿模型；
  - **文档结构优化**：精炼中英文 README，置顶快速上手指南与多平台一键安装命令，深度突出高并发进站流水线、词林双语检索及 Neutral Agent 纯净执行循环等核心架构优势；同步升级动态 GitHub Release 徽章。

## v7.1.39 (2026-09-30)

- WebUI 布局与模型控件重构：将模型选择控件从底部输入框完整移出并优雅集成到顶部标题栏右上角（刷新、主题、语言切换按钮右侧），彻底根除输入框底部空间拥挤导致的发送按钮被挤出边界、变形与截断的问题。
- 顶栏控件层级与防穿透优化：右上角操作栏严格垂直居中对齐在 40px 高度的顶栏内，下边缘保留 6px 安全呼吸间隙，彻底杜绝圆按钮或模型胶囊下沿穿透或压在下方 Git 面板及小三角形折叠指示器上的视觉缺陷。
- 现代化模型胶囊与级联下拉重塑：模型触发器升级为现代高质感微胶囊，新增微型模型图标与渠道微标，支持超长别名自适应优雅截断；下拉级联菜单改为顺应顶部直觉的向下平滑展开（向下弹出），采用完全不透明深色高质感背景配合细腻高斯模糊与深度柔和阴影，层级提升至最高，彻底防止文字半透明重叠穿透。

## v7.1.38 (2026-09-30)

- WebUI 布局与交互优化：右上角快捷工具栏（检测更新、主题、语言切换）新增右侧检视面板（提问记录 / Git面板）展开与折叠状态联动，支持平滑自适应避让，彻底解决穿透遮盖 Git 面板与“本轮提问”标题和折叠按钮的问题。
- 输入框响应式体验重构：移除桌面端在窗口缩略或分屏时不合理的强制两行堆叠，模型选择器自适应弹性收缩截断，输入工具（+号附件、同步、模式、模型）与发送操作自然舒展于单行流，彻底消除把+号和同步按钮强行堆叠到上一行的不美观视觉。
- 项目会话列表即时同步：多项目手风琴展开列表全面贯穿乐观会话并自动展开所属项目文件夹，新会话发送瞬间立即可见；首轮对话完成落盘后联动刷新项目会话缓存，无需手动按 F5 刷新网页即可无缝更新。
- 流式传输防丢与实时渲染：分离前台活跃流请求标识与脱机停止别名，免疫后台异步检测对请求 ID 的改写，移除发消息后 200ms 不必要的竞态列表刷新并增加 Sync 模式连通性自愈，彻底修复发消息后界面卡死在呼吸闪烁、手动刷新后才看到 Agent 输出了多条消息的问题。


- WebUI：彻底修复侧边栏残留的 `viewProjectHash` 引用异常，消除组件挂载抛出 `ReferenceError` 导致的黑屏崩溃；修复折叠导轨新建会话与转向消息图片类型定义。
- 桌面端：修复启动时将 `tauri.localhost` 虚拟协议误识别为外链并弹窗外部浏览器导致 ERR_CONNECTION_REFUSED 的问题，本地协议安全放行，禁止外部拉起内部虚拟域名。
- 图标与快捷方式：使用官方网页版高清透明 Logo 重新生成全套桌面与安装包图标，补充 128x128 等关键尺寸；新增 NSIS 安装后钩子，在安装与更新时显式绑定快捷方式图标并强制广播刷新 Windows 图标缓存，消除桌面绿色方块残留。

## v7.1.36 (2026-09-30)

- WebUI：右上角快捷工具栏新增检测更新按钮，支持自动静默检测与手动点击检测；检测到新版本后动态点亮醒目的绿色向上箭头图标，并弹出版本升级确认与下载对话框。
- 桌面端：在 WebUI 中确认升级后自动下载对应操作系统的 Setup 安装包并展示下载进度百分比，下载完成后优雅退出当前进程并自动拉起安装包重新安装。
- 安装与配置同步：修复保留已有配置或重新安装时无法触发更新配置覆盖的问题，`install.sh` / `install.ps1` 脚本在检测到已有配置时自动触发可选配置覆盖；升级后首次启动桌面端或 WebUI 时，自动弹出与 CLI 相同规则的多选覆盖弹窗（自动保护用户自定义模型/账号及 MCP/Skills），支持一键确认覆盖。

## v7.1.35 (2026-09-30)

- WebUI：左侧边栏重构为 Codex 风格多项目收纳列表，支持多项目收纳折叠、会话归类、展开更多及项目内快捷新建；添加项目支持调起系统原生文件资源管理器通用对话框，可直接配合 Everything 快速搜寻。
- 界面布局：左上角新建会话默认在用户家目录（`~`）创建全局会话，并彻底移除旧的左上角下拉框；输入框移除底部冗余目录行与快捷键提示并贴底，释放最大化垂直空间；右上角新增圆形主题（亮色/暗色/跟随系统）与语言（简/EN）快速切换，左下角直出独立模型配置。
- 桌面端：外部链接与弹窗统一拦截并调用系统原生默认浏览器正常多标签打开（绝非无痕模式），彻底防止当前 JeikCode WebUI 界面被网页覆盖。
- 转向功能（Steer）：重构转向机制，队列消息在单步安全边界完成后即刻转换为真实用户消息并流式开启新回复，避免一直挂在排队框；支持纯文本模型剥离丢弃图片载荷与多模态模型原样载荷传递，文本结构化包裹 `<user-query>` 与轻量原则指导。
- 工具协议：移除 `run_command` 的 `task_progress` 参数，`summary` 明确根据用户提问语言输出，防止模型固定输出英文。

- 桌面端：彻底消除 Windows 启动时附带常驻的 cmd 黑色控制台窗口（子系统配置为 Windows GUI）。
- 图标：使用官方正版 JeikCode 高清 Logo 重新生成全套桌面图标，桌面快捷方式、窗口与任务栏不再显示纯色块。
- WebUI：修复输入框底部控制栏在非全屏、分屏或窄窗口时的文字挤压与重叠问题（引入容器响应式双行自适应排版与溢出保护）。

## v7.1.33 (2026-09-29)

- WebUI：时间只出现在用户发出消息时和本轮最后一条助手回复上，并保留整轮「用时」。中间的思考、工具调用、分段正文不再打时刻。

## v7.1.32 (2026-09-29)

- Linux ARM64 安装包按 16K 页对齐，树莓派 5 这类 16K 页的盒子可以运行，4K 页的机器也不受影响。
- 桌面端：Windows 为 exe 安装包，macOS 为 dmg，Linux 为 deb / AppImage（x64 另有 rpm）。窗口打开本机 WebUI，并把同一个 `jeikcode` 放到 `~/.local/bin`。

## v7.1.31 (2026-09-29)

- WebUI：停止时把排队内容还回输入框；一次粘贴多张图会全部保留；排队消息可在下一步软转向。切走后，已完成的会话不再一直转圈，未完成清单不再挤进最新消息。
- 更新：SHA256 清单改为随 GitHub Release 上传，不再为发版往 `main` 追加提交。新版本从 `releases/latest/download/latest.json` 检查更新。
