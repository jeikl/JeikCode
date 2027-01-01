//! Code-intelligence capability (L1): tree-sitter symbol extraction + a cross-file
//! code graph, exposed as the read-only `code_explore` tool.
//! Sibling of `tools`/`provider` — depends only on the kernel + tree-sitter/ignore.
//!
//! Incremental indexing lives in [`CodeIndex`]. Behind the opt-in `codeintel`
//! cargo feature (12 grammars = heavy C compilation).

use jeikcode_kernel::tool::{ToolRegistry, ToolResult};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Re-export the shared bilingual parser at the historical codeintel path.
pub use crate::bilingual_nlp;

pub mod comment_index;
pub mod explore;
pub mod graph;
pub mod index;
pub mod index_db;
pub mod index_log;
pub mod lang;
pub mod retrieval;
pub mod symbols;

pub use explore::CodeExploreTool;
pub use graph::{CodeGraph, Edge, EdgeKind, SymbolId, SymbolKind, SymbolNode, Visibility};
pub use index::{
    build_graph, disk_cache_path, has_nonempty_codegraph, init_workspace_index, CodeIndex,
    IndexReport,
};
pub use index_db::DISK_CACHE_REL_DB;
pub use lang::Lang;
pub use symbols::{extract_symbol, extract_symbols, skeleton, Symbol};

/// Operational mode for code-intelligence tools.
/// Fine-grained graph tools were removed; every mode mounts `code_explore`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CodeIntelMode {
    #[default]
    Unified,
}

impl CodeIntelMode {
    pub fn from_env_or_config(_env_val: Option<&str>, _config_mode: Option<&str>) -> Self {
        Self::Unified
    }
}

/// Model-facing codeintel tools (`code_explore`).
pub fn codeintel_unified_tool_names() -> &'static [&'static str] {
    &["code_explore"]
}

/// Same as [`codeintel_unified_tool_names`].
pub fn codeintel_tool_names() -> &'static [&'static str] {
    codeintel_unified_tool_names()
}

/// Returned by `code_explore` when the workspace has no
/// `.jeikcode/codegraph` index. Steers the model to inspect workspace
/// layout, distinguishes single vs multi-repo scenarios, and guides
/// direct or separated `jeikcode init --force` indexing.
pub fn no_codegraph_tool_guidance() -> &'static str {
    "当前目录下尚未建立代码图谱索引（`.jeikcode/codegraph` 不存在或为空）。\n\
     \n\
     【路由诊断与行动指引】：\n\
     1. 请先用 `read` 查看当前工作目录结构；\n\
     2. 场景 A（单一项目独立代码仓库）：若当前目录是明确的单一项目，请直接运行jeikcode init --force建立索引后重新调用此工具；\n\
     3. 场景 B（多项目综合文件夹 / 多个不相关仓库的汇总目录）：强烈不建议直接在多仓库综合根目录下建立全局索引！跨多个不相关项目建索引会导致大量的检索噪音、符号混淆与性能损耗；请分别进入具体的各个独立子仓库目录下运行 `jeikcode init --force`。唯一的例外是：如果这些子目录本身是同一个紧密协同项目的前后端（例如同一个全栈应用的前端与后端模块），此时请直接在当前目录执行jeikcode init --force；\n\
     4. 场景 C（系统大范围目录，如 `/`、`/root`、`~`）：不要再调用 `code_explore`，直接降级改用 `read` / `glob` / `grep` 等轻量工具。"
}

/// Register codeintel tools using default mode (or environment JEIKCODE_CODEINTEL_MODE).
pub fn register_codeintel_tools(reg: &mut ToolRegistry) {
    let env_mode = std::env::var("JEIKCODE_CODEINTEL_MODE").ok();
    let mode = CodeIntelMode::from_env_or_config(env_mode.as_deref(), None);
    register_codeintel_tools_with_mode(reg, &mode);
}

/// Process-wide bounded multi-slot code index pool keyed by canonical workspace root.
///
/// Each active workspace gets its own `Arc<CodeIndex>`, lock, and 5-minute idle timer so
/// alternating between backend/frontend or helper repos never thrashes a single slot,
/// while memory-adaptive `(max_slots, budget_approx_bytes)` (calibrated to ~2.4x OS
/// `Private`) plus a guaranteed floor of 1 slot caps total RAM and prevents mega-ERPs
/// from self-evicting.
static SHARED_CODE_INDEXES: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, Arc<CodeIndex>>>,
> = std::sync::OnceLock::new();

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

fn pool_limits_for(effective_mem_bytes: Option<u64>) -> (usize, u64) {
    match effective_mem_bytes {
        Some(b) if b < 1536 * MIB => (1, 0),
        Some(b) if b < 4 * GIB => (2, 65 * MIB),
        Some(b) if b <= 12 * GIB => (2, 100 * MIB),
        Some(_) | None => (3, 145 * MIB),
    }
}

fn code_index_pool_limits() -> (usize, u64) {
    pool_limits_for(crate::sys_mem::detect_effective_memory_bytes())
}

fn code_index_pool() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, Arc<CodeIndex>>>
{
    SHARED_CODE_INDEXES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Return (or lazily create) the dedicated `CodeIndex` slot for `root`.
pub fn shared_code_index_for(root: &Path) -> Arc<CodeIndex> {
    let key = canonical(root);
    let idx = {
        let mut map = code_index_pool().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(&key) {
            return Arc::clone(existing);
        }
        let created = Arc::new(CodeIndex::new());
        created.start_background_refresh();
        map.insert(key.clone(), Arc::clone(&created));
        created
    };
    evict_code_index_pool_overflow(Some(&key));
    idx
}

/// Compatibility helper returning the most-recently-accessed pool slot (or creating one).
pub fn shared_code_index() -> Arc<CodeIndex> {
    let mut map = code_index_pool().lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, best)) = map.iter().max_by_key(|(_, idx)| idx.last_access_instant()) {
        return Arc::clone(best);
    }
    let created = Arc::new(CodeIndex::new());
    created.start_background_refresh();
    map.insert(PathBuf::new(), Arc::clone(&created));
    created
}

/// Return an already-initialized slot without creating one (never allocates on idle paths).
pub fn peek_shared_code_index() -> Option<Arc<CodeIndex>> {
    let map = SHARED_CODE_INDEXES.get()?.try_lock().ok()?;
    map.values()
        .max_by_key(|idx| idx.approx_resident_bytes())
        .cloned()
}

/// Evict least-recently-used idle slots until both `slot_count <= max_slots` and
/// `total_approx_bytes <= budget_approx_bytes`, always keeping at least 1 slot.
pub(crate) fn evict_code_index_pool_overflow(keep_root: Option<&Path>) {
    let Some(cell) = SHARED_CODE_INDEXES.get() else {
        return;
    };
    let (max_slots, budget_bytes) = code_index_pool_limits();
    let keep_key = keep_root.map(canonical);
    let evicted_roots: Vec<PathBuf> = {
        let Ok(mut map) = cell.try_lock() else {
            return;
        };
        if map.len() <= 1 {
            return;
        }
        let mut total_bytes: u64 = map.values().map(|i| i.approx_resident_bytes()).sum();
        let mut evicted = Vec::new();
        while map.len() > 1
            && (map.len() > max_slots || (budget_bytes > 0 && total_bytes > budget_bytes))
        {
            let victim = map
                .iter()
                .filter(|(root, idx)| {
                    keep_key.as_deref() != Some(root.as_path())
                        && Arc::strong_count(idx) == 1
                        && !idx.is_building_any()
                })
                .min_by_key(|(_, idx)| idx.last_access_instant())
                .map(|(root, idx)| (root.clone(), idx.approx_resident_bytes()));
            let Some((victim_root, victim_bytes)) = victim else {
                break;
            };
            if map.remove(&victim_root).is_some() {
                total_bytes = total_bytes.saturating_sub(victim_bytes);
                evicted.push(victim_root);
            } else {
                break;
            }
        }
        evicted
    };
    for root in evicted_roots {
        explore::clear_query_cache_for_root(&root);
    }
}

/// Run per-slot two-tier idle eviction across all pool slots without initializing any.
pub fn sweep_idle_code_index(
    derived_ttl: std::time::Duration,
    graph_ttl: std::time::Duration,
) -> (bool, bool) {
    let Some(cell) = SHARED_CODE_INDEXES.get() else {
        return (false, false);
    };
    let mut any_tier1 = false;
    let mut any_tier2 = false;
    let mut drop_roots = Vec::new();
    let snapshot: Vec<(PathBuf, Arc<CodeIndex>)> = {
        let Ok(map) = cell.try_lock() else {
            return (false, false);
        };
        map.iter()
            .map(|(k, v)| (k.clone(), Arc::clone(v)))
            .collect()
    };
    for (root, idx) in snapshot {
        let (t1, t2) = idx.evict_idle_tiers(derived_ttl, graph_ttl);
        any_tier1 |= t1;
        if t2 {
            any_tier2 = true;
            drop_roots.push(root);
        }
    }
    let mut removed_roots = Vec::new();
    if !drop_roots.is_empty() {
        if let Ok(mut map) = cell.try_lock() {
            for root in drop_roots {
                if let Some(idx) = map.get(&root) {
                    if Arc::strong_count(idx) == 1 && !idx.is_building_any() {
                        map.remove(&root);
                        removed_roots.push(root);
                    }
                }
            }
            map.shrink_to_fit();
        }
    }
    for root in removed_roots {
        explore::clear_query_cache_for_root(&root);
    }
    (any_tier1, any_tier2)
}

/// Non-blocking snapshot of code-intelligence memory occupancy for `JEIKCODE_PERF_TRACE`.
pub fn memory_stats_json() -> serde_json::Value {
    let (max_slots, budget_bytes) = code_index_pool_limits();
    let mut slots_json = Vec::new();
    let mut total_approx_bytes = 0u64;
    let mut primary_index = serde_json::json!({ "initialized": false });
    let mut primary_bytes = 0u64;

    if let Some(cell) = SHARED_CODE_INDEXES.get() {
        if let Ok(map) = cell.try_lock() {
            for (root, idx) in map.iter() {
                let approx = idx.approx_resident_bytes();
                total_approx_bytes = total_approx_bytes.saturating_add(approx);
                let idle_secs = idx
                    .last_access_instant()
                    .map(|t| t.elapsed().as_secs())
                    .unwrap_or(0);
                let root_name = root
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                slots_json.push(serde_json::json!({
                    "root_name": root_name,
                    "approx_bytes": approx,
                    "idle_secs": idle_secs,
                    "building": idx.is_building_any(),
                }));
                if approx >= primary_bytes {
                    primary_bytes = approx;
                    primary_index = idx.memory_stats_json();
                }
            }
        }
    }
    serde_json::json!({
        "index": primary_index,
        "pool": {
            "slot_count": slots_json.len(),
            "max_slots": max_slots,
            "budget_approx_bytes": budget_bytes,
            "total_approx_bytes": total_approx_bytes,
            "slots": slots_json,
        },
        "shared_dbs": index_db::shared_dbs_stats(),
        "explore_caches": explore::explore_cache_stats(),
    })
}

/// Notify the owning workspace slot that a file was modified/created/deleted.
/// Pure lazy mode: never initializes `CodeIndex`, never parses ASTs, never clones
/// the graph, and never wakes a slept index. Uses longest-prefix matching so nested
/// subrepos only invalidate their own slot.
pub fn notify_code_index_file_changed(path: &Path, _content: Option<&str>) {
    let Some(cell) = SHARED_CODE_INDEXES.get() else {
        return;
    };
    let Ok(map) = cell.try_lock() else {
        return;
    };
    let norm_path = canonical(path);
    let target = map
        .iter()
        .filter(|(root, _)| !root.as_os_str().is_empty() && norm_path.starts_with(root))
        .max_by_key(|(root, _)| root.as_os_str().len())
        .map(|(_, idx)| Arc::clone(idx));
    drop(map);
    if let Some(index) = target {
        index.invalidate_warm_restat();
    }
}

/// Ask open code-graph SQLite handles to release idle page-cache memory.
pub fn shrink_idle_codeintel_db() {
    index_db::shrink_memory_shared_dbs();
}

/// Asynchronously prewarms the shared code index for `root` on a detached background thread.
/// Completely non-blocking to startup, LLM streaming, and TUI events, ensuring cold-start
/// queries execute in milliseconds.
///
/// Only runs when `{root}/.jeikcode/codegraph` already has a non-empty index.
/// Missing or empty graphs are never auto-created — the user must run
/// `jeikcode init .` for a first index. Incremental refresh of an existing
/// index stays in the background.
pub fn prewarm_code_index(root: &Path) {
    let root_buf = canonical(root);
    if !has_nonempty_codegraph(&root_buf) {
        return;
    }
    let index = shared_code_index_for(&root_buf);
    std::thread::Builder::new()
        .name("codeintel-prewarm".to_string())
        .spawn(move || {
            let _ = index.get(&root_buf);
            let _ = index.get_idf_stats(&root_buf);
            let _ = index.get_dirindex(&root_buf);
            // Large graphs: build the postings index off the first query's hot path.
            let _ = index.get_candidate_index(&root_buf);
            evict_code_index_pool_overflow(Some(&root_buf));
        })
        .ok();
}

/// Register `code_explore`. Mode is ignored (fine-grained tools retired).
pub fn register_codeintel_tools_with_mode(reg: &mut ToolRegistry, _mode: &CodeIntelMode) {
    reg.register(Arc::new(CodeExploreTool::new_shared()));
}

/// Canonicalize a path (resolve symlinks / `.`/`..`), falling back to the original on
/// error. The graph build AND the tool lookups both canonicalize, so a file referenced
/// via a different alias (e.g. macOS `/var` vs `/private/var`) still matches the graph's
/// stored paths instead of a false "not found".
///
/// Windows note: `std::fs::canonicalize` yields `\\?\E:\...` (extended-length
/// prefix) while the ignore-walker emits plain `E:\...` paths — the mismatch
/// breaks `strip_prefix(root)` (used for scope matching, relative display, and
/// dedup keys) and pollutes `DiskCache.root` / sidecars with `\\?\` noise.
/// We strip the prefix here so EVERY consumer (IndexState.root, disk caches,
/// code_explore lookups, path_matches_scope) sees one consistent
/// path form that matches the graph's stored file paths.
pub(crate) fn canonical(p: &Path) -> PathBuf {
    let c = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    crate::pathnorm::strip_verbatim_path(&c)
}

/// Lowercase, unify slashes, strip `\\?\` / trailing separators — matching key only.
pub(crate) fn normalize_path_for_match(p: &Path) -> String {
    let s = p.to_string_lossy();
    let stripped = s
        .strip_prefix(r"\\?\")
        .or_else(|| s.strip_prefix("//?/"))
        .unwrap_or(&s);

    let mut unified = stripped.replace('/', "\\").to_ascii_lowercase();
    while unified.len() > 1 && unified.ends_with('\\') {
        unified.pop();
    }
    unified
}

fn path_components(norm: &str) -> Vec<&str> {
    norm.split('\\')
        .filter(|c| !c.is_empty() && *c != "." && *c != "..")
        .collect()
}

fn is_windows_drive(c: &str) -> bool {
    let b = c.as_bytes();
    b.len() == 2 && b[1] == b':' && b[0].is_ascii_alphabetic()
}

/// True when `needle` appears as consecutive path components inside `haystack`.
fn components_contains(haystack: &[&str], needle: &[&str]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Relative indexed file vs canonical absolute scope (or the reverse): a suffix
/// of one side lines up with a prefix of the other, covering the entire remaining
/// shorter slice. Overlap of 1 is allowed only when that *is* the shorter path.
fn components_align(a: &[&str], b: &[&str]) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let shorter = a.len().min(b.len());
    for i in 0..a.len() {
        for j in 0..b.len() {
            let n = (a.len() - i).min(b.len() - j);
            if n == 0 {
                continue;
            }
            if a[i..i + n] != b[j..j + n] {
                continue;
            }
            // Entire remaining of at least one side must be consumed.
            if a.len() - i != n && b.len() - j != n {
                continue;
            }
            if n >= 2 || n == shorter {
                return true;
            }
        }
    }
    false
}

/// Multi-format scope match: relative vs absolute, `/` vs `\`, UNC prefix,
/// and segment-boundary alignment (so `coupon-mall-demo/backend/...` matches
/// `E:\code\agents\coupon-mall-demo\backend\...`). Does **not** expand to
/// the whole workspace when the scope is simply empty.
pub(crate) fn path_matches_scope(file_path: &Path, scope: &Path) -> bool {
    let f_norm = normalize_path_for_match(file_path);
    let sc_norm = normalize_path_for_match(scope);
    if f_norm.is_empty() || sc_norm.is_empty() {
        return false;
    }
    if f_norm == sc_norm {
        return true;
    }

    let fc = path_components(&f_norm);
    let sc = path_components(&sc_norm);
    if fc.is_empty() || sc.is_empty() {
        return false;
    }

    let fc: &[&str] = if is_windows_drive(fc[0]) {
        &fc[1..]
    } else {
        &fc
    };
    let sc: &[&str] = if is_windows_drive(sc[0]) {
        &sc[1..]
    } else {
        &sc
    };
    if fc.is_empty() || sc.is_empty() {
        return false;
    }

    components_contains(fc, sc) || components_contains(sc, fc) || components_align(fc, sc)
}

/// Human-readable path for CLI/logs. Windows `canonicalize` yields `\\?\E:\...`, which
/// looks like mojibake/noise on GBK consoles — strip the extended-length prefix.
pub(crate) fn path_for_display(p: &Path) -> String {
    let s = p.display().to_string();
    s.strip_prefix(r"\\?\")
        .or_else(|| s.strip_prefix("//?/"))
        .unwrap_or(&s)
        .to_string()
}

pub(crate) fn ok(content: impl Into<String>) -> ToolResult {
    ToolResult {
        call_id: String::new(),
        content: content.into(),
        is_error: false,
        images: vec![],
        exit_status: None,
        background_meta: None,
    }
}
pub(crate) fn err(content: impl Into<String>) -> ToolResult {
    ToolResult {
        call_id: String::new(),
        content: content.into(),
        is_error: true,
        images: vec![],
        exit_status: None,
        background_meta: None,
    }
}

/// Strip a UTF-8 BOM (U+FEFF) prefix from source text.
///
/// Windows editors (Notepad / VS Code with "UTF-8 with BOM") frequently save
/// files with a BOM; without stripping, the FIRST symbol / first line of every
/// parsed file carries a `\u{feff}` prefix that breaks symbol-name matching
/// (code_explore name bonus), line-number rendering, thesaurus
/// parsing, and reference scans on Windows.
pub(crate) fn strip_utf8_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_strips_windows_extended_length_prefix() {
        // Windows canonicalize yields `\\?\E:\...`; the ignore-walker emits
        // plain `E:\...`. The stripped form must match the walker form so
        // strip_prefix(root) / scope matching / dedup keys all agree.
        let p = Path::new(r"\\?\E:\code\agents\jeikcode");
        let c = canonical(p);
        let s = c.to_string_lossy();
        assert!(!s.starts_with(r"\\?\"), "prefix must be stripped, got: {s}");
        assert!(s.contains("E:"), "drive letter must survive: {s}");
        // Unix-style `//?/` variant is also stripped.
        let p2 = Path::new("//?/E:/code/agents");
        let c2 = canonical(p2);
        assert!(!c2.to_string_lossy().starts_with("//?/"));
    }

    #[test]
    fn canonical_keeps_plain_paths_unchanged() {
        // A normal (non-prefixed) path passes through untouched.
        let p = Path::new("E:/code/agents/jeikcode");
        let c = canonical(p);
        assert_eq!(c, PathBuf::from("E:/code/agents/jeikcode"));
    }

    #[test]
    fn path_matches_scope_aligns_absolute_scope_with_relative_index() {
        let rel = Path::new(
            "coupon-mall-demo/backend/src/main/java/com/demo/coupon/service/CouponBatchIssueService.java",
        );
        let abs_scope = Path::new(
            r"E:\code\agents\coupon-mall-demo\backend\src\main\java\com\demo\coupon\service",
        );
        assert!(
            path_matches_scope(rel, abs_scope),
            "canonicalized absolute scope must match a relative indexed file"
        );
        assert!(path_matches_scope(
            Path::new(
                r"E:\code\agents\coupon-mall-demo\backend\src\main\java\com\demo\coupon\service\CouponService.java"
            ),
            Path::new("coupon-mall-demo/backend/src/main/java/com/demo/coupon/service")
        ));
        assert!(!path_matches_scope(
            Path::new("jeikcode/crates/jeikcode-tuix/src/lib.rs"),
            abs_scope
        ));
    }

    #[test]
    fn no_codegraph_guidance_routing_instructions() {
        let g = no_codegraph_tool_guidance();
        assert!(g.contains("read"), "{g}");
        assert!(g.contains("code_explore"), "{g}");
        assert!(g.contains("jeikcode init --force"), "{g}");
        assert!(g.contains("单一项目"), "{g}");
        assert!(g.contains("前后端"), "{g}");
    }

    #[test]
    fn code_index_pool_limits_scale_with_memory() {
        assert_eq!(pool_limits_for(Some(512 * MIB)), (1, 0));
        assert_eq!(pool_limits_for(Some(1536 * MIB - 1)), (1, 0));
        assert_eq!(pool_limits_for(Some(2 * GIB)), (2, 65 * MIB));
        assert_eq!(pool_limits_for(Some(8 * GIB)), (2, 100 * MIB));
        assert_eq!(pool_limits_for(Some(32 * GIB)), (3, 145 * MIB));
        assert_eq!(pool_limits_for(None), (3, 145 * MIB));
    }
}
