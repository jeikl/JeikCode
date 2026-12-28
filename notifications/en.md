## Major Release: JeikCode v7.8.0-beta.0

This milestone prerelease delivers **faster responsiveness and lower resource usage** alongside major breakthroughs across **storage architecture, memory efficiency, provider ecosystem, reliability, and security**—with core optimizations **shared across Windows, macOS, and Linux**.

### 1. Extreme Memory Reduction: Core Service Down to 20.8 MB

![JeikCode v7.8.0-beta.0 real-world memory footprint](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-8-0-beta-0-memory.png)

| State | Measured / Typical Footprint |
| :--- | :--- |
| Cold-start core service (`jeikcode.exe`) | **`20.8 MB`** |
| Cold-start desktop shell (`jeikcode-desktop.exe`) | **`24.9 MB`** |
| Idle background standby | **~`16–50 MB`** |
| Active hot conversation | **~`170 MB`** |

- **Cross-platform wins**: On-demand SQLite `models.dev` catalog lookups, flattened code-intelligence graphs and compact symbols, tiered idle cache eviction/sleep, slimmer SQLite page caches, chunked IndexedDB, and deferred syntax-highlight spans dramatically improve low-RAM device compatibility.
- **Per-OS tuning**: All platforms default to their native OS `System` allocator (Windows switches to native `HeapAlloc` to eliminate segment retention bloat while keeping `JEIKCODE_ALLOCATOR=mimalloc` opt-in); macOS and Linux automatically enable SQLite `mmap` when effective RAM is ≥ 1.5 GiB.

### 2. Storage Overhaul: Sharded SQLite & 12x Faster Migration

- Migrated sessions from loose JSON files into a **sharded SQLite architecture** (auto-sized to `1 | 4 | 8` shards by memory, or up to `16` via `JEIKCODE_SQLITE_SHARDS`), backed by a global deduplicated media pool and unified `telemetry.db`.
- Fully preserves and indexes compaction, retry, error, warning, truncation, rate-limit, and timeout events alongside tool outputs, with `.tar.zst` archive backups and lossless one-click rollback.
- Parallelized batched migration cuts a real 1,092-session / 2.28 GB history from **~13 minutes to ~1 minute**, with an instant popup, background scanning, linear streaming progress, and quit-warning confirmation (minimizing to tray keeps migration running safely).

### 3. Rebuilt Model Setup: 337 Built-in Providers

- Redesigned the model and provider UI around decoupled Provider / Protocol / Account / Endpoint entities, adding one-click setup, searchable dropdowns, credential reuse and cloning, multimodal flags, smart ordering, and `None` display for disabled reasoning effort.

### 4. Compaction Reliability & Security Hardening

- Compaction summaries now use `ToolChoice::Auto` with automatic fallback to tool-free transcripts on deterministic 400 errors or repeated tool calls, plus budget gating, HTTP 413 retries, and cross-model downshift compaction.
- Remote access adds CIDR listen rules, token TTL, atomic rotation, and busy-aware restarts; the trusted desktop shell is exempt from TTL expiry and locks automatically on external token changes.

### 5. Streaming, Tools & Experience Polish

- Resolved `#137` by enforcing unified `(message_id, part_id, part_rev)` streaming identity/revision tracking, fixing dropped repeated text/punctuation/newlines and backend-driven canvas rendering glitches.
- Improved `code_explore`, `edit`, PTY stability, `System Rules.md` consistency checks, and OpenAI/Responses/Anthropic compatible APIs; simplified the system tray tooltip to `JeikCode`.

Switch to the **Beta** channel under Settings → Software Update to try `v7.8.0-beta.0`. Please avoid force-quitting while upgrading legacy session history (minimizing to tray is safe). Thank you for your support!
