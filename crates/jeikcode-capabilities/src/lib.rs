//! jeikcode-capabilities — **L1 capabilities** layered on the neutral
//! `jeikcode-kernel` (L0).
//!
//! # Layering rule (compile-enforced)
//!
//! This crate depends ONLY on `jeikcode-kernel` (L0) + third-party crates. It must
//! NEVER depend on `jeikcode-core` or any L2/L3 crate. That one-directional edge is
//! what keeps the kernel neutral: every *concrete* capability (a real provider, a
//! real tool, an MCP client, a skill loader) lives up here, never down in the
//! kernel. `cargo tree -p jeikcode-capabilities` must not contain `jeikcode-core`.
//!
//! # Capabilities are cargo-feature-gated
//!
//! A downstream embedder pulls in only what it needs, so e.g. a build that only
//! wants providers never compiles the (future) MCP/skills transitive deps:
//!   - `provider` (default): real [`LlmProvider`](jeikcode_kernel::provider::LlmProvider)
//!     adapters — OpenAI-compatible (GLM / DeepSeek / …), OpenAI Responses,
//!     Anthropic Messages (Claude), and Google Gemini.
//!   - (future) `tools`, `mcp`, `skills`, `codeintel`.

// Redirect `JEIKCODE_HOME` to a throwaway temp dir before libtest spawns any thread,
// so the crate's own unit tests never persist sessions/config/memory into the
// developer's real `~/.jeikcode`. Feature-independent (std + dev-deps only); kept at
// crate root so it is NOT inside a feature-gated module. Each `tests/*.rs` integration
// binary carries its own copy (separate binaries don't share this ctor).
#[cfg(test)]
#[ctor::ctor]
fn _isolate_jeikcode_home() {
    jeikcode_kernel::test_support::isolate_home();
}

/// Process-wide `jeikcode_config_reload` request flag. Always available so
/// daemon/TUI can observe it without the `tools` feature.
pub mod config_reload;

/// Reusable, provider-agnostic [`jeikcode_kernel::hook::LifecycleHooks`]
/// implementations (e.g. [`hooks::WireLogHooks`]). Depends only on the kernel, so it
/// is always available regardless of which capability features are enabled.
pub mod hooks;

/// Best-effort native-runtime datalog writer. It observes the final kernel request and
/// records the historical per-turn Markdown + per-round JSONL layout.
#[cfg(feature = "session")]
pub mod datalog;

/// The `<system-reminder>` convention — one constructor ([`reminder::system_reminder`]) so
/// every runtime-context injector wraps consistently and the wrapper can't be forgotten.
/// Dependency-free, so it is always available regardless of capability features.
pub mod reminder;

/// Claude-Code-compatible EXTERNAL hooks ([`cc_hooks::CCExternalHooks`]) — runs the
/// user's `hooks.json` commands on the kernel's [`LifecycleHooks`]/[`ToolMiddleware`]
/// seams (the port of core's hook engine onto the native stack). Opt-in: spawns
/// subprocesses, so it pulls `tokio/process` + `dirs`.
#[cfg(feature = "cc-hooks")]
pub mod cc_hooks;

/// Cache-friendly history compaction strategy ([`compaction::StubCompaction`]) — a
/// [`jeikcode_kernel::message::CompactionStrategy`] that stubs old tool results in place.
/// Kernel-only deps, so it is always available regardless of capability features.
pub mod compaction;

/// Unified capability enable/disable surface for MCP servers AND skills: one
/// [`control::CapItem`] model with GLOBAL + PROJECT scopes, backed by each family's
/// standard config file. Compiled when either family is present.
#[cfg(any(feature = "mcp", feature = "skills"))]
pub mod control;

/// Universal tool parameter schema sanitizer (MCP protocol leaks, bare objects, header cleanup).
/// Serde-only deps, so it is always available regardless of capability features.
pub mod schema_sanitizer;

/// Shared `$JEIKCODE_HOME` path resolution for the persisting capabilities — one
/// home for the rule (and for documenting its single known `sudo` divergence from
/// production). Internal; compiled only when a feature that persists needs it.
/// `provider` also needs it: the byte-level wire dump lands under `config_dir()/wire-dump`.
#[cfg(any(
    feature = "mcp",
    feature = "session",
    feature = "memory",
    feature = "provider",
    feature = "tools",
    feature = "skills",
    feature = "codeintel"
))]
pub(crate) mod paths;

/// Shared ignore policy for graph indexing, grep/glob and the sensitive-path
/// gate. One source of truth for scope ordering and noise/sensitive separation.
#[cfg(any(feature = "tools", feature = "codeintel"))]
pub(crate) mod ignore_policy;

/// Shared L1 process utilities (console-window suppression, `shell_command`,
/// UTF-8 locale, `is_running_as_admin`) — used here and by the CLI/TUI drivers, so
/// `capabilities` owns them without depending on `core`. `shell_command` +
/// `is_running_as_admin` mirror core's copies until core is retired (see module doc).
pub mod process_utils;

/// ONE home for Windows path normalization (native-canonical internally,
/// forward-slash at the LLM/UI boundary). `pub` so native drivers and L2 crates
/// (`review`, `clix`, `coding`) can reuse it. Local copy of
/// `core::tool::strip_verbatim_prefix` (L1 must not depend on `core`).
pub mod pathnorm;

/// Proxy policy for outbound HTTP clients — a self-contained mirror of
/// `core::proxy` (reads the process `JEIKCODE_PROXY_MODE` env) so native clients
/// honor `no_proxy` without `capabilities` depending on `core`. Compiled
/// whenever a reqwest-using capability is enabled.
#[cfg(any(feature = "provider", feature = "web", feature = "mcp"))]
pub(crate) mod proxy;

/// Process-wide shared asynchronous `reqwest::Client` connection pool with ALPN
/// HTTP/2 negotiation, trusted roots caching (#514), and cooldown-gated rebuilds.
#[cfg(any(feature = "provider", feature = "web", feature = "mcp"))]
pub mod http_pool;

/// Shared security enforcement helpers (outbound URL/IP/DNS SSRF policy).
#[cfg(any(feature = "provider", feature = "web", feature = "mcp"))]
pub mod security;

/// Ungated path helpers (leading-`~` expansion, home dir, Windows POSIX `/tmp`
/// and `/c/Users` mapping) shared by the `tools` and `codeintel` families so
/// model-supplied paths resolve identically across both — see [`pathutil`].
/// Free of any feature `cfg` because `codeintel` is independent of `tools`.
pub(crate) mod pathutil;

/// ONE source for the special directories JeikCode exports to shells and the
/// `$VAR` expansion of model-supplied paths: `tools::bash` injects
/// `$TMPDIR`/`$TMP`/`$TEMP`/`$DESKTOP` into every shell child and
/// `pathutil::resolve_path` expands the same names in tool paths, so the two can
/// no longer drift (on Windows the desktop is registry-backed — see
/// [`special_dirs::desktop_dir`]). Ungated (`dirs` is a baseline dependency); the
/// daemon reuses it for its shortcut list.
pub mod special_dirs;

/// Structured tool-argument errors + path-not-found "Did you mean?" enrichment.
/// Shared by `tools` and `codeintel` so model feedback is consistent.
pub mod tool_feedback;

/// Cross-platform atomic file write (tempfile → fsync → persist → parent-dir fsync).
/// Ported from `jeikcode-core`'s `fs_atomic` for the `plugin` feature (trust store).
/// Opt-in behind `feature = "plugin"` or `feature = "mcp"` (the mcp trust store
/// uses `atomic_write` for the security-sensitive `mcp_trust.json`).
#[cfg(any(feature = "plugin", feature = "mcp"))]
pub mod fs;

/// Plugin subsystem: loader / installer / marketplace / manifest / trust store.
/// Faithful port of `core::plugin` as a v2 migration target for the front-ends.
/// Synchronous (shells out to `git` via `std::process` — no async runtime).
/// Opt-in behind `feature = "plugin"`.
#[cfg(feature = "plugin")]
pub mod plugin;

// Shared argument repair module; preserves tools::repair alias without implicitly enabling tools.
#[cfg(any(feature = "tools", feature = "provider", feature = "session"))]
pub(crate) mod call_signals;

#[cfg(any(feature = "tools", feature = "provider", feature = "session"))]
pub mod argument_repair;

#[cfg(any(feature = "tools", feature = "provider", feature = "session"))]
mod shell_names;
#[cfg(any(feature = "tools", feature = "provider", feature = "session"))]
pub(crate) use shell_names::is_shell_tool_name;

#[cfg(feature = "provider")]
pub mod provider;

/// 统一多模态图片管线：高保真自适应比例压缩（对齐前端 `attachments.ts`）、全工具图片扫描、
/// `data:image` 内联提取与来源元数据标注（`read` / MCP / 自定义工具）。
#[cfg(any(feature = "tools", feature = "mcp"))]
pub mod image_pipeline;

/// Askpass: a Unix-domain-socket server + wrapper script that redirect the password
/// prompts of `sudo`/`ssh` children (spawned by the [`tools`] `bash` capability) to the
/// host UI instead of the tty. Unix-only — `sudo`/`ssh`'s `*_ASKPASS` mechanism does not
/// exist on Windows. The host (TUI/daemon) drives [`askpass::server::start`] +
/// [`askpass::set_env`]; the `bash` tool reads [`askpass::current_env`] to inject the env.
/// 仅在启用 `tools` 时编译（与 `bash` 消费方一致），确保 `--no-default-features` 等精简构建不因可选依赖 `jeikcode-config` 缺失而失败。
#[cfg(all(unix, feature = "tools"))]
pub mod askpass;

/// Desktop / terminal notifications: fires an OS-native or terminal-protocol notification
/// (kitty OSC 99, OSC 777, iTerm2 OSC 9, `notify-send`, `terminal-notifier`/`osascript`)
/// when a turn finishes or an approval is pending. A host (TUI/cli) feeds terminal-focus
/// state via [`notify::set_terminal_focus_state`] and maps its turn-stop reason
/// into [`notify::NotifyStopReason`] before calling [`notify::notify`]. Reads
/// `NotificationConfig` from the config leaf; carries no dependency on any engine crate.
#[cfg(feature = "notify")]
pub mod notify;

/// One-time project setup/install: scan → seed config → atomic writes (file-locked).
/// Reads i18n + Config from the config leaf. Opt-in (NOT default).
#[cfg(feature = "setup")]
pub mod setup;

/// Real, NEUTRAL coding [`Tool`](jeikcode_kernel::tool::Tool)s — fs `read`/`write`/
/// `edit`/`list` + `bash` + `grep`/`glob` — plus a generic
/// [`ApprovalMiddleware`](tools::ApprovalMiddleware). Each runs against the kernel's
/// minimal `ToolContext` with NO coding enrichments; see [`tools`] for the trust model.
#[cfg(feature = "tools")]
pub mod tools;

/// Code-intelligence capability: `code_explore` over 12 languages.
/// Opt-in `codeintel` feature (heavy grammar compilation). See [`codeintel`].
#[cfg(feature = "codeintel")]
pub mod codeintel;

/// Skills capability: a `*/SKILL.md` loader + the `use_skill` tool
/// (Claude-Code-compatible). Opt-in `skills` feature. See [`skills`].
#[cfg(feature = "skills")]
pub mod skills;

/// User-invoked slash commands (`commands/*.md`): discovery + `$ARGUMENTS` / `$N`
/// / `` !`cmd` `` template rendering. Separate from skills: a `SKILL.md` body is
/// always returned verbatim. Opt-in `commands` feature.
#[cfg(feature = "commands")]
pub mod commands;

/// MCP (Model Context Protocol) capability: connect external MCP servers over
/// stdio / HTTP(SSE) (with OAuth), discover their tools, and surface them as kernel
/// [`Tool`](jeikcode_kernel::tool::Tool)s (`mcp__{server}__{tool}`). Ported from
/// `jeikcode-core::mcp` with zero core dependency. Opt-in `mcp` feature. See [`mcp`].
#[cfg(feature = "mcp")]
pub mod mcp;

/// Session persistence + cross-session recall: a two-tier on-disk store (a per-turn
/// compacted `<id>.snapshot` for RESUME + an append-only, never-compacted `<id>.jsonl`
/// transcript for RECALL), driven entirely by kernel seams ([`SnapshotHook`](session::SnapshotHook)
/// / [`TranscriptHook`](session::TranscriptHook) on the `turn_complete` terminal hook, a
/// `recall` tool, a current-date injection hook). Wall-clock lives only here (the kernel
/// is clock-free). Opt-in `session` feature. See [`session`].
#[cfg(feature = "session")]
pub mod session;

/// User-driven persistent memory: the production `memory.md` store (global
/// `$JEIKCODE_HOME/memory.md` + per-project `<root>/.jeikcode/memory.md` — the SAME
/// files production reads/writes, so the two stacks share one memory) + a
/// [`MemoryHook`](memory::MemoryHook) that injects the merged entries as a frozen
/// synthetic-user prefix at `session_start` (resume reconciles in place). v1 has
/// NO model-facing remember/forget tools: the store is written by the user via
/// driver slash-commands. Opt-in `memory` feature. See [`memory`].
#[cfg(feature = "memory")]
pub mod memory;
