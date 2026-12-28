//! `build_graph(root)` + the shared, lazily-built [`CodeIndex`] the graph tools hold.
//!
//! # Incremental model
//!
//! The index is a map of **per-file units** (parsed symbols + raw call sites). On each
//! refresh we walk the workspace, **re-parse only dirty/new files**, drop deleted ones,
//! then recompose the cross-file [`CodeGraph`] (symbol insert + call resolution).
//! Unchanged files keep their unit — so a `git pull` that touches a handful of sources
//! does not re-tree-sitter the whole monorepo.
//!
//! A background poller (started when codeintel tools register) keeps the last-used
//! workspace warm so the next tool call is usually already up to date.

use super::graph::{CodeGraph, Edge, EdgeKind, SymbolId, SymbolKind, SymbolNode, Visibility};
use super::lang::Lang;
use super::symbols::{
    extract_call_sites_from_tree, extract_symbols_from_tree, parse_source, CallSite, Symbol,
};
use super::{path_for_display, path_matches_scope};
use crate::ignore_policy::IgnorePolicy;
use ignore::WalkBuilder;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// How often the background refresher re-walks the last workspace (cheap fingerprint;
/// only dirty files are re-parsed). Debounced when recent edits occurred.
const BACKGROUND_REFRESH_SECS: u64 = 5;

/// Query-time safety valve: never re-tree-sitter thousands of files on a single
/// `code_explore`. Explicit `jeikcode init` / `--force` pass [`ReparseBudget::Unlimited`].
const MAX_REPARSE_PER_QUERY: usize = 128;

/// Parse-thread cap. Same as sibling `codegraph`'s `DEFAULT_PARSE_POOL_CAP`:
/// `clamp(max(3, cores) - 1, 1, 8)` — leave a core for the main thread / SQLite
/// writer, never more than 8, and a 2-core box still gets 2 parse workers.
const MAX_PARSE_THREADS: usize = 8;
/// Progress-print interval and the dirty-set size that triggers streaming
/// SQLite ingest. Parse itself is unbatched (work-stealing) so one large
/// file cannot freeze the counter the way a 256-file barrier did at 6144.
const PARSE_BATCH_FILES: usize = 256;
/// Persist-channel depth. Parse workers encode zstd themselves and send one
/// row at a time; this is back-pressure only, not a parse barrier.
/// 512 filled around ~14k files on the ERP corpus and froze progress; 2048
/// plus "report parse before persist-send" keeps the counter moving.
const PERSIST_QUEUE_CAP: usize = 2048;
/// A file taking this long is recorded as a stall candidate.
const SLOW_PARSE: Duration = Duration::from_millis(250);
/// 后台诊断日志记录的慢文件解析门槛（高于此值写入 Top-N 榜单，不影响主逻辑与进度展示）。
const DIAG_SLOW_PARSE: Duration = Duration::from_millis(15);
/// 缓存命中（无重解析/移除）但耗时达到该阈值时写入慢命中诊断。
pub(crate) const DIAG_SLOW_HIT_MS: u64 = super::index_log::SLOW_CACHE_HIT_LOG_MS;
/// Progress interval slower than this gets a stall footnote.
const SLOW_INTERVAL: Duration = Duration::from_millis(800);
/// SQLite upsert chunk. Sibling codegraph commits as results arrive; a single
/// 15k-row WAL transaction is the other half of the OOM.
const UNIT_WRITE_CHUNK: usize = 256;
/// Per-symbol caps. Keep CJK/SQL/CamelCase first (see `keep_priority_*`);
/// a plain first-N cut after `sort()` dropped `基本盘` behind ASCII columns.
const MAX_STRING_LITERALS_PER_SYMBOL: usize = 80;
const MAX_LITERAL_CHARS: usize = 1024;
const MAX_SQL_PREDICATES_PER_SYMBOL: usize = 48;

/// How many dirty files [`sync_units`] may re-parse in one pass.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ReparseBudget {
    /// `code_explore` / warm refresh: cap + prefer files under `path:`.
    Query,
    /// `jeikcode init` (with or without `--force`): parse every dirty file.
    Unlimited,
}

/// Unified internal path normalization for the code index.
/// Strips verbatim prefixes (`\\?\`), unifies slashes, and on Windows uppercases the drive letter.
pub fn normalize_index_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    let stripped = s
        .strip_prefix(r"\\?\")
        .or_else(|| s.strip_prefix("//?/"))
        .unwrap_or(&s);

    #[cfg(windows)]
    {
        let mut unified = stripped.replace('/', "\\");
        let bytes = unified.as_bytes();
        if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
            let mut chars: Vec<char> = unified.chars().collect();
            chars[0] = chars[0].to_ascii_uppercase();
            unified = chars.into_iter().collect();
        }
        PathBuf::from(unified)
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(stripped)
    }
}

/// 判断路径是否严格位于工作区 `root` 目录树内（按路径段比较，兼容 Windows 大小写与斜杠差异）。
fn path_within_root(root: &Path, path: &Path) -> bool {
    let norm_root = normalize_index_path(root);
    let norm_path = normalize_index_path(path);
    #[cfg(windows)]
    {
        let rc: Vec<_> = norm_root.components().collect();
        let pc: Vec<_> = norm_path.components().collect();
        if rc.is_empty() || pc.len() < rc.len() {
            return false;
        }
        pc.iter().zip(rc.iter()).all(|(p, r)| {
            p.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&r.as_os_str().to_string_lossy())
        })
    }
    #[cfg(not(windows))]
    {
        norm_path.starts_with(&norm_root)
    }
}

/// 剔除不属于工作区 `root` 的残留仓外单元与图谱符号，返回被清理的路径列表。
fn strip_out_of_root_units(
    root: &Path,
    units: &mut HashMap<PathBuf, FileUnit>,
    mut graph: Option<&mut CodeGraph>,
) -> Vec<PathBuf> {
    let mut purged: Vec<PathBuf> = units
        .keys()
        .filter(|p| !path_within_root(root, p))
        .cloned()
        .collect();
    for p in &purged {
        units.remove(p);
    }
    if let Some(g) = graph.as_deref_mut() {
        let graph_ext: Vec<PathBuf> = g
            .file_symbols
            .keys()
            .chain(g.file_mtimes.keys())
            .filter(|p| !path_within_root(root, p))
            .cloned()
            .collect();
        for p in graph_ext {
            if !purged.contains(&p) {
                purged.push(p);
            }
        }
        for p in &purged {
            g.remove_file(p);
        }
    }
    purged
}

/// In-memory unit schema version carried on [`DiskCache`]. Bump when AST
/// queries / `FileUnit` layout changes. On-disk store is SQLite (`index.v1.db`).
const DISK_CACHE_VERSION: u32 = 3;

/// Map a tree-sitter node-kind string to a [`SymbolKind`]. From production
/// `classify_symbol_kind`.
fn classify_symbol_kind(ts: &str) -> SymbolKind {
    match ts {
        "function_item"
        | "function_definition"
        | "function_declaration"
        | "func_literal"
        | "local_function_statement" => SymbolKind::Function,
        "method_definition"
        | "method_declaration"
        | "constructor_declaration"
        | "destructor_declaration"
        | "operator_declaration" => SymbolKind::Method,
        "struct_item" | "struct_specifier" | "struct_type" | "struct_declaration"
        | "record_declaration" => SymbolKind::Struct,
        "class_definition" | "class_declaration" | "class_specifier" => SymbolKind::Class,
        "trait_item" => SymbolKind::Trait,
        "interface_declaration" | "interface_type" => SymbolKind::Interface,
        "enum_item" | "enum_declaration" | "enum_specifier" | "enum_member_declaration" => {
            SymbolKind::Enum
        }
        "property_declaration" | "field_declaration" => SymbolKind::Property,
        "const_item" | "const_declaration" | "event_declaration" | "delegate_declaration" => {
            SymbolKind::Constant
        }
        "let_declaration" | "variable_declaration" | "static_item" => SymbolKind::Variable,
        "mod_item" | "module" | "namespace_declaration" | "file_scoped_namespace_declaration" => {
            SymbolKind::Module
        }
        "use_declaration" | "import_statement" | "import_declaration" => SymbolKind::Import,
        "type_item" | "type_alias_declaration" => SymbolKind::TypeAlias,
        "impl_item" => SymbolKind::Other("impl".to_string()),
        // JSX/TSX UI elements: `<el-button>`, `<CouponDialog />` → UiElement.
        "jsx_element" | "jsx_self_closing_element" | "element" | "self_closing_tag" => {
            SymbolKind::UiElement
        }
        other => SymbolKind::Other(other.to_string()),
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct RawCall {
    pub caller_name: String,
    /// caller's start_line — lets the build reconstruct the caller's exact id via `make_id`
    /// instead of a name lookup (removes a scan and fixes wrong-caller attribution).
    pub caller_line: usize,
    pub callee_name: String,
    pub line: usize,
}

/// Attribute call sites to the innermost enclosing Function/Method symbol.
fn attribute_calls(syms: &[Symbol], sites: Vec<super::symbols::CallSite>) -> Vec<RawCall> {
    // Pre-filter callables once — attribution is O(sites × callables), not O(sites × all_syms).
    let callables: Vec<&Symbol> = syms
        .iter()
        .filter(|s| {
            matches!(
                classify_symbol_kind(&s.kind),
                SymbolKind::Function | SymbolKind::Method
            )
        })
        .collect();
    let mut calls = Vec::with_capacity(sites.len());
    for site in sites {
        let caller = callables
            .iter()
            .filter(|s| s.start_line <= site.line && site.line <= s.end_line)
            .max_by_key(|s| s.start_line);
        if let Some(caller) = caller {
            if caller.name != site.callee_name {
                calls.push(RawCall {
                    caller_name: caller.name.clone(),
                    caller_line: caller.start_line,
                    callee_name: site.callee_name,
                    line: site.line,
                });
            }
        }
    }
    calls
}

fn parse_yaml_config(path: &Path, source: &str) -> Option<(Vec<SymbolNode>, Vec<RawCall>)> {
    let mut nodes = Vec::new();
    let lines: Vec<&str> = source.lines().collect();

    for (idx, line) in lines.iter().enumerate() {
        let line_num = idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }

        if let Some(pos) = trimmed.find(':') {
            let key = trimmed[..pos]
                .trim()
                .trim_start_matches("- ")
                .trim_matches('"')
                .trim_matches('\'');
            if !key.is_empty() && key.len() >= 3 && !key.contains(' ') {
                let kind = if key.contains("plugin")
                    || key.contains("reminder")
                    || key.contains("middleware")
                    || key.contains("hook")
                {
                    SymbolKind::PluginDeclaration
                } else {
                    SymbolKind::ConfigProperty
                };
                nodes.push(SymbolNode {
                    id: CodeGraph::make_id(path, key, line_num),
                    name: Arc::from(key),
                    kind,
                    visibility: Visibility::Public,
                    file: Arc::from(path),
                    start_line: line_num,
                    end_line: (line_num + 3).min(lines.len()),
                    signature: Some(trimmed.into()),
                    ..Default::default()
                });
            }
        } else if trimmed.starts_with("- ") {
            let val = trimmed[2..].trim().trim_matches('"').trim_matches('\'');
            if !val.is_empty() && val.len() >= 3 && !val.contains(' ') {
                nodes.push(SymbolNode {
                    id: CodeGraph::make_id(path, val, line_num),
                    name: Arc::from(val),
                    kind: SymbolKind::PluginDeclaration,
                    visibility: Visibility::Public,
                    file: Arc::from(path),
                    start_line: line_num,
                    end_line: line_num,
                    signature: Some(trimmed.into()),
                    ..Default::default()
                });
            }
        }
    }

    if nodes.is_empty() {
        None
    } else {
        Some((nodes, Vec::new()))
    }
}

fn parse_toml_config(path: &Path, source: &str) -> Option<(Vec<SymbolNode>, Vec<RawCall>)> {
    let mut nodes = Vec::new();
    let lines: Vec<&str> = source.lines().collect();

    for (idx, line) in lines.iter().enumerate() {
        let line_num = idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }

        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let section = trimmed.trim_matches('[').trim_matches(']').trim();
            if !section.is_empty() {
                nodes.push(SymbolNode {
                    id: CodeGraph::make_id(path, section, line_num),
                    name: Arc::from(section),
                    kind: SymbolKind::ConfigProperty,
                    visibility: Visibility::Public,
                    file: Arc::from(path),
                    start_line: line_num,
                    end_line: line_num,
                    signature: Some(trimmed.into()),
                    ..Default::default()
                });
            }
        } else if let Some(eq_pos) = trimmed.find('=') {
            let key = trimmed[..eq_pos]
                .trim()
                .trim_matches('"')
                .trim_matches('\'');
            if !key.is_empty() && key.len() >= 2 && !key.contains(' ') {
                nodes.push(SymbolNode {
                    id: CodeGraph::make_id(path, key, line_num),
                    name: Arc::from(key),
                    kind: SymbolKind::ConfigProperty,
                    visibility: Visibility::Public,
                    file: Arc::from(path),
                    start_line: line_num,
                    end_line: line_num,
                    signature: Some(trimmed.into()),
                    ..Default::default()
                });
            }
        }
    }

    if nodes.is_empty() {
        None
    } else {
        Some((nodes, Vec::new()))
    }
}

fn parse_markdown_doc(path: &Path, source: &str) -> Option<(Vec<SymbolNode>, Vec<RawCall>)> {
    let mut nodes = Vec::new();
    let lines: Vec<&str> = source.lines().collect();

    for (idx, line) in lines.iter().enumerate() {
        let line_num = idx + 1;
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            let title = trimmed.trim_start_matches('#').trim();
            if !title.is_empty() && title.len() >= 2 {
                nodes.push(SymbolNode {
                    id: CodeGraph::make_id(path, title, line_num),
                    name: Arc::from(title),
                    kind: SymbolKind::Module,
                    visibility: Visibility::Public,
                    file: Arc::from(path),
                    start_line: line_num,
                    end_line: (line_num + 5).min(lines.len()),
                    signature: Some(trimmed.into()),
                    docstring: Some(title.into()),
                    ..Default::default()
                });
            }
        }
    }

    if nodes.is_empty() {
        None
    } else {
        Some((nodes, Vec::new()))
    }
}

fn parse_json_config(path: &Path, source: &str) -> Option<(Vec<SymbolNode>, Vec<RawCall>)> {
    let mut nodes = Vec::new();
    let lines: Vec<&str> = source.lines().collect();

    for (idx, line) in lines.iter().enumerate() {
        let line_num = idx + 1;
        let trimmed = line.trim();
        if let Some(colon) = trimmed.find(':') {
            let key = trimmed[..colon].trim().trim_matches('"').trim_matches('\'');
            if (key.contains("plugin")
                || key.contains("middleware")
                || key.contains("name")
                || key.contains("main")
                || key.contains("scripts"))
                && key.len() >= 3
            {
                let val_part = trimmed[colon + 1..]
                    .trim()
                    .trim_matches(',')
                    .trim_matches('"')
                    .trim_matches('\'');
                let sym_name = if !val_part.is_empty()
                    && val_part.len() >= 3
                    && !val_part.starts_with('{')
                    && !val_part.starts_with('[')
                {
                    format!("{key}::{val_part}")
                } else {
                    key.to_string()
                };
                nodes.push(SymbolNode {
                    id: CodeGraph::make_id(path, &sym_name, line_num),
                    name: Arc::from(sym_name.as_str()),
                    kind: SymbolKind::PluginDeclaration,
                    visibility: Visibility::Public,
                    file: Arc::from(path),
                    start_line: line_num,
                    end_line: line_num,
                    signature: Some(trimmed.into()),
                    ..Default::default()
                });
            }
        }
    }

    if nodes.is_empty() {
        None
    } else {
        Some((nodes, Vec::new()))
    }
}

/// One tree-sitter parse → symbols + calls (was two full parses per file).
fn parse_file(path: &Path, source: &str) -> Option<(Vec<SymbolNode>, Vec<RawCall>)> {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let ext_lower = ext.to_ascii_lowercase();
        if ext_lower == "xml" {
            if let Some(xml_res) = parse_xml_mapper(path, source) {
                return Some(xml_res);
            }
        } else if ext_lower == "yml" || ext_lower == "yaml" {
            if let Some(yaml_res) = parse_yaml_config(path, source) {
                return Some(yaml_res);
            }
        } else if ext_lower == "json" {
            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if file_name.contains("package.json")
                || file_name.contains("config")
                || file_name.contains("plugin")
            {
                if let Some(json_res) = parse_json_config(path, source) {
                    return Some(json_res);
                }
            }
        } else if ext_lower == "toml" {
            if let Some(toml_res) = parse_toml_config(path, source) {
                return Some(toml_res);
            }
        } else if ext_lower == "md" || ext_lower == "markdown" {
            if let Some(md_res) = parse_markdown_doc(path, source) {
                return Some(md_res);
            }
        } else if matches!(ext_lower.as_str(), "vue" | "svelte" | "astro") {
            // SFC dual-parse: `<script>` block → TSX (component logic + imports),
            // `<template>` block → HTML element tags (buttons/titles/UI nodes).
            if let Some(sfc) = parse_sfc(path, source, &ext_lower) {
                return Some(sfc);
            }
        } else if matches!(ext_lower.as_str(), "css" | "scss" | "less" | "sass") {
            // Stylesheet: textual class/id/at-rule extraction (zero new deps).
            if let Some(css_res) = parse_css_styles(path, source) {
                return Some(css_res);
            }
        }
    }

    let lang = Lang::detect(path)?;
    if !lang.is_indexed() {
        return None;
    }
    let tree = parse_source(source, lang)?;
    let raw = extract_symbols_from_tree(source, lang, &tree)?;
    let sites = extract_call_sites_from_tree(source, lang, &tree);
    let calls = attribute_calls(&raw, sites);
    let mut nodes: Vec<SymbolNode> = raw
        .iter()
        .map(|s| SymbolNode {
            id: CodeGraph::make_id(path, &s.name, s.start_line),
            name: Arc::from(s.name.as_str()),
            kind: classify_symbol_kind(&s.kind),
            visibility: Visibility::Unknown,
            file: Arc::from(path),
            start_line: s.start_line,
            end_line: s.end_line,
            ..Default::default()
        })
        .collect();

    // `vite.config.ts` / `next.config.mjs` 等 `export default defineConfig({...})`
    // 配置文件没有常规声明节点；兜底生成模块节点，让注释、字符串与代理等配置词可被检索。
    if nodes.is_empty() {
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_js_ts_config = matches!(lang, Lang::TypeScript | Lang::Tsx | Lang::JavaScript)
            && (fname.contains(".config.") || fname == "config.ts" || fname == "config.js");
        if is_js_ts_config && !source.trim().is_empty() {
            let line_count = source.lines().count().max(1);
            let stem = path
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("config");
            nodes.push(SymbolNode {
                id: CodeGraph::make_id(path, stem, 1),
                name: Arc::from(stem),
                kind: SymbolKind::ConfigProperty,
                visibility: Visibility::Public,
                file: Arc::from(path),
                start_line: 1,
                end_line: line_count,
                docstring: Some(
                    source
                        .lines()
                        .take(20)
                        .collect::<Vec<_>>()
                        .join("\n")
                        .into(),
                ),
                ..Default::default()
            });
            for (idx, line) in source.lines().enumerate() {
                let trimmed = line.trim();
                if let Some(colon) = trimmed.find(':') {
                    let key = trimmed[..colon].trim().trim_matches('"').trim_matches('\'');
                    if matches!(
                        key,
                        "server" | "proxy" | "build" | "resolve" | "alias" | "plugins" | "define"
                    ) {
                        nodes.push(SymbolNode {
                            id: CodeGraph::make_id(path, key, idx + 1),
                            name: Arc::from(key),
                            kind: SymbolKind::ConfigProperty,
                            visibility: Visibility::Public,
                            file: Arc::from(path),
                            start_line: idx + 1,
                            end_line: (idx + 6).min(line_count),
                            signature: Some(trimmed.chars().take(120).collect::<String>().into()),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    // Extract comment blocks and bind to symbol nodes by physical line proximity with source inspection
    let comment_blocks = super::comment_index::extract_comment_blocks(source);
    super::comment_index::bind_comments_to_symbols_with_source(&mut nodes, &comment_blocks, source);

    // Enrich micro-structures (string literals, SQL/QS clauses, AST metrics)
    enrich_symbol_microstructure(&mut nodes, source);

    Some((nodes, calls))
}

/// SFC (Single-File Component) dual-parse for `.vue` / `.svelte` / `.astro`.
///
/// Splits the file into its `<script>…</script>` and `<template>…</template>`
/// blocks, parses the script as TSX (component logic, imports, methods) and the
/// template as HTML (element tags → `UiElement` symbols for buttons/titles/UI
/// nodes), then merges the two symbol sets with line offsets so line numbers
/// stay file-absolute. `<style>` blocks are intentionally skipped here (CSS
/// class extraction is a separate textual pass; see `parse_css_styles`).
///
/// Falls back to a plain TSX parse of the whole file when the script/template
/// split fails (non-SFC content, malformed blocks).
fn parse_sfc(path: &Path, source: &str, _ext: &str) -> Option<(Vec<SymbolNode>, Vec<RawCall>)> {
    let script = extract_sfc_block(source, "script");
    let template = extract_sfc_block(source, "template");

    let mut nodes: Vec<SymbolNode> = Vec::new();
    let mut calls: Vec<RawCall> = Vec::new();

    // 1. `<script>` → TSX symbol extraction (with line offset).
    if let Some((body, start_line)) = script {
        if let Some((raw_syms, raw_calls)) = parse_sfc_tsx_block(&body) {
            // Shift symbol lines to file-absolute BEFORE call attribution, so
            // `attribute_calls` (line-enclosure matching) works on real lines.
            let shifted_syms: Vec<Symbol> = raw_syms
                .iter()
                .map(|s| Symbol {
                    name: s.name.clone(),
                    kind: s.kind.clone(),
                    start_line: s.start_line + start_line - 1,
                    end_line: s.end_line + start_line - 1,
                    start_byte: s.start_byte,
                    end_byte: s.end_byte,
                })
                .collect();
            let shifted_sites: Vec<CallSite> = raw_calls
                .iter()
                .map(|c| CallSite {
                    callee_name: c.callee_name.clone(),
                    line: c.line + start_line - 1,
                })
                .collect();
            calls.extend(attribute_calls(&shifted_syms, shifted_sites));
            for s in shifted_syms {
                nodes.push(SymbolNode {
                    id: CodeGraph::make_id(path, &s.name, s.start_line),
                    name: Arc::from(s.name.as_str()),
                    kind: classify_symbol_kind(&s.kind),
                    visibility: Visibility::Unknown,
                    file: Arc::from(path),
                    start_line: s.start_line,
                    end_line: s.end_line,
                    ..Default::default()
                });
            }
        }
    }

    // 2. `<template>` → HTML element tags (`UiElement`).
    if let Some((body, start_line)) = template {
        if let Some((raw_syms, _)) = parse_sfc_html_block(&body) {
            for s in raw_syms {
                let l = s.start_line + start_line - 1;
                nodes.push(SymbolNode {
                    id: CodeGraph::make_id(path, &s.name, l),
                    name: Arc::from(s.name.as_str()),
                    kind: SymbolKind::UiElement,
                    visibility: Visibility::Public,
                    file: Arc::from(path),
                    start_line: l,
                    end_line: s.end_line + start_line - 1,
                    ..Default::default()
                });
            }
        }
    }

    if nodes.is_empty() {
        return None;
    }
    // Dedup by (name, line) — script and template rarely collide, but a
    // `Component` variable in script vs `<Component>` tag in template would.
    nodes.sort_by(|a, b| a.start_line.cmp(&b.start_line).then(a.name.cmp(&b.name)));
    nodes.dedup_by(|a, b| a.name == b.name && a.start_line == b.start_line);

    // Bind comments across the whole file (both blocks).
    let mut comment_blocks = super::comment_index::extract_comment_blocks(source);
    comment_blocks.sort_by_key(|b| b.start_line);
    super::comment_index::bind_comments_to_symbols_with_source(&mut nodes, &comment_blocks, source);

    // Enrich micro-structures (string literals, SQL/QS clauses, AST metrics)
    enrich_symbol_microstructure(&mut nodes, source);

    Some((nodes, calls))
}

fn enrich_symbol_microstructure(nodes: &mut [SymbolNode], source: &str) {
    let lines: Vec<&str> = source.lines().collect();

    for sym in nodes.iter_mut() {
        // Vue/HTML templates emit hundreds of 1-line UiElement nodes; scanning
        // them for SQL/literals is wasted CPU on ERP-scale frontends.
        if matches!(
            sym.kind,
            SymbolKind::UiElement | SymbolKind::Import | SymbolKind::Module
        ) {
            continue;
        }
        let sym_start = sym.start_line.saturating_sub(1);
        let sym_end = sym.end_line.min(lines.len());
        if sym_start >= lines.len() || sym_start > sym_end {
            continue;
        }

        let sym_lines = &lines[sym_start..sym_end];
        let mut literals = Vec::new();
        let mut sqls = Vec::new();
        let mut branches = 0usize;

        for (idx, &line) in sym_lines.iter().enumerate() {
            let line_num = sym.start_line + idx;
            let trimmed = line.trim();

            // Branch detection
            if trimmed.contains("case ")
                || trimmed.contains("if ")
                || trimmed.contains("if(")
                || trimmed.contains("else if")
                || trimmed.contains("elif ")
                || trimmed.contains("switch")
                || trimmed.contains("match ")
                || trimmed.contains("=>")
            {
                branches += 1;
            }

            // String literal extraction (double quote and single quote)
            extract_literals_from_line(trimmed, &mut literals);

            // SQL / QS predicate detection
            if is_sql_or_qs_clause(trimmed) {
                let mut raw_clause = trimmed.to_string();
                truncate_to_char_boundary(&mut raw_clause, MAX_LITERAL_CHARS);
                let fields: Box<[Box<str>]> = extract_sql_fields(trimmed)
                    .into_iter()
                    .map(String::into_boxed_str)
                    .collect();
                sqls.push(super::graph::SqlPredicate {
                    raw_clause: raw_clause.into_boxed_str(),
                    target_fields: fields,
                    line: line_num,
                });
            }
        }

        literals.sort();
        literals.dedup();
        keep_priority_literals(&mut literals, MAX_STRING_LITERALS_PER_SYMBOL);
        for lit in &mut literals {
            truncate_to_char_boundary(lit, MAX_LITERAL_CHARS);
        }
        keep_priority_sqls(&mut sqls, MAX_SQL_PREDICATES_PER_SYMBOL);

        let has_sql = !sqls.is_empty();
        let is_dto = matches!(
            sym.kind,
            SymbolKind::Property | SymbolKind::ConfigProperty | SymbolKind::Variable
        ) || (sym.kind == SymbolKind::Class
            && branches == 0
            && !has_sql
            && sym_lines
                .iter()
                .all(|l| !l.contains("while") && !l.contains("for")));

        let is_active = (branches >= 1
            || has_sql
            || matches!(
                sym.kind,
                SymbolKind::Function | SymbolKind::Method | SymbolKind::SqlStatement
            ))
            && !is_dto;

        sym.metrics = super::graph::AstMetrics {
            cyclomatic_complexity: 1 + branches,
            branch_count: branches,
            has_sql_or_qs: has_sql,
            is_pure_dto: is_dto,
            is_active_logic: is_active,
        };
        sym.string_literals = literals.into_iter().map(String::into_boxed_str).collect();
        sym.sql_predicates = sqls.into_boxed_slice();
    }
}

fn extract_literals_from_line(line: &str, out: &mut Vec<String>) {
    // Char-wise: a byte walk turns 汉字 into Latin-1 garbage, so `基本盘`
    // never matches at query time even if we keep the slot.
    let chars: Vec<char> = line.chars().collect();
    let mut in_str = false;
    let mut quote_char = '"';
    let mut buf = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if in_str {
            if ch == '\\' && i + 1 < chars.len() {
                buf.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if ch == quote_char {
                in_str = false;
                let trimmed = buf.trim();
                if trimmed.len() >= 2 && !is_trivial_literal(trimmed) {
                    out.push(trimmed.to_string());
                }
                buf.clear();
            } else {
                buf.push(ch);
            }
        } else if ch == '"' || (ch == '\'' && !is_char_literal_at(&chars, i)) {
            in_str = true;
            quote_char = ch;
        }
        i += 1;
    }
}

fn is_char_literal_at(chars: &[char], idx: usize) -> bool {
    idx + 2 < chars.len() && chars[idx + 2] == '\''
}

fn has_cjk_char(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c,
            '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}'
        )
    })
}

fn has_camel_ident(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_uppercase())
        && s.chars().any(|c| c.is_ascii_lowercase())
        && s.chars().filter(|c| c.is_ascii_alphabetic()).count() >= 6
}

/// Prefer CJK / SQL / CamelCase over an alphabetic first-N cut.
/// ERP methods dump 80+ ASCII column names first; `基本盘` sits at the tail
/// and was dropped when we `sort` + `truncate`.
fn literal_keep_priority(s: &str) -> u32 {
    let mut p = s.chars().count().min(40) as u32;
    if has_cjk_char(s) {
        p += 1000;
    }
    if is_sql_or_qs_clause(s) {
        p += 200;
    }
    if has_camel_ident(s) {
        p += 80;
    }
    p
}

fn keep_priority_literals(literals: &mut Vec<String>, cap: usize) {
    if literals.len() <= cap {
        return;
    }
    literals.sort_by(|a, b| {
        literal_keep_priority(b)
            .cmp(&literal_keep_priority(a))
            .then_with(|| b.len().cmp(&a.len()))
    });
    literals.truncate(cap);
}

fn sql_keep_priority(p: &super::graph::SqlPredicate) -> u32 {
    let mut s = p.raw_clause.chars().count().min(80) as u32;
    if has_cjk_char(&p.raw_clause) {
        s += 1000;
    }
    if p.target_fields
        .iter()
        .any(|f| has_camel_ident(f) || has_cjk_char(f))
    {
        s += 200;
    }
    if has_camel_ident(&p.raw_clause) {
        s += 80;
    }
    s
}

fn keep_priority_sqls(sqls: &mut Vec<super::graph::SqlPredicate>, cap: usize) {
    if sqls.len() <= cap {
        return;
    }
    sqls.sort_by(|a, b| {
        sql_keep_priority(b)
            .cmp(&sql_keep_priority(a))
            .then_with(|| a.line.cmp(&b.line))
    });
    sqls.truncate(cap);
    sqls.sort_by_key(|p| p.line);
}

/// Byte cap that never panics on CJK (ERP Chinese string literals).
/// `String::truncate(n)` requires a char boundary; a 240-byte cut can land
/// in the middle of a 3-byte 汉字 and abort `jeikcode init`.
fn truncate_to_char_boundary(s: &mut String, max_bytes: usize) {
    if s.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
}

fn is_trivial_literal(s: &str) -> bool {
    const TRIVIAL: &[&str] = &[
        "",
        " ",
        "\n",
        "\t",
        "true",
        "false",
        "null",
        "undefined",
        "0",
        "1",
        "utf-8",
        "utf8",
    ];
    TRIVIAL.contains(&s) || s.chars().all(|c| c.is_ascii_punctuation())
}

fn is_sql_or_qs_clause(line: &str) -> bool {
    let upper = line.to_ascii_uppercase();
    (upper.contains("SELECT ") && upper.contains("FROM "))
        || (upper.contains("WHERE ") || upper.contains(" AND ") || upper.contains(" OR "))
        || (upper.contains("EXISTS(") || upper.contains("EXISTS ("))
        || (upper.contains(" IN (") || upper.contains(" IN("))
        || (upper.contains("BETWEEN ") && upper.contains(" AND "))
        || (upper.contains("JOIN ") && upper.contains(" ON "))
        || line.contains(".Where(")
        || line.contains(".Select(")
        || line.contains(".OrderBy(")
        || line.contains("SugarParameter")
        || line.contains("SqlSugar")
}

fn extract_sql_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    for token in line.split(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '_') {
        let t = token.trim();
        if let Some(pos) = t.find('.') {
            let field = &t[pos + 1..];
            if field.len() >= 3 && !field.chars().all(|c| c.is_ascii_digit()) {
                fields.push(field.to_string());
            }
        }
    }
    fields
}

/// Extract a `<tag>…</tag>` block's body + its 1-based start line.
/// Handles `<script setup>` / `<template lang="pug">` opening tags.
fn extract_sfc_block(source: &str, tag: &str) -> Option<(String, usize)> {
    let lines: Vec<&str> = source.lines().collect();
    let mut start_line = None;
    let mut depth = 0usize;
    let mut body = String::new();
    for (idx, line) in lines.iter().enumerate() {
        let line_num = idx + 1;
        let trimmed = line.trim();
        if start_line.is_none() {
            if trimmed.starts_with(&format!("<{tag}")) && !trimmed.starts_with(&format!("</{tag}"))
            {
                start_line = Some(line_num);
                // After the `>` of the opening tag, the rest of the line is body.
                if let Some(gt) = trimmed.find('>') {
                    let rest = trimmed[gt + 1..].trim();
                    if !rest.is_empty() {
                        body.push_str(rest);
                        body.push('\n');
                    }
                } else {
                    // Multi-line opening tag: next line starts the body.
                    depth = 1;
                }
                continue;
            }
        } else if trimmed.starts_with(&format!("<{tag}"))
            && !trimmed.starts_with(&format!("</{tag}"))
        {
            depth += 1;
        } else if trimmed.starts_with(&format!("</{tag}")) {
            if depth == 0 {
                // This line is the closing tag; body ends before it.
                return Some((body, start_line?));
            }
            depth -= 1;
        } else {
            body.push_str(line);
            body.push('\n');
        }
    }
    // Reached EOF without a close (malformed) — still return what we have.
    if start_line.is_some() {
        Some((body, start_line?))
    } else {
        None
    }
}

/// Parse an SFC script body as TSX (symbols + call sites).
fn parse_sfc_tsx_block(body: &str) -> Option<(Vec<Symbol>, Vec<CallSite>)> {
    let tree = parse_source(body, Lang::Tsx)?;
    let raw = extract_symbols_from_tree(body, Lang::Tsx, &tree)?;
    let sites = extract_call_sites_from_tree(body, Lang::Tsx, &tree);
    Some((raw, sites))
}

/// Parse an SFC template body as HTML (element tags only).
fn parse_sfc_html_block(body: &str) -> Option<(Vec<Symbol>, Vec<CallSite>)> {
    let tree = parse_source(body, Lang::Html)?;
    let raw = extract_symbols_from_tree(body, Lang::Html, &tree)?;
    Some((raw, Vec::new()))
}

/// Textual CSS/SCSS/LESS/SASS selector extraction (zero new tree-sitter deps).
///
/// Character-scan each line for:
/// - `.class` selectors (anywhere — handles `.a .b` spacing, `.a,.b` commas,
///   single-line nesting like `@media { .x { … } }`, and `:pseudo` stripping)
/// - `#id` selectors (kept as `#id`)
/// - `@keyframes name` animation names
///
/// Every hit becomes a `UiElement` symbol so a natural-language query for a
/// class name ("coupon-panel" / 优惠券面板 via thesaurus) can recall the
/// stylesheet. Property values like `0.5` or `color: red` produce no hits
/// (a `.` only starts a class when followed by a letter/underscore/CJK).
fn parse_css_styles(path: &Path, source: &str) -> Option<(Vec<SymbolNode>, Vec<RawCall>)> {
    let mut nodes: Vec<SymbolNode> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for (idx, line) in source.lines().enumerate() {
        let line_num = idx + 1;
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let ch = chars[i];
            if (ch == '.' || ch == '#') && i + 1 < chars.len() && chars[i + 1].is_ascii_alphabetic()
            {
                let mut j = i + 1;
                while j < chars.len()
                    && (chars[j].is_ascii_alphanumeric() || chars[j] == '-' || chars[j] == '_')
                {
                    j += 1;
                }
                let ident: String = chars[i + 1..j].iter().collect();
                if ident.len() >= 2 {
                    let name = if ch == '#' {
                        format!("#{ident}")
                    } else {
                        ident
                    };
                    let key = format!("{name}@{line_num}");
                    if seen.insert(key) {
                        nodes.push(SymbolNode {
                            id: CodeGraph::make_id(path, &name, line_num),
                            name: Arc::from(name.as_str()),
                            kind: SymbolKind::UiElement,
                            visibility: Visibility::Public,
                            file: Arc::from(path),
                            start_line: line_num,
                            end_line: line_num,
                            ..Default::default()
                        });
                    }
                }
                i = j;
            } else if ch == '@' {
                // `i` is a *char* index into `chars`. Never slice `line[i..]` —
                // a preceding multi-byte char (e.g. `·` U+00B7 at bytes 9..11)
                // makes `i` land mid-character and panic `jeikcode init`.
                const KEYFRAMES: &[char] = &['@', 'k', 'e', 'y', 'f', 'r', 'a', 'm', 'e', 's'];
                if chars[i..].starts_with(KEYFRAMES) {
                    let mut j = i + KEYFRAMES.len();
                    while j < chars.len() && chars[j].is_whitespace() {
                        j += 1;
                    }
                    let start = j;
                    while j < chars.len()
                        && (chars[j].is_ascii_alphanumeric() || chars[j] == '-' || chars[j] == '_')
                    {
                        j += 1;
                    }
                    let name: String = chars[start..j].iter().collect();
                    if !name.is_empty() {
                        let key = format!("@{name}@{line_num}");
                        if seen.insert(key) {
                            nodes.push(SymbolNode {
                                id: CodeGraph::make_id(path, &name, line_num),
                                name: Arc::from(name.as_str()),
                                kind: SymbolKind::UiElement,
                                visibility: Visibility::Public,
                                file: Arc::from(path),
                                start_line: line_num,
                                end_line: line_num,
                                ..Default::default()
                            });
                        }
                    }
                    i = j;
                } else {
                    i += 1;
                }
            } else {
                i += 1;
            }
        }
    }

    if nodes.is_empty() {
        None
    } else {
        Some((nodes, Vec::new()))
    }
}

fn parse_xml_mapper(path: &Path, source: &str) -> Option<(Vec<SymbolNode>, Vec<RawCall>)> {
    let mut nodes = Vec::new();
    let lines: Vec<&str> = source.lines().collect();

    let mut namespace = String::new();
    for line in &lines {
        if let Some(pos) = line.find("namespace=") {
            let rest = &line[pos + 10..];
            if let Some(quote) = rest.chars().next() {
                if quote == '"' || quote == '\'' {
                    if let Some(end) = rest[1..].find(quote) {
                        namespace = rest[1..=end].to_string();
                    }
                }
            }
        }
    }

    if namespace.is_empty()
        && !source.contains("<select")
        && !source.contains("<insert")
        && !source.contains("<update")
        && !source.contains("<delete")
    {
        return None;
    }

    for (idx, line) in lines.iter().enumerate() {
        let line_num = idx + 1;
        let trimmed = line.trim();
        for tag in &["<select", "<insert", "<update", "<delete"] {
            if trimmed.starts_with(tag) {
                if let Some(id_pos) = trimmed.find("id=") {
                    let rest = &trimmed[id_pos + 3..];
                    if let Some(quote) = rest.chars().next() {
                        if quote == '"' || quote == '\'' {
                            if let Some(end) = rest[1..].find(quote) {
                                let id = &rest[1..=end];
                                let sym_name = if !namespace.is_empty() {
                                    format!("{namespace}::{id}")
                                } else {
                                    id.to_string()
                                };
                                nodes.push(SymbolNode {
                                    id: CodeGraph::make_id(path, &sym_name, line_num),
                                    name: Arc::from(sym_name.as_str()),
                                    kind: SymbolKind::SqlStatement,
                                    visibility: Visibility::Public,
                                    file: Arc::from(path),
                                    start_line: line_num,
                                    end_line: (line_num + 5).min(lines.len()),
                                    signature: Some(trimmed.into()),
                                    ..Default::default()
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    if nodes.is_empty() {
        None
    } else {
        Some((nodes, Vec::new()))
    }
}

/// Extensions walked into the graph (matches production's full language matrix).
pub const INDEXED_EXTS: &[&str] = &[
    "rs", "py", "pyi", "js", "jsx", "mjs", "cjs", "ts", "mts", "cts", "tsx", "vue", "go", "java",
    "c", "h", "cc", "cpp", "cxx", "hpp", "hh", "cs", "php", "phtml", "kt", "kts", "swift", "dart",
    "rb", "scala", "sc", "sol", "lua", "tf", "tfvars", "erl", "hrl", "r", "nix", "xml", "sql",
    "yml", "yaml", "json", "toml", "md", "markdown",
    // Frontend stylesheets + SFC flavors: textual selector extraction (zero deps).
    "css", "scss", "less", "sass", "svelte", "astro", "html",
];

pub fn is_indexed_ext(ext: &str) -> bool {
    INDEXED_EXTS.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

/// Directory basenames skipped even when not covered by `.gitignore` (common on
/// C#/Node/Rust monorepos that ship without ignore rules, or when agents open a
/// parent folder that contains build outputs).
const SKIP_DIR_NAMES: &[&str] = &[
    // `bin` is not in this list. Rust `src/bin`, Ruby `bin/`, and npm `bin/`
    // are source. MSBuild output is `bin/Debug` and `bin/Release`, pruned by
    // `should_prune_index_dir` plus `.codegraphignore`.
    "obj",
    "node_modules",
    "target",
    "dist",
    "build",
    ".git",
    ".vs",
    ".idea",
    "TestResults",
    "coverage",
    // `wwwroot` is ASP.NET static source (site.js, css), not a build dump.
    "bower_components",
    "jspm_packages",
    "vendor",
    // In-tree npm UI kits. `element-ui/2.0.5/lib/index.js` is a 500KB+ UMD
    // bundle named `index.js` (not `*.min.js`) that tree-sitter can chew for
    // 40s+ and balloon RSS by ~3GB.
    "element-ui",
    "element-plus",
    "__pycache__",
    ".venv",
    "venv",
    "site-packages",
    ".nuget",
    ".next",
    ".turbo",
    ".cache",
    "publish",
    "out",
    // WebUI user uploads: gitignored attachments, not project source.
    ".jeikcode_store",
];

/// Skip huge / minified / generated sources that blow up tree-sitter time.
const MAX_INDEX_FILE_BYTES: u64 = 768 * 1024;
/// JS/CSS UMD bundles are far denser than C#; 256KB already means a vendor kit,
/// not application source. The ERP `element-ui/.../lib/index.js` is 564KB.
const MAX_WEB_ASSET_BYTES: u64 = 256 * 1024;

fn max_index_file_bytes(path: &Path) -> u64 {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("js" | "mjs" | "cjs" | "css" | "jsx") => MAX_WEB_ASSET_BYTES,
        _ => MAX_INDEX_FILE_BYTES,
    }
}

fn skip_index_file(_root: &Path, path: &Path, len: u64, policy: &IgnorePolicy) -> bool {
    is_generated_source(path)
        || path_under_skip_dir(path)
        || policy.is_ignored_for_graph(path)
        || len == 0
        || len > max_index_file_bytes(path)
        || is_minified_web_bundle(path, len)
}

/// One-line UMD/`lib/index.js` kits are not named `*.min.js` but still explode
/// tree-sitter. Peek only JS/CSS above 32KB.
fn is_minified_web_bundle(path: &Path, len: u64) -> bool {
    const PEEK_MIN: u64 = 32 * 1024;
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let ext = ext.to_ascii_lowercase();
    if !matches!(ext.as_str(), "js" | "mjs" | "cjs" | "css" | "jsx") {
        return false;
    }
    if len < PEEK_MIN {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 4096];
    let Ok(n) = std::io::Read::read(&mut f, &mut buf) else {
        return false;
    };
    n > 0 && buf[..n].iter().filter(|&&b| b == b'\n').count() < 4
}

/// Generated / designer C# sources — huge and low value for call-graph tools.
fn is_generated_source(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".designer.cs")
        || lower.ends_with(".g.cs")
        || lower.ends_with(".g.i.cs")
        || lower.ends_with(".assemblyattributes.cs")
        || lower.contains(".min.")
        || lower.ends_with(".min.js")
        || lower.ends_with(".min.css")
        || lower.ends_with(".bundle.js")
        || lower.ends_with(".map")
}

fn should_skip_dir_name(name: &str) -> bool {
    SKIP_DIR_NAMES.iter().any(|s| s.eq_ignore_ascii_case(name))
}

fn should_skip_dir(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(should_skip_dir_name)
}

fn is_msbuild_config_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "debug" | "release" | "relwithdebinfo" | "minsizerel"
    )
}

fn parent_name_is_bin_or_obj(comps: &[std::path::Component<'_>], index: usize) -> bool {
    let is_bin_or_obj = |i: usize| {
        comps
            .get(i)
            .and_then(|c| c.as_os_str().to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("bin") || n.eq_ignore_ascii_case("obj"))
    };
    index > 0 && (is_bin_or_obj(index - 1) || (index > 1 && is_bin_or_obj(index - 2)))
}

fn is_codegraph_internal_dir(comps: &[std::path::Component<'_>], index: usize) -> bool {
    let cur = comps.get(index).and_then(|c| c.as_os_str().to_str());
    let prev = index
        .checked_sub(1)
        .and_then(|i| comps.get(i))
        .and_then(|c| c.as_os_str().to_str());
    cur.is_some_and(|n| n.eq_ignore_ascii_case("codegraph"))
        && prev.is_some_and(|p| p.eq_ignore_ascii_case(".jeikcode"))
}

/// Prune a directory during an index walk.
///
/// A directory named `bin` is kept: it is source for Rust, Ruby, and npm.
/// `Debug` / `Release` are pruned only when they sit under `bin/` or `obj/`
/// (`App/bin/Debug`, `App/bin/x64/Release`), which is MSBuild output.
fn should_prune_index_dir(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if should_skip_dir_name(name) {
        return true;
    }
    let comps: Vec<_> = path.components().collect();
    let last = comps.len().saturating_sub(1);
    is_codegraph_internal_dir(&comps, last)
        || (is_msbuild_config_name(name) && parent_name_is_bin_or_obj(&comps, last))
}

fn path_under_skip_dir(p: &Path) -> bool {
    let comps: Vec<_> = p.components().collect();
    comps.iter().enumerate().any(|(i, c)| {
        let Some(name) = c.as_os_str().to_str() else {
            return false;
        };
        should_skip_dir_name(name)
            || is_codegraph_internal_dir(&comps, i)
            || (is_msbuild_config_name(name) && parent_name_is_bin_or_obj(&comps, i))
    })
}

/// A walked source file + the inputs to its staleness fingerprint.
struct Walked {
    path: PathBuf,
    /// mtime in NANOSECONDS — coarse whole seconds would miss a same-second edit and
    /// serve a stale graph.
    mtime_ns: u128,
    /// file length — defends against a same-instant edit whose mtime didn't move (content
    /// length almost always changes on a real edit).
    len: u64,
}

/// Discover all git repository roots within `workspace`:
/// 1. The workspace root itself (if it has `.git`);
/// 2. Any subdirectories (monorepo packages / submodules / sibling git clones) containing `.git`.
fn discover_all_git_roots(workspace: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let norm_ws = normalize_index_path(workspace);
    if workspace.join(".git").exists() {
        roots.push(norm_ws.clone());
    }

    // Traverse directory tree up to depth 3 to find nested git repositories
    let mut stack = vec![(workspace.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth >= 3 {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || should_skip_dir(e.file_name().as_os_str()) {
                continue;
            }
            let norm_p = normalize_index_path(&p);
            if p.join(".git").exists() {
                if !roots.contains(&norm_p) {
                    roots.push(norm_p);
                }
                // Do not recurse deeper inside a found git root
            } else {
                stack.push((p, depth + 1));
            }
        }
    }
    roots.sort();
    roots.dedup();
    roots
}

/// Walk `root` (assumed already canonical) for indexable source files + staleness inputs.
fn collect_files(root: &Path) -> Vec<Walked> {
    let policy = IgnorePolicy::load_deep(root);
    collect_files_with_policy(root, &policy)
}

/// Same walk, but reuse the workspace policy. Used by the warm `discover_new_files`
/// path: treating a freshly-created subdirectory as a new ignore-policy root would
/// silently drop workspace-level `.codegraphignore` / `.jeikcode` rules.
fn collect_files_with_policy(root: &Path, policy: &IgnorePolicy) -> Vec<Walked> {
    let git_roots = discover_all_git_roots(root);
    if !git_roots.is_empty() {
        use std::collections::HashSet;
        let mut all_files = Vec::new();
        let mut seen = HashSet::new();

        for gr in &git_roots {
            if let Some(files) = collect_files_via_git_root(root, gr, policy) {
                for w in files {
                    if seen.insert(w.path.clone()) {
                        all_files.push(w);
                    }
                }
            }
        }

        // If root itself has no .git, or if some subtrees are outside git roots,
        // use fallback walk to pick up loose un-git'd files in the workspace.
        if !root.join(".git").exists() {
            let fallback_files = collect_files_fallback(root, policy);
            for w in fallback_files {
                if seen.insert(w.path.clone()) {
                    all_files.push(w);
                }
            }
        }

        if !all_files.is_empty() {
            all_files.sort_by(|a, b| a.path.cmp(&b.path));
            return all_files;
        }
    }

    collect_files_fallback(root, policy)
}

fn collect_files_via_git_root(
    workspace_root: &Path,
    git_root: &Path,
    policy: &IgnorePolicy,
) -> Option<Vec<Walked>> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(&[
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ])
    .current_dir(git_root);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }

    use rayon::prelude::*;
    let raw = output.stdout;
    let paths: Vec<&[u8]> = raw.split(|&b| b == 0).filter(|p| !p.is_empty()).collect();

    let out: Vec<Walked> = paths
        .into_par_iter()
        .filter_map(|rel_bytes| {
            let rel_str = std::str::from_utf8(rel_bytes).ok()?;
            let full_p = git_root.join(rel_str);
            let ext_ok = full_p
                .extension()
                .and_then(|e| e.to_str())
                .map(is_indexed_ext)
                .unwrap_or(false);
            if !ext_ok {
                return None;
            }
            let md = std::fs::metadata(&full_p).ok()?;
            if !md.is_file() {
                return None;
            }
            let len = md.len();
            if skip_index_file(workspace_root, &full_p, len, policy) {
                return None;
            }
            let mtime_ns = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let norm_path = normalize_index_path(&full_p);
            Some(Walked {
                path: norm_path,
                mtime_ns,
                len,
            })
        })
        .collect();

    Some(out)
}

/// 预先收集全局及工作区 `.jeikcode` 下的附加忽略文件，避免对每个未索引子目录重复 stat。
fn collect_extra_ignore_files(root: &Path) -> Vec<PathBuf> {
    let mut ignores = Vec::new();
    let global_config = crate::paths::config_dir();
    for name in [
        ".codegraphignore",
        ".codegraignore",
        ".codegraphignore.graph",
        ".codegraignore.graph",
    ] {
        let p = global_config.join(name);
        if p.is_file() {
            ignores.push(p);
        }
    }
    for name in [".codegraphignore", ".codegraphignore.graph"] {
        let p = root.join(".jeikcode").join(name);
        if p.is_file() {
            ignores.push(p);
        }
    }
    ignores
}

fn collect_files_fallback(root: &Path, policy: &IgnorePolicy) -> Vec<Walked> {
    let extra_ignores = collect_extra_ignore_files(root);
    collect_walkbuilder_files_counted(root, root, policy, &extra_ignores, None)
        .0
        .unwrap_or_default()
}

/// 统一 `WalkBuilder` 遍历辅助函数；设置 `stop_after = Some((max_valid, max_raw_entries))` 时
/// 会在超出阈值瞬间提前终止迭代，避免扫完数万文件后再整包丢弃。
fn collect_walkbuilder_files_counted(
    workspace_root: &Path,
    walk_dir: &Path,
    policy: &IgnorePolicy,
    extra_ignores: &[PathBuf],
    stop_after: Option<(usize, usize)>,
) -> (Option<Vec<Walked>>, usize) {
    let mut out = Vec::new();
    let policy_filter = policy.clone();
    let mut builder = WalkBuilder::new(walk_dir);
    // 嵌套子仓库拥有独立 `.git`，不要向上继承外层 `.gitignore`（如 `/sub/`）导致漏索引。
    let is_nested_git_repo = walk_dir != workspace_root && walk_dir.join(".git").exists();
    builder
        .hidden(true)
        .parents(!is_nested_git_repo)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .add_custom_ignore_filename(".codegraphignore")
        .add_custom_ignore_filename(".codegraignore")
        .add_custom_ignore_filename(".codegraphignore.graph")
        .add_custom_ignore_filename(".codegraignore.graph");

    for ig in extra_ignores {
        builder.add_ignore(ig);
    }

    let mut visited_files = 0usize;
    for entry in builder
        .filter_entry(move |e| {
            // Prune known build/vendor directories early (gitignore may be missing).
            if e.depth() > 0 && e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                !should_prune_index_dir(e.path()) && !policy_filter.is_ignored_for_graph(e.path())
            } else {
                true
            }
        })
        .build()
        .flatten()
    {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        if let Some((_, max_raw)) = stop_after {
            visited_files += 1;
            if visited_files > max_raw {
                return (None, visited_files);
            }
        }
        let ext_ok = p
            .extension()
            .and_then(|e| e.to_str())
            .map(is_indexed_ext)
            .unwrap_or(false);
        if !ext_ok {
            continue;
        }
        if is_generated_source(p) {
            continue;
        }
        let md = entry.metadata().ok();
        let len = md.as_ref().map(|m| m.len()).unwrap_or(0);
        if skip_index_file(workspace_root, p, len, policy) {
            continue;
        }
        let mtime_ns = md
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        out.push(Walked {
            path: normalize_index_path(p),
            mtime_ns,
            len,
        });
        if let Some((max_valid, _)) = stop_after {
            if out.len() > max_valid {
                return (None, visited_files);
            }
        }
    }
    if stop_after.is_none() {
        visited_files = out.len();
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    (Some(out), visited_files)
}

fn fingerprint(files: &[Walked]) -> u64 {
    let mut h = DefaultHasher::new();
    for w in files {
        w.path.hash(&mut h);
        w.mtime_ns.hash(&mut h);
        w.len.hash(&mut h);
    }
    h.finish()
}

/// Granular phase timing metrics for index performance visualization.
#[derive(Debug, Clone, Default)]
pub struct IndexPhaseTimings {
    pub parse_ast: Duration,
    pub compose_graph: Duration,
    pub save_disk: Duration,
}

/// Result of [`init_workspace_index`] / a successful index refresh.
#[derive(Debug, Clone)]
pub struct IndexReport {
    pub root: PathBuf,
    pub cache_path: PathBuf,
    pub files: usize,
    pub symbols: usize,
    pub reparsed: usize,
    pub removed: usize,
    pub kept: usize,
    pub elapsed: Duration,
    /// True when the disk cache was a perfect walk_fp hit (no re-parse).
    pub cache_hit: bool,
    /// Granular phase breakdown
    pub phases: IndexPhaseTimings,
}

/// Absolute path of the SQLite codegraph cache for `root`.
pub fn disk_cache_path(root: &Path) -> PathBuf {
    super::index_db::disk_cache_path_db(root)
}

/// True when `{root}/.jeikcode/codegraph/index.v1.db` exists and contains at
/// least one file unit. Empty or missing graphs must not be auto-created —
/// the user runs `jeikcode init` for a first index.
pub fn has_nonempty_codegraph(root: &Path) -> bool {
    load_disk_cache(&super::canonical(root)).is_some()
}

fn top_component_str<'a>(p: &'a Path, root: &Path) -> Option<&'a str> {
    p.strip_prefix(root)
        .ok()?
        .components()
        .next()?
        .as_os_str()
        .to_str()
}

fn top_component(p: &Path, root: &Path) -> Option<std::ffi::OsString> {
    top_component_str(p, root).map(std::ffi::OsString::from)
}

/// Fast resolver context pre-computing caller path properties (eliminates allocations per candidate).
struct ResolveContext<'a> {
    caller_file: &'a Path,
    caller_parent: Option<&'a Path>,
    caller_top: Option<&'a str>,
    root: &'a Path,
}

impl<'a> ResolveContext<'a> {
    fn new(caller_file: &'a Path, root: &'a Path) -> Self {
        Self {
            caller_file,
            caller_parent: caller_file.parent(),
            caller_top: top_component_str(caller_file, root),
            root,
        }
    }

    #[inline(always)]
    fn score(&self, n: &SymbolNode) -> i32 {
        if n.file.as_ref() == self.caller_file {
            4
        } else if self.caller_parent.is_some() && n.file.parent() == self.caller_parent {
            2
        } else if self.caller_top.is_some()
            && top_component_str(&n.file, self.root) == self.caller_top
        {
            1
        } else {
            0
        }
    }
}

/// Resolve a callee name to a symbol id, preferring closer candidates (production
/// scoring): same file (4) > same dir (2) > same top-level component (1) > any (0).
/// (Import-based score 3 is omitted — like production, we do not parse imports yet.)
/// Ties are broken DETERMINISTICALLY by the smallest (file, start_line) — production's
/// tie-break depends on HashMap iteration order, which is not reproducible.
fn resolve_callee(
    g: &CodeGraph,
    callee: &str,
    caller_file: &Path,
    root: &Path,
) -> Option<SymbolId> {
    let ctx = ResolveContext::new(caller_file, root);
    resolve_callee_with_ctx(g, callee, &ctx)
}

#[inline(always)]
fn resolve_callee_with_ctx(g: &CodeGraph, callee: &str, ctx: &ResolveContext) -> Option<SymbolId> {
    let candidates = g.find_by_name(callee);
    if candidates.is_empty() {
        return None;
    }
    // Fast path: unique symbol globally.
    if candidates.len() == 1 {
        return Some(candidates[0].id);
    }
    // Optimization for super-hot common names (>64 candidates like toString, get, save):
    // Prioritize same-file or same-directory candidates first without scanning full 1000+ candidates.
    if candidates.len() > 64 {
        for n in &candidates {
            if n.file.as_ref() == ctx.caller_file {
                return Some(n.id);
            }
        }
        if ctx.caller_parent.is_some() {
            for n in &candidates {
                if n.file.parent() == ctx.caller_parent {
                    return Some(n.id);
                }
            }
        }
    }

    let mut best: Option<&SymbolNode> = None;
    let mut best_score = i32::MIN;
    for n in candidates {
        let s = ctx.score(n);
        let better = match best {
            None => true,
            Some(b) => {
                s > best_score
                    || (s == best_score
                        && (n.file.as_ref(), n.start_line) < (b.file.as_ref(), b.start_line))
            }
        };
        if better {
            best = Some(n);
            best_score = s;
            if s == 4 {
                break; // Score 4 is maximum possible score (same-file), early exit!
            }
        }
    }
    best.map(|n| n.id)
}

/// Atomic index unit for one source file: parsed symbols + unresolved call sites.
/// A content change (mtime/len) replaces this whole unit; other units are untouched.
#[derive(Clone, Serialize, Deserialize)]
pub struct FileUnit {
    pub mtime_ns: u128,
    pub len: u64,
    pub nodes: Vec<SymbolNode>,
    pub calls: Vec<RawCall>,
    /// True when the file was read/parsed unsuccessfully and produced an empty
    /// tombstone. Not persisted: the next reconcile must retry the file instead
    /// of treating the empty unit as "known and clean" forever.
    #[serde(skip)]
    pub parse_failed: bool,
}

/// In-memory workspace index loaded from SQLite (`index.v1.db`).
pub struct DiskCache {
    pub version: u32,
    /// Canonical root path string (informational; validity is walk_fp).
    pub root: String,
    pub walk_fp: u64,
    /// path string → unit (PathBuf keys serialize poorly across OS separators).
    pub units: HashMap<String, FileUnit>,
    pub graph: CodeGraph,
}

/// Migrate legacy empty tombstones created before `parse_failed` existed.
/// A disk-loaded unit with no nodes/calls for a non-empty, supported code file
/// may have been produced by a transient read/parse failure; retry it once.
fn heal_empty_code_units(units: &mut HashMap<PathBuf, FileUnit>) {
    for (path, unit) in units.iter_mut() {
        if unit.parse_failed || unit.len == 0 || !unit.nodes.is_empty() || !unit.calls.is_empty() {
            continue;
        }
        if Lang::detect(path).is_some_and(|lang| lang.is_indexed()) {
            unit.parse_failed = true;
        }
    }
}

/// A persisted graph is only reusable when it covers every persisted unit.
/// A crash/partial write can save a new unit without refreshing the graph blob;
/// reusing that graph would make the new file invisible until touch/init.
fn graph_covers_units(units: &HashMap<PathBuf, FileUnit>, graph: &CodeGraph) -> bool {
    !units.is_empty()
        && units.iter().all(|(p, u)| {
            graph
                .file_mtimes
                .get(p)
                .is_some_and(|&gm| gm == (u.mtime_ns / 1_000_000_000) as u64)
        })
}

/// Re-key an in-memory unit map so lookups never miss due to slash / drive
/// letter drift (the classic "every file looks dirty → reparse 1297 files").
fn rekey_units(units: &mut HashMap<PathBuf, FileUnit>) {
    let old = std::mem::take(units);
    units.reserve(old.len());
    for (p, u) in old {
        units.insert(normalize_index_path(&p), u);
    }
}

fn duration_ms_u64(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

#[derive(Debug, Clone, Default)]
struct DiskLoadTimings {
    open_ms: u64,
    units_ms: u64,
    graph_ms: u64,
    walk_fp_ms: u64,
}

struct LoadedDiskCache {
    walk_fp: u64,
    units: HashMap<PathBuf, FileUnit>,
    graph: CodeGraph,
    headers_only: bool,
}

fn load_disk_cache(root: &Path) -> Option<LoadedDiskCache> {
    load_disk_cache_timed(root).0
}

fn load_disk_cache_timed(root: &Path) -> (Option<LoadedDiskCache>, DiskLoadTimings) {
    let mut timings = DiskLoadTimings::default();
    let db_path = super::index_db::disk_cache_path_db(root);
    if !db_path.is_file() {
        return (None, timings);
    }
    let t_open = Instant::now();
    let Ok(db) = super::index_db::IndexDb::open_shared(root) else {
        timings.open_ms = duration_ms_u64(t_open.elapsed());
        return (None, timings);
    };
    timings.open_ms = duration_ms_u64(t_open.elapsed());
    crate::session::perf_trace::record_phase_mem("ci_disk_open");

    // Load and shrink the composed graph BEFORE reading file_units so cold
    // restart can stream metadata-only unit headers instead of holding every
    // file's full AST payload alongside the graph (~80+ MiB peak saved).
    let t_graph = Instant::now();
    let graph_dirty = db.is_graph_dirty();
    let mut graph_opt = if graph_dirty {
        crate::session::perf_trace::record_phase_mem("ci_graph_dirty_recompose");
        None
    } else {
        db.load_graph().filter(|g| g.node_count() > 0)
    };
    timings.graph_ms = duration_ms_u64(t_graph.elapsed());
    crate::session::perf_trace::record_phase_mem("ci_load_graph");
    if let Some(ref mut g) = graph_opt {
        g.shrink_to_fit();
        crate::session::perf_trace::record_phase_mem("ci_graph_shrink");
    }

    let t_units = Instant::now();
    let (units, graph, headers_only) = if let Some(g) = graph_opt {
        let mut headers = db.load_unit_headers();
        // Strip out-of-root tombstones BEFORE coverage check so a single stale
        // external path never forces a full `load_units()` payload decode.
        let purged_hdr = strip_out_of_root_units(root, &mut headers, None);
        if !purged_hdr.is_empty() {
            persist_units_incremental(root, &[], &purged_hdr);
        }
        if !headers.is_empty() && graph_covers_units(&headers, &g) {
            crate::session::perf_trace::record_phase_mem("ci_headers_ok");
            (headers, g, true)
        } else {
            crate::session::perf_trace::record_phase_mem("ci_headers_fallback");
            drop(headers);
            let full = db.load_units();
            (full, g, false)
        }
    } else {
        crate::session::perf_trace::record_phase_mem("ci_no_graph_full");
        let full = db.load_units();
        (full, CodeGraph::new(), false)
    };
    timings.units_ms = duration_ms_u64(t_units.elapsed());
    crate::session::perf_trace::record_phase_mem("ci_load_units");
    if units.is_empty() {
        return (None, timings);
    }

    let t_fp = Instant::now();
    let walk_fp = db.get_walk_fp().unwrap_or(0);
    timings.walk_fp_ms = duration_ms_u64(t_fp.elapsed());

    (
        Some(LoadedDiskCache {
            walk_fp,
            units,
            graph,
            headers_only,
        }),
        timings,
    )
}

/// Persist only the dirty file-unit rows in SQLite.
///
/// Writes in [`UNIT_WRITE_CHUNK`]-sized transactions so the WAL cannot grow to
/// the size of the whole corpus (the 15k-file one-shot commit).
fn persist_units_incremental(root: &Path, upsert: &[(PathBuf, FileUnit)], deleted: &[PathBuf]) {
    if upsert.is_empty() && deleted.is_empty() {
        return;
    }
    let Ok(db) = super::index_db::IndexDb::open_shared(root) else {
        return;
    };
    if upsert.is_empty() {
        let _ = db.upsert_units_prepared(&[], deleted);
        return;
    }
    for (i, chunk) in upsert.chunks(UNIT_WRITE_CHUNK).enumerate() {
        let prepared: Vec<super::index_db::PreparedUnitWrite> = chunk
            .par_iter()
            .filter_map(|(p, u)| super::index_db::PreparedUnitWrite::from_unit(p.clone(), u))
            .collect();
        let dels = if i == 0 { deleted } else { &[] as &[PathBuf] };
        let _ = db.upsert_units_prepared(&prepared, dels);
    }
}

/// Persist `paths` looked up from `units` (no `FileUnit` clone) in chunks.
fn persist_paths(
    root: &Path,
    units: &HashMap<PathBuf, FileUnit>,
    paths: &[PathBuf],
    deleted: &[PathBuf],
) {
    if paths.is_empty() && deleted.is_empty() {
        return;
    }
    let Ok(db) = super::index_db::IndexDb::open_shared(root) else {
        return;
    };
    if paths.is_empty() {
        let _ = db.upsert_units_prepared(&[], deleted);
        return;
    }
    for (i, chunk) in paths.chunks(UNIT_WRITE_CHUNK).enumerate() {
        let prepared: Vec<super::index_db::PreparedUnitWrite> = chunk
            .par_iter()
            .filter_map(|p| {
                let u = units.get(p)?;
                super::index_db::PreparedUnitWrite::from_unit(p.clone(), u)
            })
            .collect();
        let dels = if i == 0 { deleted } else { &[] as &[PathBuf] };
        let _ = db.upsert_units_prepared(&prepared, dels);
    }
}

/// First-build persist of every unit, chunked. Does **not** serialize the graph
/// blob — caller writes that separately after compose, once unit buffers are gone.
fn persist_units_chunked(root: &Path, units: &HashMap<PathBuf, FileUnit>, deleted: &[PathBuf]) {
    if units.is_empty() && deleted.is_empty() {
        return;
    }
    let Ok(db) = super::index_db::IndexDb::open_shared(root) else {
        return;
    };
    if !deleted.is_empty() {
        let _ = db.upsert_units_prepared(&[], deleted);
    }
    let mut batch: Vec<(&PathBuf, &FileUnit)> = Vec::with_capacity(UNIT_WRITE_CHUNK);
    for (p, u) in units {
        batch.push((p, u));
        if batch.len() >= UNIT_WRITE_CHUNK {
            let prepared: Vec<super::index_db::PreparedUnitWrite> = batch
                .par_iter()
                .filter_map(|(p, u)| super::index_db::PreparedUnitWrite::from_unit((*p).clone(), u))
                .collect();
            let _ = db.upsert_units_prepared(&prepared, &[]);
            batch.clear();
        }
    }
    if !batch.is_empty() {
        let prepared: Vec<super::index_db::PreparedUnitWrite> = batch
            .par_iter()
            .filter_map(|(p, u)| super::index_db::PreparedUnitWrite::from_unit((*p).clone(), u))
            .collect();
        let _ = db.upsert_units_prepared(&prepared, &[]);
    }
}

const META_DIRINDEX: &str = "dirindex.v1";
const META_IDF_STATS: &str = "idf_stats.v1";

fn persist_derived_sidecars(
    root: &Path,
    dirindex: Option<&super::retrieval::DirIndex>,
    stats: Option<&super::retrieval::IdfStats>,
) {
    let Ok(db) = super::index_db::IndexDb::open_shared(root) else {
        return;
    };
    if let Some(di) = dirindex {
        if let Ok(bytes) = serde_json::to_vec(di) {
            let _ = db.put_meta_blob(META_DIRINDEX, &bytes);
        }
    }
    if let Some(st) = stats {
        if let Ok(bytes) = serde_json::to_vec(st) {
            let _ = db.put_meta_blob(META_IDF_STATS, &bytes);
        }
    }
}

fn load_idf_stats_sqlite(root: &Path) -> Option<super::retrieval::IdfStats> {
    let db = super::index_db::IndexDb::open_shared(root).ok()?;
    let bytes = db.get_meta_blob(META_IDF_STATS)?;
    let mut stats: super::retrieval::IdfStats = serde_json::from_slice(&bytes).ok()?;
    stats.shrink_to_fit();
    Some(stats)
}

/// Delete leftover pre-SQLite snapshot files if a workspace still has them.
fn cleanup_legacy_sidecars(root: &Path) {
    let root = super::canonical(root);
    for rel in [
        ".jeikcode/codegraph/units.v3.json",
        ".jeikcode/codegraph/units.v4.bin",
        ".jeikcode/codegraph/dirindex.v1.json",
        ".jeikcode/codegraph/stats.v1.json",
        ".jeikcode/codegraph/units.v3.json.tmp",
        ".jeikcode/codegraph/units.v4.bin.tmp",
    ] {
        let _ = std::fs::remove_file(root.join(rel));
    }
}

fn save_disk_cache(
    root: &Path,
    walk_fp: u64,
    units: &HashMap<PathBuf, FileUnit>,
    _graph: &CodeGraph,
    changed_units: &[(PathBuf, FileUnit)],
    deleted_paths: &[PathBuf],
) -> std::io::Result<PathBuf> {
    let db_path = super::index_db::disk_cache_path_db(root);
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // SQLite is the only on-disk store. Units are the source of truth; the
    // graph is recomposed in memory on cold start.
    let incremental = !changed_units.is_empty() || !deleted_paths.is_empty();
    if incremental {
        persist_units_incremental(root, changed_units, deleted_paths);
    } else {
        persist_units_chunked(root, units, &[]);
        if let Ok(db) = super::index_db::IndexDb::open_shared(root) {
            let _ = db.save_graph_only(walk_fp, _graph);
            let _ = db.set_walk_fp(walk_fp);
        }
    }
    cleanup_legacy_sidecars(root);
    Ok(db_path)
}

pub fn init_workspace_index(
    root: &Path,
    force: bool,
    on_progress: &dyn Fn(&str),
) -> Result<IndexReport, String> {
    let root = super::canonical(root);
    let t0 = Instant::now();
    let cache_path = super::index_db::disk_cache_path_db(&root);

    if force {
        on_progress(&format!(
            "Code graph: --force, removing {}",
            path_for_display(&cache_path)
        ));
        super::index_db::IndexDb::drop_shared(&root);
        // On Windows another live process (TUI host / daemon) keeps the SQLite
        // handle open, so `remove_file` fails. Silently ignoring that turned
        // `--force` into an incremental refresh of the stale cache; wipe the
        // tables in place instead so force keeps its full-rebuild contract.
        let remove_failed = match std::fs::remove_file(&cache_path) {
            Ok(()) => None,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(e),
        };
        if let Some(remove_err) = remove_failed {
            on_progress(&format!(
                "Code graph: --force, cannot unlink {} ({remove_err}); resetting it in place",
                path_for_display(&cache_path)
            ));
            let db = super::index_db::IndexDb::open_shared(&root).map_err(|e| {
                format!(
                    "--force failed to open {} for reset: {e}",
                    path_for_display(&cache_path)
                )
            })?;
            db.clear_all().map_err(|e| {
                format!(
                    "--force failed to reset {}: {e} (is another process holding it open?)",
                    path_for_display(&cache_path)
                )
            })?;
        } else {
            let _ = std::fs::remove_file(cache_path.with_extension("db-wal"));
            let _ = std::fs::remove_file(cache_path.with_extension("db-shm"));
        }
        cleanup_legacy_sidecars(&root);
    }

    let idx = CodeIndex::new();
    let _log_guard = super::index_log::ToolCallGuard::enter(
        "jeikcode_init",
        serde_json::json!({ "force": force, "root": path_for_display(&root) }),
    );
    // Explicit init must parse every dirty file. The query-time 128 cap is
    // what turned `jeikcode init --force` into a 127-file stub index.
    let _g = idx.reconcile_workspace(&root, None, on_progress, ReparseBudget::Unlimited);

    let mut guard = idx.inner.lock().map_err(|e| e.to_string())?;
    // Reconcile has already saved the updated database and updated dirindex / idf_stats internally.
    let changed = guard
        .last_stats
        .as_ref()
        .map(|s| s.reparsed > 0 || s.removed > 0)
        .unwrap_or(true);
    if changed {
        let (new_dirindex, new_idf_stats) = if let Some(g) = guard.graph.as_ref() {
            let di = if guard.dirindex.is_none() {
                let dirindex = super::retrieval::DirIndex::build(g);
                persist_derived_sidecars(&root, Some(&dirindex), None);
                Some(Arc::new(dirindex))
            } else {
                None
            };
            let idf = if guard.idf_stats.is_none() {
                let stats = super::retrieval::IdfStats::build(g);
                persist_derived_sidecars(&root, None, Some(&stats));
                Some(Arc::new(stats))
            } else {
                None
            };
            (di, idf)
        } else {
            (None, None)
        };
        if let Some(di) = new_dirindex {
            guard.dirindex = Some(di);
        }
        if let Some(idf) = new_idf_stats {
            guard.idf_stats = Some(idf);
        }
    } else {
        on_progress("Code graph: unchanged, cache kept");
    }
    let stats = guard.last_stats.clone().unwrap_or(RefreshStats {
        reparsed: 0,
        removed: 0,
        kept: guard.units.len(),
        cache_hit: false,
        ..Default::default()
    });
    Ok(IndexReport {
        root: root.clone(),
        cache_path,
        files: guard.units.len(),
        symbols: guard.graph.as_ref().map(|g| g.node_count()).unwrap_or(0),
        reparsed: stats.reparsed,
        removed: stats.removed,
        kept: stats.kept,
        elapsed: t0.elapsed(),
        cache_hit: stats.cache_hit,
        phases: stats.phases.clone(),
    })
}

/// 单次图谱修补调用的子阶段统计。
#[derive(Debug, Clone, Default)]
struct PatchFileMetrics {
    nodes: usize,
    calls: usize,
    edges_added: usize,
    remove: Duration,
    add: Duration,
    resolve: Duration,
    total: Duration,
}

#[derive(Debug, Clone, Default)]
struct SlowPatchStat {
    path: PathBuf,
    nodes: usize,
    calls: usize,
    edges_added: usize,
    remove_ms: u64,
    add_ms: u64,
    resolve_ms: u64,
    total_ms: u64,
}

#[derive(Debug, Clone, Default)]
struct DiscoverStats {
    elapsed_ms: u64,
    indexed_dirs: usize,
    fallback_dirs_walked: usize,
    fallback_files_found: usize,
    focus_subtree_ms: u64,
}

#[derive(Debug, Clone, Default)]
struct SyncTimings {
    parse_wall_ms: u64,
    parse_threads: usize,
    stream_persist: bool,
    sqlite_stream_ms: u64,
    persist_block_ms: u64,
    flush_ms: u64,
    wal_switch_ms: u64,
    slow_parse_top: Vec<SlowParse>,
}

/// 索引对账与增量刷新的分段诊断耗时（仅写后台 JSONL 日志，不进入模型上下文）。
#[derive(Debug, Clone, Default)]
pub struct ReconcileDiagnostics {
    pub wait_building_ms: u64,
    pub ignore_load_ms: u64,
    pub disk_open_ms: u64,
    pub disk_units_ms: u64,
    pub disk_graph_ms: u64,
    pub disk_walk_fp_ms: u64,
    pub disk_heal_ms: u64,
    pub disk_cover_check_ms: u64,
    pub disk_compose_ms: u64,
    pub disk_save_snapshot_ms: u64,
    pub restat_ms: u64,
    pub discover_ms: u64,
    pub discover_indexed_dirs: usize,
    pub discover_fallback_dirs: usize,
    pub discover_fallback_files: usize,
    pub discover_focus_subtree_ms: u64,
    pub parse_wall_ms: u64,
    pub parse_threads: usize,
    pub stream_persist: bool,
    pub sqlite_stream_ms: u64,
    pub persist_block_ms: u64,
    pub flush_ms: u64,
    pub wal_switch_ms: u64,
    pub save_units_ms: u64,
    pub graph_clone_ms: u64,
    pub graph_patch_ms: u64,
    pub graph_patch_remove_ms: u64,
    pub graph_patch_add_ms: u64,
    pub graph_patch_resolve_ms: u64,
    pub graph_patch_calls: usize,
    pub graph_patch_edges: usize,
    pub compose_ms: u64,
    pub save_meta_ms: u64,
    pub dirindex_ms: u64,
    pub total_ms: u64,
    pub slow_parse_files: Vec<serde_json::Value>,
    pub slow_patch_files: Vec<serde_json::Value>,
}

impl ReconcileDiagnostics {
    /// 紧凑的各阶段数字摘要（用于 `tool_call` 与慢缓存命中日志）。
    pub fn phases_summary_json(&self) -> serde_json::Value {
        serde_json::json!({
            "wait_building_ms": self.wait_building_ms,
            "ignore_load_ms": self.ignore_load_ms,
            "disk_open_ms": self.disk_open_ms,
            "disk_units_ms": self.disk_units_ms,
            "disk_graph_ms": self.disk_graph_ms,
            "disk_walk_fp_ms": self.disk_walk_fp_ms,
            "disk_heal_ms": self.disk_heal_ms,
            "disk_cover_check_ms": self.disk_cover_check_ms,
            "disk_compose_ms": self.disk_compose_ms,
            "disk_save_snapshot_ms": self.disk_save_snapshot_ms,
            "restat_ms": self.restat_ms,
            "discover_ms": self.discover_ms,
            "discover_indexed_dirs": self.discover_indexed_dirs,
            "discover_fallback_dirs": self.discover_fallback_dirs,
            "discover_fallback_files": self.discover_fallback_files,
            "discover_focus_subtree_ms": self.discover_focus_subtree_ms,
            "parse_wall_ms": self.parse_wall_ms,
            "parse_threads": self.parse_threads,
            "stream_persist": self.stream_persist,
            "sqlite_stream_ms": self.sqlite_stream_ms,
            "persist_block_ms": self.persist_block_ms,
            "flush_ms": self.flush_ms,
            "wal_switch_ms": self.wal_switch_ms,
            "save_units_ms": self.save_units_ms,
            "graph_clone_ms": self.graph_clone_ms,
            "graph_patch_ms": self.graph_patch_ms,
            "graph_patch_remove_ms": self.graph_patch_remove_ms,
            "graph_patch_add_ms": self.graph_patch_add_ms,
            "graph_patch_resolve_ms": self.graph_patch_resolve_ms,
            "graph_patch_calls": self.graph_patch_calls,
            "graph_patch_edges": self.graph_patch_edges,
            "compose_ms": self.compose_ms,
            "save_meta_ms": self.save_meta_ms,
            "dirindex_ms": self.dirindex_ms,
            "total_ms": self.total_ms,
        })
    }

    /// 完整诊断对象（含慢文件解析 / 修补 Top-N）。
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "phases": self.phases_summary_json(),
            "slow_parse_files": self.slow_parse_files,
            "slow_patch_files": self.slow_patch_files,
        })
    }

    fn apply_discover(&mut self, ds: &DiscoverStats) {
        self.discover_ms = ds.elapsed_ms;
        self.discover_indexed_dirs = ds.indexed_dirs;
        self.discover_fallback_dirs = ds.fallback_dirs_walked;
        self.discover_fallback_files = ds.fallback_files_found;
        self.discover_focus_subtree_ms = ds.focus_subtree_ms;
    }

    fn apply_sync(&mut self, st: &SyncTimings) {
        self.parse_wall_ms = st.parse_wall_ms;
        self.parse_threads = st.parse_threads;
        self.stream_persist = st.stream_persist;
        self.sqlite_stream_ms = st.sqlite_stream_ms;
        self.persist_block_ms = st.persist_block_ms;
        self.flush_ms = st.flush_ms;
        self.wal_switch_ms = st.wal_switch_ms;
        self.slow_parse_files = st
            .slow_parse_top
            .iter()
            .map(|s| {
                serde_json::json!({
                    "file": path_for_display(&s.path),
                    "len_kb": s.len / 1024,
                    "parse_ms": duration_ms_u64(s.parse),
                    "persist_wait_ms": duration_ms_u64(s.persist_wait),
                })
            })
            .collect();
    }

    fn maybe_log_slow_hit(&self, root: &Path, kind: &str, kept: usize, elapsed: Duration) {
        if duration_ms_u64(elapsed) < DIAG_SLOW_HIT_MS {
            return;
        }
        super::index_log::log_index_refresh(
            root,
            true,
            kind,
            elapsed,
            0,
            0,
            kept,
            &[],
            &[],
            serde_json::json!({
                "diagnostics": self.to_json(),
            }),
        );
    }
}

#[derive(Debug, Clone, Default)]
pub struct RefreshStats {
    pub reparsed: usize,
    pub removed: usize,
    pub kept: usize,
    pub cache_hit: bool,
    pub reparsed_files: Vec<PathBuf>,
    pub removed_files: Vec<PathBuf>,
    pub phases: IndexPhaseTimings,
    pub diagnostics: Option<ReconcileDiagnostics>,
}

fn parse_unit(w: &Walked) -> Option<FileUnit> {
    // Always produce a unit, even when the file has no extractable symbols
    // (empty, header-only, generic json/xml, …). Returning None used to drop
    // the path from `units`, so the next query rediscovered the same 64 files
    // forever (MAX_DISCOVER_NEW_ON_QUERY). An empty unit is a tombstone:
    // mtime/len stay, discover treats it as known. A read/parse failure is
    // different: mark `parse_failed` so the next reconcile retries instead of
    // pinning an empty unit forever.
    let (nodes, calls, parse_failed) = match std::fs::read_to_string(&w.path) {
        Ok(source) => {
            let source = super::strip_utf8_bom(&source);
            if source.is_empty() && w.len > 0 {
                (Vec::new(), Vec::new(), true)
            } else {
                match parse_file(&w.path, source) {
                    Some((nodes, calls)) => (nodes, calls, false),
                    None => {
                        let supported = Lang::detect(&w.path).is_some_and(|l| l.is_indexed());
                        (Vec::new(), Vec::new(), supported)
                    }
                }
            }
        }
        Err(_) => (Vec::new(), Vec::new(), true),
    };
    Some(FileUnit {
        mtime_ns: w.mtime_ns,
        len: w.len,
        nodes,
        calls,
        parse_failed,
    })
}

/// Compose a cross-file graph from per-file units (symbols first, then call resolve).
/// Call resolution is global (names may resolve into other files) but cheap vs parse.
///
/// **Moves** `nodes` and `calls` out of `units` so the in-memory working set stays
/// ~1× (graph) instead of ~2× (units + cloned graph). After this returns, `units`
/// keep only mtime/len fingerprints — SQLite already holds the full rows.
fn compose_graph(
    root: &Path,
    units: &mut HashMap<PathBuf, FileUnit>,
    on_progress: &dyn Fn(&str),
) -> CodeGraph {
    let t_start = Instant::now();
    let mut g = CodeGraph::new();
    let mut raw_calls_by_file: Vec<(PathBuf, Vec<RawCall>)> = Vec::with_capacity(units.len());
    let mut total_calls = 0;
    for (path, unit) in units.iter_mut() {
        for n in std::mem::take(&mut unit.nodes) {
            g.add_symbol(n);
        }
        unit.nodes.shrink_to_fit();
        g.file_mtimes
            .insert(path.clone(), (unit.mtime_ns / 1_000_000_000) as u64);
        if !unit.calls.is_empty() {
            total_calls += unit.calls.len();
            raw_calls_by_file.push((path.clone(), std::mem::take(&mut unit.calls)));
            unit.calls.shrink_to_fit();
        }
    }
    let t_syms = t_start.elapsed();
    on_progress(&format!(
        "Code graph: resolving {} call sites across {} symbols ({} files) in parallel (symbols loaded in {:?})...",
        total_calls,
        g.node_count(),
        units.len(),
        t_syms
    ));

    let t_resolve = Instant::now();
    let resolved_edges: Vec<(SymbolId, Edge)> = raw_calls_by_file
        .into_par_iter()
        .flat_map(|(caller_file, calls)| {
            let ctx = ResolveContext::new(&caller_file, root);
            let mut edges = Vec::with_capacity(calls.len());
            for rc in &calls {
                let caller = CodeGraph::make_id(&caller_file, &rc.caller_name, rc.caller_line);
                if g.node(caller).is_none() {
                    continue;
                }
                if let Some(callee) = resolve_callee_with_ctx(&g, &rc.callee_name, &ctx) {
                    edges.push((
                        caller,
                        Edge {
                            to: callee,
                            kind: EdgeKind::Calls,
                            line: rc.line,
                        },
                    ));
                }
            }
            edges
        })
        .collect();

    let resolve_dur = t_resolve.elapsed();
    let edge_count = resolved_edges.len();
    for (caller, edge) in resolved_edges {
        g.add_edge(caller, edge);
    }
    on_progress(&format!(
        "Code graph: resolved {} call edges in {:?} (total graph composition: {:?})",
        edge_count,
        resolve_dur,
        t_start.elapsed()
    ));
    g
}

/// Patch a live graph for one file unit: drop the old symbols/edges for that
/// file, insert the new ones, resolve only this file's call sites. Avoids
/// recomposing every call edge in the workspace ("branch index rebuild").
fn patch_graph_with_unit(g: &mut CodeGraph, path: &Path, unit: &FileUnit, root: &Path) {
    let _ = patch_graph_with_unit_timed(g, path, unit, root);
}

fn patch_graph_with_unit_timed(
    g: &mut CodeGraph,
    path: &Path,
    unit: &FileUnit,
    root: &Path,
) -> PatchFileMetrics {
    let t_total = Instant::now();
    let path = normalize_index_path(path);

    let t_remove = Instant::now();
    g.remove_file(&path);
    let remove = t_remove.elapsed();

    let t_add = Instant::now();
    for n in &unit.nodes {
        g.add_symbol(n.clone());
    }
    g.file_mtimes
        .insert(path.clone(), (unit.mtime_ns / 1_000_000_000) as u64);
    let add = t_add.elapsed();

    let t_resolve = Instant::now();
    let mut edges_added = 0usize;
    for rc in &unit.calls {
        let caller = CodeGraph::make_id(&path, &rc.caller_name, rc.caller_line);
        if g.node(caller).is_none() {
            continue;
        }
        if let Some(callee) = resolve_callee(g, &rc.callee_name, &path, root) {
            g.add_edge(
                caller,
                Edge {
                    to: callee,
                    kind: EdgeKind::Calls,
                    line: rc.line,
                },
            );
            edges_added += 1;
        }
    }
    let resolve = t_resolve.elapsed();

    PatchFileMetrics {
        nodes: unit.nodes.len(),
        calls: unit.calls.len(),
        edges_added,
        remove,
        add,
        resolve,
        total: t_total.elapsed(),
    }
}

fn path_in_focus(path: &Path, focus: Option<&Path>) -> bool {
    let Some(focus) = focus else {
        return true;
    };
    path_matches_scope(&normalize_index_path(path), &normalize_index_path(focus))
}

fn restat_one(
    path: &Path,
    unit: &FileUnit,
    focus: Option<&Path>,
    policy: Option<&IgnorePolicy>,
) -> Result<Walked, PathBuf> {
    let norm = normalize_index_path(path);
    if let Some(policy) = policy {
        if policy.is_ignored_for_graph(&norm) {
            return Err(norm);
        }
    }
    if unit.parse_failed {
        // Retry next reconcile; never let a failed parse become a permanent
        // empty tombstone.
        return Err(norm);
    }
    if !path_in_focus(&norm, focus) {
        return Ok(Walked {
            path: norm,
            mtime_ns: unit.mtime_ns,
            len: unit.len,
        });
    }
    match std::fs::metadata(&norm) {
        Ok(md) => {
            let len = md.len();
            if path_under_skip_dir(&norm)
                || is_generated_source(&norm)
                || len > max_index_file_bytes(&norm)
            {
                return Err(norm);
            }
            let mtime_ns = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            Ok(Walked {
                path: norm,
                mtime_ns,
                len,
            })
        }
        Err(_) => Err(norm),
    }
}

/// Re-stat already-known unit paths. Avoids `ignore::WalkBuilder` over the
/// whole workspace (the 10s+ "Index" cost) when we only need to know which
/// of the files we already indexed changed.
///
/// When `focus` is set, only files under that directory are re-stated against
/// disk. Everything else is trusted from the stored fingerprint so a scoped
/// `code_explore(path: coupon-mall-demo)` does not restat 1万+ unrelated files.
/// Parallel `metadata()` — Windows NTFS serial restat of 1万+ files is seconds.
fn restat_known_units(
    units: &HashMap<PathBuf, FileUnit>,
    focus: Option<&Path>,
    policy: Option<&IgnorePolicy>,
) -> (Vec<Walked>, Vec<PathBuf>) {
    let mut results: Vec<Result<Walked, PathBuf>> = if focus.is_some() {
        // Scoped restats check only a small subtree; avoid queueing on the global
        // rayon pool behind concurrent candidate_index/IDF builds.
        units
            .iter()
            .map(|(path, unit)| restat_one(path, unit, focus, policy))
            .collect()
    } else {
        units
            .par_iter()
            .map(|(path, unit)| restat_one(path, unit, focus, policy))
            .collect()
    };
    let mut walked = Vec::with_capacity(results.len());
    let mut missing = Vec::new();
    for r in results.drain(..) {
        match r {
            Ok(w) => walked.push(w),
            Err(p) => missing.push(p),
        }
    }
    walked.sort_by(|a, b| a.path.cmp(&b.path));
    (walked, missing)
}

fn walked_from_disk(path: &Path, policy: &IgnorePolicy) -> Option<Walked> {
    let norm = normalize_index_path(path);
    if is_generated_source(&norm)
        || path_under_skip_dir(&norm)
        || policy.is_ignored_for_graph(&norm)
    {
        return None;
    }
    let ext_ok = norm
        .extension()
        .and_then(|e| e.to_str())
        .map(is_indexed_ext)
        .unwrap_or(false);
    if !ext_ok {
        return None;
    }
    let md = std::fs::metadata(&norm).ok()?;
    if !md.is_file() {
        return None;
    }
    let len = md.len();
    if len > max_index_file_bytes(&norm) || len == 0 || is_minified_web_bundle(&norm, len) {
        return None;
    }
    let mtime_ns = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(Walked {
        path: norm,
        mtime_ns,
        len,
    })
}

/// Git roots we already index: the workspace itself, its immediate children,
/// and the nearest `.git` ancestor of known unit paths.
#[allow(dead_code)] // reserved for explicit `jeikcode init` full refresh
fn discover_git_roots(workspace: &Path, known: &HashSet<PathBuf>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if workspace.join(".git").exists() {
        roots.push(workspace.to_path_buf());
    }
    if let Ok(rd) = std::fs::read_dir(workspace) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && p.join(".git").exists() {
                roots.push(normalize_index_path(&p));
            }
        }
    }
    for file in known.iter().take(256) {
        let mut cur = file.parent();
        while let Some(dir) = cur {
            if dir.join(".git").exists() {
                let n = normalize_index_path(dir);
                if !roots.iter().any(|r| r == &n) {
                    roots.push(n);
                }
                break;
            }
            if dir == workspace {
                break;
            }
            cur = dir.parent();
        }
    }
    roots.sort();
    roots.dedup();
    roots
}

#[allow(dead_code)] // reserved for explicit `jeikcode init` full refresh
fn git_ls_indexable(git_root: &Path) -> Vec<PathBuf> {
    let mut cmd = std::process::Command::new("git");
    cmd.args([
        "-C",
        &git_root.to_string_lossy(),
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ]);
    crate::process_utils::suppress_console_window_sync(&mut cmd);
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let mut files = Vec::new();
    for rel in out.stdout.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let rel = match std::str::from_utf8(rel) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let abs = normalize_index_path(&git_root.join(rel));
        if path_under_skip_dir(&abs) {
            continue;
        }
        files.push(abs);
    }
    files
}

/// Hard cap on how many brand-new files a query-time discover will ingest.
/// A workspace-wide `git ls-files` / `collect_files` of sibling projects used
/// to dump 2万+ "new" files onto every cold start (224s). Query path only
/// looks at **direct children of already-indexed directories**.
const MAX_DISCOVER_NEW_ON_QUERY: usize = 64;
/// 查询期探测陌生未索引子目录的早停阈值：超过 16 个有效源码文件即视作大型独立模块并停止遍历。
const UNINDEXED_SIBLING_FILE_LIMIT: usize = 16;
/// 查询期单目录最多探查的非忽略文件条目数，防止遇到数万非源码静态资产（图片/二进制）空转。
const MAX_RAW_ENTRIES_PER_UNINDEXED_DIR: usize = 512;

/// Discover **new** source files (create) next to files we already index.
/// Delete/modify of already-indexed files are handled by [`restat_known_units`].
///
/// Intentionally shallow: one `read_dir` of each known parent (and optional
/// `focus`). No `WalkBuilder`, no `git ls-files` — those walk the whole
/// monorepo and turn a SQLite hit into a full rebuild.
fn discover_new_files_timed(
    root: &Path,
    units: &HashMap<PathBuf, FileUnit>,
    focus: Option<&Path>,
    policy: &IgnorePolicy,
    budget: ReparseBudget,
) -> (Vec<Walked>, DiscoverStats) {
    let t_total = Instant::now();
    let mut stats = DiscoverStats::default();
    let norm_root = normalize_index_path(root);
    let known: HashSet<PathBuf> = units
        .keys()
        .map(|p| normalize_index_path(p))
        .filter(|p| path_within_root(&norm_root, p))
        .collect();
    // 预构建所有已索引目录祖先集合，后续判断子目录是否已有索引只需 O(1) 查表。
    let mut known_ancestors: HashSet<PathBuf> = HashSet::new();
    for p in &known {
        let mut cur = p.parent();
        while let Some(dir) = cur {
            if !path_within_root(&norm_root, dir) {
                break;
            }
            if !known_ancestors.insert(dir.to_path_buf()) {
                break;
            }
            cur = dir.parent();
        }
    }

    let mut new_files = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let cap_on_query = matches!(budget, ReparseBudget::Query);

    let mut push_new = |p: PathBuf| {
        if cap_on_query && new_files.len() >= MAX_DISCOVER_NEW_ON_QUERY {
            return;
        }
        let n = normalize_index_path(&p);
        if !path_within_root(&norm_root, &n) || known.contains(&n) || !seen.insert(n.clone()) {
            return;
        }
        if !path_in_focus(&n, focus) {
            return;
        }
        if let Some(w) = walked_from_disk(&n, policy) {
            new_files.push(w);
        }
    };

    let mut indexed_dirs: HashSet<PathBuf> = HashSet::new();
    for p in &known {
        if !path_in_focus(p, focus) {
            continue;
        }
        if let Some(dir) = p.parent() {
            if path_within_root(&norm_root, dir) {
                indexed_dirs.insert(dir.to_path_buf());
            }
        }
    }
    if let Some(focus) = focus {
        let f = normalize_index_path(focus);
        // 严禁当 `focus == root`（例如 `path: "."`）时把 `f.parent()` 加入扫描列表而越界到父工作区。
        if path_within_root(&norm_root, &f) {
            if f.is_dir() {
                indexed_dirs.insert(f.clone());
            }
            if let Some(parent) = f.parent() {
                if path_within_root(&norm_root, parent) {
                    indexed_dirs.insert(parent.to_path_buf());
                }
            }
        }
    } else {
        indexed_dirs.insert(norm_root.clone());
    }
    stats.indexed_dirs = indexed_dirs.len();

    let extra_ignores = collect_extra_ignore_files(root);
    for dir in &indexed_dirs {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() {
                push_new(p);
                continue;
            }
            if !p.is_dir() || should_prune_index_dir(&p) || policy.is_ignored_for_graph(&p) {
                continue;
            }
            // 隐藏点目录（如 `.jeikcode`、`.cargo`、`.tmp`）若尚无已索引文件落入，不作兜底遍历。
            if p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'))
            {
                let pn_check = normalize_index_path(&p);
                if !known_ancestors.contains(&pn_check) {
                    continue;
                }
            }
            let pn = normalize_index_path(&p);
            if !path_within_root(&norm_root, &pn) || !path_in_focus(&pn, focus) {
                continue;
            }
            if known_ancestors.contains(&pn) {
                continue;
            }
            // 对陌生未索引子目录：查询期按上限早停，显式 `jeikcode init` 则完整收录仓内新包。
            stats.fallback_dirs_walked += 1;
            match budget {
                ReparseBudget::Query => {
                    let (found_opt, scanned) = collect_walkbuilder_files_counted(
                        root,
                        &pn,
                        policy,
                        &extra_ignores,
                        Some((
                            UNINDEXED_SIBLING_FILE_LIMIT,
                            MAX_RAW_ENTRIES_PER_UNINDEXED_DIR,
                        )),
                    );
                    stats.fallback_files_found += scanned;
                    if let Some(found) = found_opt {
                        for w in found {
                            push_new(w.path);
                        }
                    }
                }
                ReparseBudget::Unlimited => {
                    let found = collect_files_with_policy(&pn, policy);
                    stats.fallback_files_found += found.len();
                    for w in found {
                        push_new(w.path);
                    }
                }
            }
        }
    }

    // A scoped query (`path: coupon-mall-demo`) may point at a dir we have
    // not fully indexed — walk just that subtree. Skip the WalkBuilder when
    // the focus already has indexed files: that path is what turned every
    // `code_explore(path: jeikcode)` into an 8s Index miss.
    if let Some(focus) = focus {
        let f = normalize_index_path(focus);
        if path_within_root(&norm_root, &f) {
            let already_indexed = known.iter().any(|k| path_in_focus(k, Some(&f)));
            if !already_indexed && f.is_dir() {
                let t_sub = Instant::now();
                for w in collect_files_with_policy(&f, policy) {
                    push_new(w.path);
                }
                stats.focus_subtree_ms = duration_ms_u64(t_sub.elapsed());
            }
        }
    }

    stats.elapsed_ms = duration_ms_u64(t_total.elapsed());
    (new_files, stats)
}

/// Rank dirty files so a scoped `code_explore(path: …)` still ingests that
/// subtree when the query-time cap fires. New-in-focus first, then dirty-in-focus,
/// then everything else (original walk order as the tie-break).
fn take_reparse_budget<'a>(
    dirty: Vec<&'a Walked>,
    units: &HashMap<PathBuf, FileUnit>,
    budget: ReparseBudget,
    focus: Option<&Path>,
    on_progress: &dyn Fn(&str),
) -> Vec<&'a Walked> {
    let ReparseBudget::Query = budget else {
        return dirty;
    };
    if dirty.len() <= MAX_REPARSE_PER_QUERY {
        return dirty;
    }
    let dirty_found = dirty.len();

    let mut ranked: Vec<(u8, usize)> = dirty
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let norm = normalize_index_path(&w.path);
            let focused = path_in_focus(&norm, focus);
            let cached = units.contains_key(&norm);
            let rank: u8 = match (focused, cached) {
                (true, false) => 0,
                (true, true) => 1,
                (false, false) => 2,
                (false, true) => 3,
            };
            (rank, i)
        })
        .collect();
    ranked.sort_by_key(|(rank, i)| (*rank, *i));

    let mut selected = Vec::with_capacity(MAX_REPARSE_PER_QUERY);
    let mut kept_idx = vec![false; dirty.len()];
    for (_, i) in ranked.into_iter().take(MAX_REPARSE_PER_QUERY) {
        kept_idx[i] = true;
        selected.push(dirty[i]);
    }

    let mut deferred_new = 0usize;
    let mut deferred_cached = 0usize;
    for (i, w) in dirty.iter().enumerate() {
        if kept_idx[i] {
            continue;
        }
        if units.contains_key(&normalize_index_path(&w.path)) {
            deferred_cached += 1;
        } else {
            deferred_new += 1;
        }
    }
    let detail = match (deferred_new, deferred_cached) {
        (0, c) => format!("{c} stay on cached units"),
        (n, 0) => format!("{n} new files not indexed this pass"),
        (n, c) => format!("{n} new files not indexed this pass, {c} stay on cached units"),
    };
    on_progress(&format!(
        "Code graph: {dirty_found} dirty files; reparsing {MAX_REPARSE_PER_QUERY} this query \
         ({detail}; run `jeikcode init` to finish)."
    ));
    selected
}

/// Same formula as sibling `codegraph` `resolveParsePoolSize`:
/// `clamp(max(3, available_parallelism()) - 1, 1, 8)`.
pub(crate) fn parse_parallelism() -> usize {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2);
    resolve_parse_pool_size(cores)
}

/// Pure pool-size helper — same as codegraph `resolveParsePoolSize(unset, n)`
/// after the caller does `Math.max(3, availableParallelism())`.
fn resolve_parse_pool_size(cpu_count: usize) -> usize {
    cpu_count
        .max(3)
        .saturating_sub(1)
        .clamp(1, MAX_PARSE_THREADS)
}

#[derive(Debug, Clone)]
struct SlowParse {
    path: PathBuf,
    len: u64,
    parse: Duration,
    persist_wait: Duration,
}

struct PipelineProbe {
    persist_q: AtomicUsize,
    persist_q_peak: AtomicUsize,
    persist_block_ns: AtomicU64,
    sqlite_ns: AtomicU64,
    sqlite_batches: AtomicUsize,
    sqlite_rows: AtomicU64,
    peak_rss_mb: AtomicU64,
    window_slow: Mutex<Option<SlowParse>>,
    top_slow: Mutex<Vec<SlowParse>>,
    /// 后台 JSONL 诊断使用的低门槛慢文件榜单（哪怕 `< 250ms` 也能抓到 Top-N）。
    diag_top_slow: Mutex<Vec<SlowParse>>,
}

impl PipelineProbe {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            persist_q: AtomicUsize::new(0),
            persist_q_peak: AtomicUsize::new(0),
            persist_block_ns: AtomicU64::new(0),
            sqlite_ns: AtomicU64::new(0),
            sqlite_batches: AtomicUsize::new(0),
            sqlite_rows: AtomicU64::new(0),
            peak_rss_mb: AtomicU64::new(0),
            window_slow: Mutex::new(None),
            top_slow: Mutex::new(Vec::new()),
            diag_top_slow: Mutex::new(Vec::new()),
        })
    }

    fn note_rss(&self) {
        let Some(mb) = current_rss_mb() else {
            return;
        };
        let mut peak = self.peak_rss_mb.load(Ordering::Relaxed);
        while mb > peak {
            match self.peak_rss_mb.compare_exchange_weak(
                peak,
                mb,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(cur) => peak = cur,
            }
        }
    }

    fn note_sqlite(&self, rows: usize, write: Duration) {
        self.sqlite_ns
            .fetch_add(write.as_nanos() as u64, Ordering::Relaxed);
        self.sqlite_batches.fetch_add(1, Ordering::Relaxed);
        self.sqlite_rows.fetch_add(rows as u64, Ordering::Relaxed);
    }

    fn note_slow(&self, slow: SlowParse) {
        if let Ok(mut w) = self.window_slow.lock() {
            let worse = w.as_ref().map(|p| slow.parse > p.parse).unwrap_or(true);
            if worse {
                *w = Some(slow.clone());
            }
        }
        if let Ok(mut top) = self.top_slow.lock() {
            top.push(slow);
            top.sort_by(|a, b| b.parse.cmp(&a.parse));
            top.truncate(8);
        }
    }

    fn note_diag_slow(&self, slow: SlowParse) {
        if let Ok(mut top) = self.diag_top_slow.lock() {
            top.push(slow);
            top.sort_by(|a, b| b.parse.cmp(&a.parse));
            top.truncate(8);
        }
    }

    fn take_window_slow(&self) -> Option<SlowParse> {
        self.window_slow.lock().ok().and_then(|mut g| g.take())
    }
}

fn current_rss_mb() -> Option<u64> {
    #[cfg(windows)]
    {
        windows_rss_mb()
    }
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/status").ok()?;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
                return Some(kb / 1024);
            }
        }
        None
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

#[cfg(windows)]
fn windows_rss_mb() -> Option<u64> {
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
    }
    #[link(name = "psapi")]
    extern "system" {
        fn GetProcessMemoryInfo(
            process: *mut core::ffi::c_void,
            ppsmemcounters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }
    unsafe {
        let mut pmc = std::mem::zeroed::<ProcessMemoryCounters>();
        pmc.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
        if GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) == 0 {
            return None;
        }
        Some((pmc.working_set_size as u64) / (1024 * 1024))
    }
}

fn fmt_dur(d: Duration) -> String {
    if d.as_secs_f64() >= 1.0 {
        format!("{:.2}s", d.as_secs_f64())
    } else {
        format!("{:.0}ms", d.as_secs_f64() * 1000.0)
    }
}

/// Result of [`sync_units`]. `changed_paths` are keys in `units` (no cloned
/// `FileUnit`s). `units_flushed` means every changed row is already in SQLite.
struct UnitSync {
    reparsed: usize,
    removed: usize,
    kept: usize,
    changed_paths: Vec<PathBuf>,
    deleted_paths: Vec<PathBuf>,
    units_flushed: bool,
    sync_timings: SyncTimings,
}

/// Diff `walked` against `units`: re-parse dirty/new, drop deleted.
/// Dirty files are parsed in bounded batches on a dedicated Rayon pool
/// (not the process-global pool) so tree-sitter TLS dies with the pool.
fn sync_units(
    units: &mut HashMap<PathBuf, FileUnit>,
    walked: &[Walked],
    on_progress: &dyn Fn(&str),
    budget: ReparseBudget,
    focus: Option<&Path>,
    root: &Path,
) -> UnitSync {
    rekey_units(units);

    let walked_paths: std::collections::HashSet<PathBuf> = walked
        .iter()
        .map(|w| normalize_index_path(&w.path))
        .collect();

    let mut deleted_paths = Vec::new();
    let before = units.len();
    units.retain(|p, _| {
        let keep = walked_paths.contains(p);
        if !keep {
            deleted_paths.push(p.clone());
        }
        keep
    });
    let removed = before - units.len();

    let mut dirty: Vec<&Walked> = Vec::new();
    let mut kept = 0usize;
    for w in walked {
        let norm_p = normalize_index_path(&w.path);
        match units.get(&norm_p) {
            Some(u) if u.mtime_ns == w.mtime_ns && u.len == w.len => kept += 1,
            _ => dirty.push(w),
        }
    }
    if dirty.is_empty() {
        return UnitSync {
            reparsed: 0,
            removed,
            kept,
            changed_paths: Vec::new(),
            deleted_paths,
            units_flushed: false,
            sync_timings: SyncTimings::default(),
        };
    }

    let dirty_found = dirty.len();
    let mut dirty = take_reparse_budget(dirty, units, budget, focus, on_progress);
    let dirty_total = dirty.len();
    let deferred = dirty_found.saturating_sub(dirty_total);

    // Largest files first so a 700KB Vue/JS file cannot sit at the end of a
    // 256-file barrier and freeze the progress counter (the 6144 stall).
    dirty.sort_by(|a, b| b.len.cmp(&a.len));

    let threads = parse_parallelism();
    on_progress(&format!(
        "Code graph: re-parsing {dirty_total} changed/new file(s) ({kept} unchanged{}) with {threads} threads...",
        if deferred > 0 {
            format!(", {deferred} deferred")
        } else {
            String::new()
        }
    ));

    // Stream to SQLite once the dirty set is large enough that holding a
    // second copy (changed_units clone + one-shot WAL) would OOM.
    let stream_persist = dirty_total >= PARSE_BATCH_FILES;
    let mut reparsed = 0usize;
    let mut changed_paths = Vec::with_capacity(dirty_total);
    units.reserve(dirty_total);

    // Parse workers encode + send rows as they finish. SQLite batches on a
    // sidecar thread. Result is reported to the UI *before* persist-send so a
    // full queue cannot freeze the 256-file counter (the ~14140 stall).
    let probe = PipelineProbe::new();
    let persist_failed = Arc::new(AtomicBool::new(false));
    let mut persist_tx: Option<mpsc::SyncSender<super::index_db::PreparedUnitWrite>> = None;
    let mut persist_join = None;
    if stream_persist {
        if let Ok(db) = super::index_db::IndexDb::open_shared(root) {
            db.set_bulk_ingest(true);
        }
        let (tx, rx) = mpsc::sync_channel::<super::index_db::PreparedUnitWrite>(PERSIST_QUEUE_CAP);
        let persist_root = root.to_path_buf();
        let persist_probe = probe.clone();
        match std::thread::Builder::new()
            .name("codegraph-persist".into())
            .spawn(move || {
                let Ok(db) = super::index_db::IndexDb::open_shared(&persist_root) else {
                    return;
                };
                let mut batch = Vec::with_capacity(UNIT_WRITE_CHUNK);
                let flush = |batch: &mut Vec<super::index_db::PreparedUnitWrite>| {
                    if batch.is_empty() {
                        return;
                    }
                    let n = batch.len();
                    let t = Instant::now();
                    let _ = db.upsert_units_prepared(batch, &[]);
                    persist_probe.note_sqlite(n, t.elapsed());
                    let _ = persist_probe.persist_q.fetch_update(
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                        |q| Some(q.saturating_sub(n)),
                    );
                    batch.clear();
                };
                loop {
                    match rx.recv() {
                        Ok(item) => {
                            batch.push(item);
                            while batch.len() < UNIT_WRITE_CHUNK {
                                match rx.try_recv() {
                                    Ok(i) => batch.push(i),
                                    Err(_) => break,
                                }
                            }
                            if batch.len() >= UNIT_WRITE_CHUNK {
                                flush(&mut batch);
                            }
                        }
                        Err(_) => {
                            flush(&mut batch);
                            break;
                        }
                    }
                }
            }) {
            Ok(h) => {
                persist_tx = Some(tx);
                persist_join = Some(h);
            }
            Err(_) => persist_failed.store(true, Ordering::Relaxed),
        }
    }

    // Dedicated pool so per-thread tree-sitter Parser/Query TLS dies with
    // the pool — before compose / graph serialize — instead of living on
    // the process-global Rayon workers for the rest of the CLI run.
    let parse_wall = Instant::now();
    let mut last_mark = parse_wall;
    {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("codegraph-parse-{i}"))
            .build()
            .ok();

        let (result_tx, result_rx) = mpsc::channel::<(PathBuf, Option<FileUnit>)>();
        let persist_failed_w = persist_failed.clone();
        let worker_probe = probe.clone();

        std::thread::scope(|s| {
            s.spawn(|| {
                let job = || {
                    dirty.par_iter().for_each_with(
                        (result_tx, persist_tx, worker_probe),
                        |(rtx, ptx, probe), w| {
                            let t_parse = Instant::now();
                            let unit = parse_unit(w);
                            let parse_d = t_parse.elapsed();
                            let norm_p = normalize_index_path(&w.path);
                            let prepared = match (ptx.as_ref(), unit.as_ref()) {
                                (Some(_), Some(u)) => {
                                    super::index_db::PreparedUnitWrite::from_unit(norm_p.clone(), u)
                                }
                                _ => None,
                            };
                            let _ = rtx.send((norm_p, unit));
                            let mut persist_wait = Duration::ZERO;
                            if let (Some(tx), Some(prep)) = (ptx.as_ref(), prepared) {
                                let t_send = Instant::now();
                                match tx.send(prep) {
                                    Ok(()) => {
                                        persist_wait = t_send.elapsed();
                                        let q = probe
                                            .persist_q
                                            .fetch_add(1, Ordering::Relaxed)
                                            .saturating_add(1);
                                        probe.persist_q_peak.fetch_max(q, Ordering::Relaxed);
                                        probe.persist_block_ns.fetch_add(
                                            persist_wait.as_nanos() as u64,
                                            Ordering::Relaxed,
                                        );
                                    }
                                    Err(_) => persist_failed_w.store(true, Ordering::Relaxed),
                                }
                            }
                            if parse_d >= SLOW_PARSE || persist_wait >= SLOW_PARSE {
                                probe.note_slow(SlowParse {
                                    path: w.path.clone(),
                                    len: w.len,
                                    parse: parse_d,
                                    persist_wait,
                                });
                            }
                            if parse_d >= DIAG_SLOW_PARSE || persist_wait >= DIAG_SLOW_PARSE {
                                probe.note_diag_slow(SlowParse {
                                    path: w.path.clone(),
                                    len: w.len,
                                    parse: parse_d,
                                    persist_wait,
                                });
                            }
                        },
                    );
                };
                match pool.as_ref() {
                    Some(p) => p.install(job),
                    None => job(),
                }
            });

            while let Ok((path, unit)) = result_rx.recv() {
                reparsed += 1;
                match unit {
                    Some(u) => {
                        changed_paths.push(path.clone());
                        units.insert(path, u);
                    }
                    None => {
                        units.remove(&path);
                        deleted_paths.push(path);
                    }
                }
                if reparsed % PARSE_BATCH_FILES == 0 || reparsed == dirty_total {
                    let interval = last_mark.elapsed();
                    last_mark = Instant::now();
                    probe.note_rss();
                    let q = probe.persist_q.load(Ordering::Relaxed);
                    let rss = current_rss_mb();
                    let n = if reparsed % PARSE_BATCH_FILES == 0 {
                        PARSE_BATCH_FILES
                    } else {
                        reparsed % PARSE_BATCH_FILES
                    };
                    let rate = if interval.as_secs_f64() > 0.0 {
                        n as f64 / interval.as_secs_f64()
                    } else {
                        0.0
                    };
                    let mut line = format!(
                        "Code graph: re-parsed {reparsed}/{dirty_total}  {}  {rate:.0}/s  persist_q={q}/{PERSIST_QUEUE_CAP}",
                        fmt_dur(interval)
                    );
                    if let Some(mb) = rss {
                        line.push_str(&format!("  rss={mb}MB"));
                    }
                    on_progress(&line);
                    if interval >= SLOW_INTERVAL {
                        if let Some(slow) = probe.take_window_slow() {
                            on_progress(&format!(
                                "  stall: {} ({}KB, parse={}, persist_wait={})",
                                path_for_display(&slow.path),
                                slow.len / 1024,
                                fmt_dur(slow.parse),
                                fmt_dur(slow.persist_wait)
                            ));
                        } else {
                            on_progress(&format!(
                                "  stall: no single slow file (queue/memory pressure more likely)"
                            ));
                        }
                    } else {
                        let _ = probe.take_window_slow();
                    }
                }
            }
        });
    }
    let parse_wall_d = parse_wall.elapsed();

    on_progress(&format!(
        "Code graph: finished parse of {dirty_total} dirty files ({threads} threads)."
    ));

    let t_flush = Instant::now();
    if let Some(h) = persist_join.take() {
        let _ = h.join();
    }
    let flush_d = t_flush.elapsed();
    let t_wal = Instant::now();
    if stream_persist {
        if let Ok(db) = super::index_db::IndexDb::open_shared(root) {
            db.set_bulk_ingest(false);
        }
        if persist_failed.load(Ordering::Relaxed) {
            persist_paths(root, units, &changed_paths, &[]);
        }
    }
    let wal_d = t_wal.elapsed();

    if stream_persist || dirty_total >= PARSE_BATCH_FILES {
        let sqlite = Duration::from_nanos(probe.sqlite_ns.load(Ordering::Relaxed));
        let blocked = Duration::from_nanos(probe.persist_block_ns.load(Ordering::Relaxed));
        let peak_q = probe.persist_q_peak.load(Ordering::Relaxed);
        let batches = probe.sqlite_batches.load(Ordering::Relaxed);
        let rows = probe.sqlite_rows.load(Ordering::Relaxed);
        let peak_rss = probe.peak_rss_mb.load(Ordering::Relaxed);
        let mut summary = format!(
            "Code graph: pipeline wall={}  sqlite={} ({} batches, {} rows)  persist_block={}  peak_q={peak_q}  flush={}  wal_switch={}",
            fmt_dur(parse_wall_d),
            fmt_dur(sqlite),
            batches,
            rows,
            fmt_dur(blocked),
            fmt_dur(flush_d),
            fmt_dur(wal_d)
        );
        if peak_rss > 0 {
            summary.push_str(&format!("  peak_rss={peak_rss}MB"));
        }
        on_progress(&summary);
        if let Ok(top) = probe.top_slow.lock() {
            for (i, s) in top.iter().take(5).enumerate() {
                on_progress(&format!(
                    "  slow[{}]: {} ({}KB, parse={}, persist_wait={})",
                    i + 1,
                    path_for_display(&s.path),
                    s.len / 1024,
                    fmt_dur(s.parse),
                    fmt_dur(s.persist_wait)
                ));
            }
        }
    }

    let units_flushed = stream_persist && !persist_failed.load(Ordering::Relaxed);
    let sqlite_stream_d = Duration::from_nanos(probe.sqlite_ns.load(Ordering::Relaxed));
    let persist_block_d = Duration::from_nanos(probe.persist_block_ns.load(Ordering::Relaxed));
    let slow_parse_top = probe
        .diag_top_slow
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    UnitSync {
        reparsed,
        removed,
        kept,
        changed_paths,
        deleted_paths,
        units_flushed,
        sync_timings: SyncTimings {
            parse_wall_ms: duration_ms_u64(parse_wall_d),
            parse_threads: threads,
            stream_persist,
            sqlite_stream_ms: duration_ms_u64(sqlite_stream_d),
            persist_block_ms: duration_ms_u64(persist_block_d),
            flush_ms: duration_ms_u64(flush_d),
            wal_switch_ms: duration_ms_u64(wal_d),
            slow_parse_top,
        },
    }
}

/// Build a fresh code graph for `root` (walk → parse → resolve). O(repo), CPU-bound.
pub fn build_graph(root: &Path) -> CodeGraph {
    let root = super::canonical(root);
    let files = collect_files(&root);
    let mut units = HashMap::new();
    for w in &files {
        if let Some(u) = parse_unit(w) {
            units.insert(normalize_index_path(&w.path), u);
        }
    }
    compose_graph(&root, &mut units, &|_| {})
}

/// Shared, lazily-built **incremental** code index the graph tools hold.
///
/// - Per-file [`FileUnit`]s: only dirty files are re-parsed.
/// - Graph is recomposed from units after unit-level changes (full call resolve is
///   still global; tree-sitter work is not).
/// - Concurrent callers **single-flight** one refresh.
/// - Optional background poller keeps the last workspace warm after registration.
pub struct CodeIndex {
    inner: Mutex<IndexState>,
    cv: Condvar,
    /// Background refresher already spawned for this index instance.
    watcher_started: AtomicBool,
    /// 编辑/写入发生时无锁递增；阻止途中落盘的编辑被并发 `restat` 结束后误写成“全仓干净”。
    restat_epoch: std::sync::atomic::AtomicU64,
}

struct IndexState {
    /// Last workspace root this index was built for (canonical).
    root: Option<PathBuf>,
    /// Monotonic revision for query-cache invalidation. Incremented on every
    /// in-memory graph mutation (fast patch, file removal, reconcile compose).
    /// `walk_fp` alone is not enough: a fast-patched edit changes the graph
    /// without a new walk.
    graph_revision: u64,
    /// Walk fingerprint of the last successful sync (path+mtime+len of all files).
    walk_fp: u64,
    /// Per-file parse units — the incremental cache.
    units: HashMap<PathBuf, FileUnit>,
    /// Composed query graph (derived from `units`).
    graph: Option<Arc<CodeGraph>>,
    /// Directory aggregate index (derived from `graph`), persisted in SQLite
    /// meta. `None` = not yet built → tools fall back to a live graph walk.
    dirindex: Option<Arc<super::retrieval::DirIndex>>,
    /// Corpus statistics for BM25 (IDF / avgdl), persisted in SQLite meta
    /// and reused across sessions. `None` = not yet built → the query path
    /// builds once and caches here.
    idf_stats: Option<Arc<super::retrieval::IdfStats>>,
    /// Per-symbol concept vectors (symbol name → concept projection), lazily
    /// built and cached so every query / session sharing this `CodeIndex`
    /// reuses them instead of re-projecting every symbol on every query.
    concept_vectors: Option<Arc<std::collections::HashMap<SymbolId, Vec<f32>>>>,
    /// CJK/ASCII postings for candidate pruning. Built lazily for large graphs.
    /// A full recompose clears it; fast-patched symbols are carried separately
    /// in `candidate_pending` so we do not rebuild the whole index per edit.
    candidate_index: Option<Arc<super::retrieval::CandidateIndex>>,
    /// Symbols patched since the postings index was built. They are force-added
    /// to every candidate set so a new/renamed symbol is never missed without
    /// rebuilding the whole index on each agent edit.
    candidate_pending: HashSet<SymbolId>,
    /// True while one thread builds `candidate_index` so concurrent queries wait
    /// instead of building duplicate multi-MB postings indexes in parallel.
    building_candidates: bool,
    /// True while one thread loads/builds `idf_stats` so concurrent queries share
    /// a single build instead of multiplying peak RSS by query concurrency.
    building_idf: bool,
    /// True while one thread runs a full (`focus == None`) warm NTFS restat + discover
    /// so concurrent queries coalesce instead of multiplying filesystem pressure.
    restating_full: bool,
    /// Last instant a full (`focus == None`) warm restat saw zero dirty/missing/new files.
    last_full_restat_ok: Option<Instant>,
    building: bool,
    /// Stats from the most recent refresh (for `jeikcode init` reporting).
    last_stats: Option<RefreshStats>,
    /// Last instant an edit or incremental update occurred (for background debouncing).
    last_update_instant: Option<Instant>,
    /// Last instant a query/lookup accessed the index (drives 2-tier idle eviction;
    /// diagnostic reads like `last_stats`/`memory_stats_json` must NOT update this).
    last_access_instant: Option<Instant>,
    /// True after `update_single_file` patched memory. The next `get()` must
    /// return that graph without walking the workspace — otherwise every agent
    /// edit is followed by a 10s+ "incremental" reindex of every file.
    fast_patch_pending: bool,
}

impl Default for IndexState {
    fn default() -> Self {
        Self {
            root: None,
            graph_revision: 1,
            walk_fp: 0,
            units: HashMap::new(),
            graph: None,
            dirindex: None,
            idf_stats: None,
            concept_vectors: None,
            candidate_index: None,
            candidate_pending: HashSet::new(),
            building_candidates: false,
            building_idf: false,
            restating_full: false,
            last_full_restat_ok: None,
            building: false,
            last_stats: None,
            last_update_instant: None,
            last_access_instant: None,
            fast_patch_pending: false,
        }
    }
}

impl Default for CodeIndex {
    fn default() -> Self {
        Self {
            inner: Mutex::new(IndexState::default()),
            cv: Condvar::new(),
            watcher_started: AtomicBool::new(false),
            restat_epoch: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

#[derive(Default)]
struct SymbolMemBreakdown {
    name_sig_doc_bytes: u64,
    path_bytes: u64,
    seen_path_ptrs: HashSet<usize>,
    inline_comments_bytes: u64,
    comments_bytes: u64,
    comments_count: usize,
    string_literals_bytes: u64,
    string_literals_count: usize,
    sql_predicates_bytes: u64,
    sql_predicates_count: usize,
    vec_cap_bytes: u64,
}

impl SymbolMemBreakdown {
    fn add(&mut self, sym: &SymbolNode) {
        self.name_sig_doc_bytes = self
            .name_sig_doc_bytes
            .saturating_add(sym.name.len() as u64)
            .saturating_add(sym.signature.as_ref().map_or(0, |s| s.len()) as u64)
            .saturating_add(sym.docstring.as_ref().map_or(0, |s| s.len()) as u64);
        // `sym.file` 为按文件驻留的 `Arc<Path>`，按数据指针去重统计真实堆占用。
        let ptr = Arc::as_ptr(&sym.file) as *const u8 as usize;
        if self.seen_path_ptrs.insert(ptr) {
            self.path_bytes = self
                .path_bytes
                .saturating_add(sym.file.as_os_str().len() as u64);
        }
        for s in sym.inline_comments.iter() {
            self.inline_comments_bytes = self.inline_comments_bytes.saturating_add(s.len() as u64);
        }
        self.comments_count = self.comments_count.saturating_add(sym.comments.len());
        for c in sym.comments.iter() {
            self.comments_bytes = self.comments_bytes.saturating_add(c.text.len() as u64);
            if let super::graph::CommentScope::BranchInline { ref branch_kind } = c.scope {
                self.comments_bytes = self
                    .comments_bytes
                    .saturating_add(branch_kind.capacity() as u64);
            }
        }
        self.string_literals_count = self
            .string_literals_count
            .saturating_add(sym.string_literals.len());
        for s in sym.string_literals.iter() {
            self.string_literals_bytes = self.string_literals_bytes.saturating_add(s.len() as u64);
        }
        self.sql_predicates_count = self
            .sql_predicates_count
            .saturating_add(sym.sql_predicates.len());
        for p in sym.sql_predicates.iter() {
            self.sql_predicates_bytes = self
                .sql_predicates_bytes
                .saturating_add(p.raw_clause.len() as u64);
            for f in p.target_fields.iter() {
                self.sql_predicates_bytes =
                    self.sql_predicates_bytes.saturating_add(f.len() as u64);
            }
        }
        self.vec_cap_bytes = self
            .vec_cap_bytes
            .saturating_add((sym.inline_comments.len() * std::mem::size_of::<Box<str>>()) as u64)
            .saturating_add(
                (sym.comments.len() * std::mem::size_of::<super::graph::StructuredComment>())
                    as u64,
            )
            .saturating_add((sym.string_literals.len() * std::mem::size_of::<Box<str>>()) as u64)
            .saturating_add(
                (sym.sql_predicates.len() * std::mem::size_of::<super::graph::SqlPredicate>())
                    as u64,
            );
    }

    fn total_bytes(&self) -> u64 {
        self.name_sig_doc_bytes
            .saturating_add(self.path_bytes)
            .saturating_add(self.inline_comments_bytes)
            .saturating_add(self.comments_bytes)
            .saturating_add(self.string_literals_bytes)
            .saturating_add(self.sql_predicates_bytes)
            .saturating_add(self.vec_cap_bytes)
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "total_bytes": self.total_bytes(),
            "name_sig_doc_bytes": self.name_sig_doc_bytes,
            "path_bytes": self.path_bytes,
            "inline_comments_bytes": self.inline_comments_bytes,
            "comments_count": self.comments_count,
            "comments_bytes": self.comments_bytes,
            "string_literals_count": self.string_literals_count,
            "string_literals_bytes": self.string_literals_bytes,
            "sql_predicates_count": self.sql_predicates_count,
            "sql_predicates_bytes": self.sql_predicates_bytes,
            "vec_cap_bytes": self.vec_cap_bytes,
        })
    }
}

/// Serializes cold SQLite graph loads across concurrent pool slots so two
/// workspaces waking at the same instant do not double peak RSS. Warm queries
/// never acquire this gate.
static COLD_BUILD_GATE: Mutex<()> = Mutex::new(());

impl CodeIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn is_building_any(&self) -> bool {
        let Ok(state) = self.inner.try_lock() else {
            return true;
        };
        state.building || state.building_candidates || state.building_idf || state.restating_full
    }

    pub(crate) fn last_access_instant(&self) -> Option<Instant> {
        self.inner
            .try_lock()
            .ok()
            .and_then(|s| s.last_access_instant)
    }

    pub(crate) fn approx_resident_bytes(&self) -> u64 {
        let Ok(state) = self.inner.try_lock() else {
            return 0;
        };
        let mut total = 0u64;
        if let Some(ref g) = state.graph {
            let (_, _, _, text_arena_bytes) = g.compact_text_stats();
            total = total
                .saturating_add(
                    (g.nodes.capacity()
                        * (std::mem::size_of::<SymbolId>()
                            + std::mem::size_of::<SymbolNode>()
                            + 16)) as u64,
                )
                .saturating_add(g.edges_cap_bytes())
                .saturating_add(text_arena_bytes)
                .saturating_add(
                    (g.edge_map_capacity()
                        + g.file_symbols.capacity()
                        + g.file_mtimes.capacity()
                        + g.by_name.capacity()) as u64
                        * 48,
                );
        }
        if let Some(ref cand) = state.candidate_index {
            total = total.saturating_add(
                cand.memory_stats_json()
                    .get("approx_bytes")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            );
        }
        if let Some(ref idf) = state.idf_stats {
            total = total.saturating_add(
                idf.memory_stats_json()
                    .get("approx_bytes")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            );
        }
        if let Some(ref dir) = state.dirindex {
            total = total.saturating_add(
                dir.memory_stats_json()
                    .get("approx_bytes")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            );
        }
        total
    }

    /// Non-blocking memory occupancy estimate for `JEIKCODE_PERF_TRACE`.
    pub fn memory_stats_json(&self) -> serde_json::Value {
        let Ok(state) = self.inner.try_lock() else {
            return serde_json::json!({ "initialized": true, "contended": true });
        };
        let mut units_nodes: usize = 0;
        let mut units_calls: usize = 0;
        let mut units_breakdown = SymbolMemBreakdown::default();
        let mut units_call_bytes: u64 = 0;
        for (path, unit) in &state.units {
            units_breakdown.path_bytes = units_breakdown
                .path_bytes
                .saturating_add(path.as_os_str().len() as u64);
            units_nodes = units_nodes.saturating_add(unit.nodes.len());
            units_calls = units_calls.saturating_add(unit.calls.len());
            for sym in &unit.nodes {
                units_breakdown.add(sym);
            }
            for call in &unit.calls {
                units_call_bytes = units_call_bytes
                    .saturating_add(call.caller_name.capacity() as u64)
                    .saturating_add(call.callee_name.capacity() as u64);
            }
        }
        let graph_stats = if let Some(ref g) = state.graph {
            let edges_out = g.edges_out_count();
            let edges_in = g.edges_in_count();
            let edges_cap_bytes = g.edges_cap_bytes();
            let (arena_bytes, arena_dead_bytes, arena_nodes, arena_approx_bytes) =
                g.compact_text_stats();
            let mut node_breakdown = SymbolMemBreakdown::default();
            for n in g.nodes.values() {
                node_breakdown.add(n);
                let (sig_doc, c_cnt, c_bytes, l_cnt, l_bytes, s_cnt, s_bytes) =
                    g.compact_node_stats_add(n);
                node_breakdown.name_sig_doc_bytes =
                    node_breakdown.name_sig_doc_bytes.saturating_add(sig_doc);
                node_breakdown.comments_count = node_breakdown.comments_count.saturating_add(c_cnt);
                node_breakdown.comments_bytes =
                    node_breakdown.comments_bytes.saturating_add(c_bytes);
                node_breakdown.string_literals_count =
                    node_breakdown.string_literals_count.saturating_add(l_cnt);
                node_breakdown.string_literals_bytes =
                    node_breakdown.string_literals_bytes.saturating_add(l_bytes);
                node_breakdown.sql_predicates_count =
                    node_breakdown.sql_predicates_count.saturating_add(s_cnt);
                node_breakdown.sql_predicates_bytes =
                    node_breakdown.sql_predicates_bytes.saturating_add(s_bytes);
            }
            // `by_name` 的键与 `node.name` 共享同一份 `Arc<str>` 堆分配，无额外字符串拷贝开销。
            let by_name_key_bytes: u64 = 0;
            let by_name_vec_bytes: u64 = g
                .by_name
                .values()
                .map(|v| (v.capacity() * std::mem::size_of::<SymbolId>()) as u64)
                .sum();
            let file_symbols_bytes: u64 = g
                .file_symbols
                .iter()
                .map(|(p, v)| {
                    p.as_os_str().len() as u64
                        + (v.capacity() * std::mem::size_of::<SymbolId>()) as u64
                })
                .sum();
            let file_mtimes_bytes: u64 = g
                .file_mtimes
                .keys()
                .map(|p| p.as_os_str().len() as u64 + 16)
                .sum();
            let map_overhead_bytes = (g.edge_map_capacity()
                + g.file_symbols.capacity()
                + g.file_mtimes.capacity()
                + g.by_name.capacity()) as u64
                * 48;
            let struct_bytes = (g.nodes.capacity()
                * (std::mem::size_of::<SymbolId>() + std::mem::size_of::<SymbolNode>() + 16))
                as u64
                + edges_cap_bytes
                + by_name_key_bytes
                + by_name_vec_bytes
                + file_symbols_bytes
                + file_mtimes_bytes
                + map_overhead_bytes;
            serde_json::json!({
                "present": true,
                "nodes": g.nodes.len(),
                "nodes_cap": g.nodes.capacity(),
                "edges_out": edges_out,
                "edges_in": edges_in,
                "edges_cap_bytes": edges_cap_bytes,
                "edges_csr_flat": g.edge_map_capacity() > 0 && edges_cap_bytes > 0,
                "compact_text_arena_bytes": arena_bytes,
                "compact_text_dead_bytes": arena_dead_bytes,
                "compact_text_nodes": arena_nodes,
                "compact_text_approx_bytes": arena_approx_bytes,
                "file_symbols": g.file_symbols.len(),
                "file_symbols_bytes": file_symbols_bytes,
                "file_mtimes_bytes": file_mtimes_bytes,
                "by_name": g.by_name.len(),
                "by_name_key_bytes": by_name_key_bytes,
                "by_name_vec_bytes": by_name_vec_bytes,
                "map_overhead_bytes": map_overhead_bytes,
                "approx_struct_and_edge_bytes": struct_bytes,
                "node_breakdown": node_breakdown.to_json(),
            })
        } else {
            serde_json::json!({ "present": false })
        };
        let (concept_entries, concept_floats) = match state.concept_vectors.as_ref() {
            Some(map) => (map.len(), map.values().map(Vec::len).sum::<usize>()),
            None => (0, 0),
        };
        let root_name = state
            .root
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let (ts_threads, ts_instances) = super::symbols::ts_parser_stats();
        serde_json::json!({
            "initialized": true,
            "root_name": root_name,
            "graph_revision": state.graph_revision,
            "building": state.building,
            "units_count": state.units.len(),
            "units_nodes": units_nodes,
            "units_calls": units_calls,
            "units_call_bytes": units_call_bytes,
            "units_breakdown": units_breakdown.to_json(),
            "graph": graph_stats,
            "dirindex": state.dirindex.as_ref().map(|d| d.memory_stats_json()),
            "idf_stats": state.idf_stats.as_ref().map(|s| s.memory_stats_json()),
            "concept_vectors_entries": concept_entries,
            "concept_vectors_bytes": (concept_floats * 4) as u64,
            "candidate_index": state.candidate_index.as_ref().map(|c| c.memory_stats_json()),
            "candidate_pending_count": state.candidate_pending.len(),
            "ts_parsers": {
                "threads": ts_threads,
                "instances": ts_instances,
            },
        })
    }

    /// Start a cheap background poller that incrementally refreshes the last-used
    /// workspace so `git pull` / editor saves land without waiting for the next tool.
    /// Debounced when active agent edits or quick-updates have recently occurred.
    /// Safe to call multiple times; only the first starts the thread.
    pub fn start_background_refresh(self: &Arc<Self>) {
        // In the event-driven architecture, file writes directly trigger fast-path
        // in-memory updates via `update_single_file` with SQLite WAL write-through.
        // Periodic background disk-scanning polling is intentionally disabled to eliminate
        // lock contention and CPU/IO jitter.
    }

    /// 两档闲置休眠：
    /// - 第一档（`derived_ttl`，默认 3 分钟）卸载派生检索索引（`candidate_index`、`idf_stats`、`concept_vectors`、`dirindex`）。
    /// - 第二档（`graph_ttl`，默认 10 分钟）卸载 `graph` 与 `units` 并清空 `code_explore` 结果缓存，
    ///   同时保留 `root` 与 `walk_fp`，保证休眠期间 `update_single_file` 仍增量直写 SQLite、下次查询无 `--force` 冷载入。
    pub fn evict_idle_tiers(&self, derived_ttl: Duration, graph_ttl: Duration) -> (bool, bool) {
        let (dropped_derived, dropped_graph) = {
            let Ok(mut guard) = self.inner.try_lock() else {
                return (false, false);
            };
            if guard.building
                || guard.building_candidates
                || guard.building_idf
                || guard.restating_full
            {
                return (false, false);
            }
            let Some(last_access) = guard.last_access_instant else {
                return (false, false);
            };
            let idle = last_access.elapsed();
            let mut dropped_derived = false;
            if idle >= derived_ttl {
                if guard.candidate_index.take().is_some() {
                    dropped_derived = true;
                }
                if !guard.candidate_pending.is_empty() {
                    guard.candidate_pending.clear();
                    guard.candidate_pending.shrink_to_fit();
                    dropped_derived = true;
                }
                if guard.idf_stats.take().is_some() {
                    dropped_derived = true;
                }
                if guard.concept_vectors.take().is_some() {
                    dropped_derived = true;
                }
                if guard.dirindex.take().is_some() {
                    dropped_derived = true;
                }
            }
            let mut dropped_graph = false;
            if idle >= graph_ttl {
                if guard.graph.take().is_some() {
                    dropped_graph = true;
                }
                if !guard.units.is_empty() {
                    guard.units.clear();
                    guard.units.shrink_to_fit();
                    dropped_graph = true;
                }
                guard.last_full_restat_ok = None;
                guard.fast_patch_pending = false;
            }
            (dropped_derived, dropped_graph)
        };
        if dropped_graph {
            super::explore::clear_query_cache();
        }
        (dropped_derived, dropped_graph)
    }

    /// Notify the code index that a file was modified, triggering a fast
    /// in-memory unit parse and local graph/vector patch in 1-3ms without
    /// full directory tree scanning or global recomposition.
    pub fn update_single_file(&self, path: &Path, content: Option<&str>) -> bool {
        let norm_path = normalize_index_path(&super::canonical(path));
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };

        // Never invent a workspace root from the file's parent — that made the
        // next `code_explore` (which uses the real workspace root) look like a
        // different project and throw away the whole in-memory index.
        let Some(root) = guard.root.clone() else {
            return false;
        };
        if !path_within_root(&root, &norm_path) {
            // 禁止把工作区外的编辑（例如用户目录或并行打开的其他仓库）写入当前仓库图谱。
            return false;
        }
        if IgnorePolicy::is_ignored_at(&root, &norm_path) {
            // Ignore rules must also win over agent fast-path edits. Otherwise an
            // edit to a build/vendor/credential path silently re-enters the graph.
            return false;
        }

        let ext_ok = norm_path
            .extension()
            .and_then(|e| e.to_str())
            .map(is_indexed_ext)
            .unwrap_or(false);
        if !ext_ok || is_generated_source(&norm_path) || path_under_skip_dir(&norm_path) {
            return false;
        }

        if guard.graph.is_none() {
            // 二档休眠期间跳过内存/单表写入，保留 SQLite `file_units` 与 `graph_meta` 一致；
            // 下次唤醒会通过 `restat_known_units` 自动增量重解析。
            return false;
        }

        let (source, mtime_ns, len) = match content {
            Some(text) => {
                let md = std::fs::metadata(&norm_path).ok();
                let mtime_ns = md
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or_else(|| {
                        std::time::SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_nanos())
                            .unwrap_or(0)
                    });
                // Use on-disk byte length (not UTF-8 char len) so the next
                // restat/`collect_files` comparison does not mark this file dirty.
                let disk_len = md.as_ref().map(|m| m.len()).unwrap_or(text.len() as u64);
                (text.to_string(), mtime_ns, disk_len)
            }
            None => {
                let Ok(md) = std::fs::metadata(&norm_path) else {
                    guard.units.remove(&norm_path);
                    if let Some(graph) = guard.graph.as_mut() {
                        let g_mut = Arc::make_mut(graph);
                        g_mut.remove_file(&norm_path);
                    }
                    guard.last_stats = Some(RefreshStats {
                        reparsed: 0,
                        removed: 1,
                        kept: guard.units.len(),
                        cache_hit: false,
                        removed_files: vec![norm_path.clone()],
                        ..Default::default()
                    });
                    guard.graph_revision = guard.graph_revision.wrapping_add(1);
                    guard.last_update_instant = Some(Instant::now());
                    guard.last_full_restat_ok = None;
                    guard.fast_patch_pending = true;
                    drop(guard);
                    persist_units_incremental(&root, &[], &[norm_path]);
                    return true;
                };
                let mtime_ns = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let Ok(text) = std::fs::read_to_string(&norm_path) else {
                    return false;
                };
                let l = md.len();
                (text, mtime_ns, l)
            }
        };

        if len > max_index_file_bytes(&norm_path) {
            return false;
        }

        let source = super::strip_utf8_bom(&source);
        let Some((nodes, calls)) = parse_file(&norm_path, source) else {
            guard.units.remove(&norm_path);
            if let Some(graph) = guard.graph.as_mut() {
                let g_mut = Arc::make_mut(graph);
                g_mut.remove_file(&norm_path);
            }
            guard.fast_patch_pending = true;
            guard.graph_revision = guard.graph_revision.wrapping_add(1);
            drop(guard);
            persist_units_incremental(&root, &[], &[norm_path]);
            return true;
        };

        let unit = FileUnit {
            mtime_ns,
            len,
            nodes,
            calls,
            parse_failed: false,
        };

        if let Some(graph) = guard.graph.as_mut() {
            let g = Arc::make_mut(graph);
            patch_graph_with_unit(g, &norm_path, &unit, &root);
        }

        // Fast concept vectors patch for modified symbols — do NOT drop the
        // whole map (rebuilding it is the 50s retrieval stall).
        if let Some(concept_map) = guard.concept_vectors.as_mut() {
            let map = Arc::make_mut(concept_map);
            for node in &unit.nodes {
                map.insert(
                    node.id,
                    super::retrieval::concept_projection(&node.name, &HashSet::new()),
                );
            }
        }

        guard.units.insert(norm_path.clone(), unit.clone());
        guard
            .candidate_pending
            .extend(unit.nodes.iter().map(|node| node.id));
        guard.last_stats = Some(RefreshStats {
            reparsed: 1,
            removed: 0,
            kept: guard.units.len().saturating_sub(1),
            cache_hit: false,
            reparsed_files: vec![norm_path.clone()],
            ..Default::default()
        });
        guard.last_update_instant = Some(Instant::now());
        guard.last_full_restat_ok = None;
        guard.fast_patch_pending = true;
        guard.graph_revision = guard.graph_revision.wrapping_add(1);
        drop(guard);

        persist_units_incremental(&root, &[(norm_path, unit)], &[]);
        true
    }

    /// Mark that an edit occurred on `path`, recording the debounce timestamp.
    pub fn notify_file_changed(&self, path: &Path) {
        let _ = self.update_single_file(path, None);
    }

    /// 仅失效短时全仓 `restat` 冷却时间戳，不在编辑期解析 AST、克隆图谱或唤醒休眠索引。
    pub(crate) fn invalidate_warm_restat(&self) {
        self.restat_epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if let Ok(mut guard) = self.inner.try_lock() {
            guard.last_full_restat_ok = None;
            guard.fast_patch_pending = false;
        }
    }

    /// Cached graph lookup with no progress callbacks (tests / internal).
    ///
    /// Query-time: incrementally refreshes an **existing** non-empty
    /// `.jeikcode/codegraph` index. Does **not** create a first index — that
    /// requires [`init_workspace_index`] / `jeikcode init`.
    pub fn get(&self, root: &Path) -> Arc<CodeGraph> {
        self.reconcile_workspace(root, None, &|_| {}, ReparseBudget::Query)
    }

    /// Explicit first/full reconcile (same budget as `jeikcode init`).
    pub fn build(&self, root: &Path) -> Arc<CodeGraph> {
        self.reconcile_workspace(root, None, &|_| {}, ReparseBudget::Unlimited)
    }

    /// Like [`get`], but restat/discover only under `focus` (a `code_explore`
    /// `path:` scope). SQLite + the rest of the workspace stay untouched.
    pub fn get_scoped(&self, root: &Path, focus: Option<&Path>) -> Arc<CodeGraph> {
        self.reconcile_workspace(root, focus, &|_| {}, ReparseBudget::Query)
    }

    /// Current graph fingerprint (walk fingerprint) for `root`, or `None` if
    /// no graph is loaded. Callers can key result caches on this.
    pub fn fingerprint(&self, root: &Path) -> Option<u64> {
        let root = super::canonical(root);
        let guard = self.inner.lock().unwrap();
        if guard.root.as_ref() == Some(&root) {
            Some(guard.walk_fp)
        } else {
            None
        }
    }

    /// Monotonic graph revision for query-cache keys. Unlike [`fingerprint`],
    /// this advances on fast in-memory patches that do not trigger a walk.
    pub fn graph_revision(&self, root: &Path) -> Option<u64> {
        let root = super::canonical(root);
        let guard = self.inner.lock().unwrap();
        if guard.root.as_ref() == Some(&root) {
            Some(guard.graph_revision)
        } else {
            None
        }
    }

    /// Symbols patched since the candidate postings were built. Force-include
    /// them in the next candidate set so a fast-patched symbol is never missed.
    pub fn candidate_pending_ids(&self, root: &Path) -> HashSet<SymbolId> {
        let root = super::canonical(root);
        let guard = self.inner.lock().unwrap();
        if guard.root.as_ref() == Some(&root) {
            guard.candidate_pending.clone()
        } else {
            HashSet::new()
        }
    }

    /// Postings index for candidate pruning. Built lazily once per graph
    /// revision; small graphs return `None` so the caller keeps the simpler
    /// full scan (the postings overhead is not worth it below ~4k symbols).
    ///
    /// Must NOT be called from inside a global `rayon` worker thread because
    /// concurrent callers wait on `self.cv` while the builder runs `par_chunks`
    /// on the global `rayon` pool.
    pub fn get_candidate_index(
        &self,
        root: &Path,
    ) -> Option<Arc<super::retrieval::CandidateIndex>> {
        const MIN_CANDIDATE_GRAPH_SYMBOLS: usize = 4_000;
        let root = super::canonical(root);
        let (graph, revision) = {
            let mut guard = self.inner.lock().unwrap();
            loop {
                if guard.root.as_ref() != Some(&root) {
                    return None;
                }
                if let Some(index) = guard.candidate_index.clone() {
                    guard.last_access_instant = Some(Instant::now());
                    return Some(index);
                }
                if guard.building || guard.building_candidates {
                    guard = self.cv.wait(guard).unwrap();
                    continue;
                }
                let graph = guard.graph.clone()?;
                if graph.node_count() < MIN_CANDIDATE_GRAPH_SYMBOLS {
                    return None;
                }
                guard.building_candidates = true;
                break (graph, guard.graph_revision);
            }
        };

        // Ensure `building_candidates` is always cleared even if building panics.
        struct ResetBuildingCandidates<'a>(&'a CodeIndex);
        impl Drop for ResetBuildingCandidates<'_> {
            fn drop(&mut self) {
                let mut guard = match self.0.inner.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                if guard.building_candidates {
                    guard.building_candidates = false;
                    self.0.cv.notify_all();
                }
            }
        }
        let reset_guard = ResetBuildingCandidates(self);

        // Build outside the lock; a stale build is discarded below.
        crate::session::perf_trace::record_phase_mem("ci_cand_start");
        let started = Instant::now();
        let mut raw_candidates = super::retrieval::CandidateIndex::build(&graph);
        crate::session::perf_trace::record_phase_mem("ci_cand_built");
        raw_candidates.shrink_to_fit();
        crate::session::perf_trace::record_phase_mem("ci_cand_shrink");
        let built = Arc::new(raw_candidates);
        let build_ms = started.elapsed().as_secs_f64() * 1000.0;
        crate::session::perf_trace::record_op(
            "codeindex_build_candidates",
            None,
            built.total_symbols() as u64,
            build_ms,
        );
        super::index_log::log_derived_rebuild(
            &root,
            "candidate_index",
            started.elapsed(),
            serde_json::json!({ "symbols": built.total_symbols() }),
        );

        let mut guard = self.inner.lock().unwrap();
        guard.building_candidates = false;
        let result = if guard.root.as_ref() != Some(&root) || guard.graph_revision != revision {
            None
        } else if let Some(existing) = guard.candidate_index.clone() {
            Some(existing)
        } else {
            guard.candidate_index = Some(built.clone());
            guard.last_access_instant = Some(Instant::now());
            Some(built)
        };
        self.cv.notify_all();
        drop(guard);
        std::mem::forget(reset_guard);
        result
    }

    /// Last refresh statistics for `root` (cache hit / reparsed count), if available.
    pub fn last_stats(&self, root: &Path) -> Option<RefreshStats> {
        let root = super::canonical(root);
        let guard = self.inner.lock().unwrap();
        if guard.root.as_ref() == Some(&root) {
            guard.last_stats.clone()
        } else {
            None
        }
    }

    /// Directory aggregate index for `root` (lazily built if missing).
    /// Returns `None` if no graph is loaded for `root`.
    pub fn get_dirindex(&self, root: &Path) -> Option<Arc<super::retrieval::DirIndex>> {
        let root = super::canonical(root);
        let mut guard = self.inner.lock().unwrap();
        if guard.root.as_ref() == Some(&root) {
            if guard.dirindex.is_some() {
                guard.last_access_instant = Some(Instant::now());
            }
            guard.dirindex.clone()
        } else {
            None
        }
    }

    /// Corpus statistics for BM25 (`IdfStats`) for `root`. Lazily loads from
    /// SQLite meta; if missing/stale it builds from the graph once and caches
    /// in memory so every subsequent query (any session sharing this
    /// `CodeIndex`) reuses it instead of re-scanning all symbols.
    ///
    /// Must NOT be called from inside a global `rayon` worker thread because
    /// concurrent callers wait on `self.cv` while the builder runs `par_*` work
    /// on the global `rayon` pool.
    pub fn get_idf_stats(&self, root: &Path) -> Option<Arc<super::retrieval::IdfStats>> {
        let root = super::canonical(root);
        let (g, revision) = {
            let mut guard = self.inner.lock().unwrap();
            loop {
                if guard.root.as_ref() != Some(&root) {
                    return None;
                }
                if let Some(stats) = guard.idf_stats.clone() {
                    guard.last_access_instant = Some(Instant::now());
                    return Some(stats);
                }
                if guard.building || guard.building_idf {
                    guard = self.cv.wait(guard).unwrap();
                    continue;
                }
                let Some(g) = guard.graph.clone() else {
                    return None;
                };
                guard.building_idf = true;
                break (g, guard.graph_revision);
            }
        };

        struct ResetBuildingIdf<'a>(&'a CodeIndex);
        impl Drop for ResetBuildingIdf<'_> {
            fn drop(&mut self) {
                let mut guard = match self.0.inner.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                if guard.building_idf {
                    guard.building_idf = false;
                    self.0.cv.notify_all();
                }
            }
        }
        let reset_guard = ResetBuildingIdf(self);

        // 释放互斥锁后再执行 SQLite 读取与并行构建，避免阻塞同工作区并行读取并保证单飞不重复建多份。
        crate::session::perf_trace::record_phase_mem("ci_idf_start");
        let built_stats = Arc::new(match load_idf_stats_sqlite(&root) {
            Some(loaded) if loaded.total_symbols as usize == g.node_count() => loaded,
            _ => {
                let t_idf = Instant::now();
                let built = super::retrieval::IdfStats::build(&g);
                persist_derived_sidecars(&root, None, Some(&built));
                super::index_log::log_derived_rebuild(
                    &root,
                    "idf_stats",
                    t_idf.elapsed(),
                    serde_json::json!({ "symbols": g.node_count() }),
                );
                built
            }
        });
        crate::session::perf_trace::record_phase_mem("ci_idf_done");

        let mut guard = self.inner.lock().unwrap();
        guard.building_idf = false;
        let result = if guard.root.as_ref() != Some(&root) || guard.graph_revision != revision {
            Some(built_stats)
        } else if let Some(existing) = guard.idf_stats.clone() {
            Some(existing)
        } else {
            guard.idf_stats = Some(built_stats.clone());
            guard.last_access_instant = Some(Instant::now());
            Some(built_stats)
        };
        self.cv.notify_all();
        drop(guard);
        std::mem::forget(reset_guard);
        result
    }

    /// Per-symbol concept vectors for `root`, lazily built once and cached in
    /// memory. Every query / session sharing this `CodeIndex` reuses them
    /// instead of re-projecting every symbol (34万级) on every query.
    /// Returns `None` if no graph is loaded for `root`.
    pub fn get_concept_vectors(
        &self,
        root: &Path,
    ) -> Option<Arc<std::collections::HashMap<SymbolId, Vec<f32>>>> {
        let root = super::canonical(root);
        let mut guard = self.inner.lock().unwrap();
        if guard.root.as_ref() != Some(&root) {
            return None;
        }
        if let Some(vectors) = guard.concept_vectors.clone() {
            guard.last_access_instant = Some(Instant::now());
            return Some(vectors);
        }
        let Some(g) = guard.graph.clone() else {
            return None;
        };
        let t_cv = Instant::now();
        let mut map = std::collections::HashMap::with_capacity(g.nodes.len());
        for node in g.nodes.values() {
            map.insert(
                node.id,
                super::retrieval::concept_projection(&node.name, &HashSet::new()),
            );
        }
        map.shrink_to_fit();
        let n = map.len();
        let vectors = Arc::new(map);
        guard.concept_vectors = Some(vectors.clone());
        guard.last_access_instant = Some(Instant::now());
        super::index_log::log_derived_rebuild(
            &root,
            "concept_vectors",
            t_cv.elapsed(),
            serde_json::json!({ "symbols": n }),
        );
        Some(vectors)
    }

    /// Ensure the index matches `root` on disk. Unchanged files keep their units;
    /// only dirty/new files are re-parsed, then the graph is recomposed if needed.
    ///
    /// Cold start path: if memory is empty, load
    /// [`.jeikcode/codegraph/index.v1.db`](super::index_db::DISK_CACHE_REL_DB)
    /// written by `jeikcode init`.
    pub fn get_with_progress(&self, root: &Path, on_progress: &dyn Fn(&str)) -> Arc<CodeGraph> {
        self.reconcile_workspace(root, None, on_progress, ReparseBudget::Query)
    }

    /// Reconcile workspace state with disk.
    ///
    /// Hot path after an agent edit: trust the in-memory patch (`fast_patch_pending`)
    /// and return immediately — no `WalkBuilder`, no graph recompose, no sidecar
    /// rebuild. Warm path: re-stat only already-known files (optionally only
    /// under `focus`). Cold path: load SQLite; full walk only when no db exists.
    ///
    /// `budget` is [`ReparseBudget::Query`] for tool calls (128-file cap) and
    /// [`ReparseBudget::Unlimited`] for explicit `jeikcode init` / `--force`.
    pub(crate) fn reconcile_workspace(
        &self,
        root: &Path,
        focus: Option<&Path>,
        on_progress: &dyn Fn(&str),
        budget: ReparseBudget,
    ) -> Arc<CodeGraph> {
        let root = super::canonical(root);
        let focus_canon = focus.map(super::canonical);
        let focus = focus_canon.as_deref();
        let started = Instant::now();
        let mut diag = ReconcileDiagnostics::default();

        let t_ignore = Instant::now();
        let ignore_policy = IgnorePolicy::load_deep(&root);
        diag.ignore_load_ms = duration_ms_u64(t_ignore.elapsed());

        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        loop {
            let same_root = guard.root.as_ref() == Some(&root);

            // 1. Agent just patched this file — serve memory, do not walk.
            if same_root && guard.graph.is_some() && guard.fast_patch_pending {
                guard.fast_patch_pending = false;
                let kept_hint = guard.units.len().saturating_sub(1);
                let elapsed = started.elapsed();
                diag.total_ms = duration_ms_u64(elapsed);
                if let Some(stats) = guard.last_stats.as_mut() {
                    stats.diagnostics = Some(diag.clone());
                } else {
                    guard.last_stats = Some(RefreshStats {
                        reparsed: 1,
                        removed: 0,
                        kept: kept_hint,
                        cache_hit: false,
                        diagnostics: Some(diag.clone()),
                        ..Default::default()
                    });
                }
                let g = guard.graph.clone().unwrap();
                guard.last_access_instant = Some(Instant::now());
                drop(guard);
                diag.maybe_log_slow_hit(&root, "fast_patch_slow", kept_hint, elapsed);
                return g;
            }

            // 2. Warm memory: re-stat known files only (no ignore-walk of the tree).
            if same_root && guard.graph.is_some() && !guard.units.is_empty() {
                if guard.building {
                    on_progress(
                        "Code graph: waiting for in-flight workspace index (shared with other tools)...",
                    );
                    let t_wait = Instant::now();
                    guard = self.cv.wait(guard).unwrap();
                    diag.wait_building_ms += duration_ms_u64(t_wait.elapsed());
                    continue;
                }
                // Cooldown + singleflight for full-workspace warm restats:
                // 6 concurrent `code_explore(path=".")` calls pass `Some(root)`, not `None`,
                // so treat both `None` and `Some(root)` as full-workspace scope.
                // Internal `edit`/`write` calls bump `restat_epoch` and clear
                // `last_full_restat_ok` immediately, so a 15s TTL keeps back-to-back
                // unchanged queries under a few ms while still catching external edits soon.
                let is_full_scope = focus.is_none_or(|f| f == root.as_path());
                const WARM_FULL_RESTAT_TTL: Duration = Duration::from_secs(15);
                struct ResetRestatingFull<'a>(&'a CodeIndex);
                impl Drop for ResetRestatingFull<'_> {
                    fn drop(&mut self) {
                        let mut guard = match self.0.inner.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        if guard.restating_full {
                            guard.restating_full = false;
                            self.0.cv.notify_all();
                        }
                    }
                }
                let restat_epoch_start =
                    self.restat_epoch.load(std::sync::atomic::Ordering::Acquire);
                let restat_guard = if is_full_scope {
                    if guard
                        .last_full_restat_ok
                        .is_some_and(|t| t.elapsed() < WARM_FULL_RESTAT_TTL)
                    {
                        guard.last_access_instant = Some(Instant::now());
                        let g = guard.graph.clone().unwrap();
                        drop(guard);
                        return g;
                    }
                    if guard.restating_full {
                        let t_wait = Instant::now();
                        guard = self.cv.wait(guard).unwrap();
                        diag.wait_building_ms += duration_ms_u64(t_wait.elapsed());
                        continue;
                    }
                    guard.restating_full = true;
                    Some(ResetRestatingFull(self))
                } else {
                    None
                };
                let snapshot: Vec<(PathBuf, u128, u64)> = guard
                    .units
                    .iter()
                    .map(|(p, u)| (p.clone(), u.mtime_ns, u.len))
                    .collect();
                let warm_graph = guard.graph.clone().unwrap();
                let kept_hint = guard.units.len();
                drop(guard);

                let t_restat = Instant::now();
                let check_entry = |(path, mtime_ns, len): &(PathBuf, u128, u64)| {
                    if !path_in_focus(path, focus) {
                        return (0usize, 0usize);
                    }
                    match std::fs::metadata(path) {
                        _ if ignore_policy.is_ignored_for_graph(path) => (0, 1),
                        Ok(md) => {
                            let disk_mtime = md
                                .modified()
                                .ok()
                                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                                .map(|d| d.as_nanos())
                                .unwrap_or(0);
                            if disk_mtime != *mtime_ns || md.len() != *len {
                                (1usize, 0usize)
                            } else {
                                (0, 0)
                            }
                        }
                        Err(_) => (0, 1),
                    }
                };
                let (dirty, missing) = if focus.is_some() {
                    // Run scoped restats inline so they never stall behind global rayon builds.
                    snapshot
                        .iter()
                        .map(check_entry)
                        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
                } else {
                    snapshot
                        .par_iter()
                        .map(check_entry)
                        .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
                };
                diag.restat_ms = duration_ms_u64(t_restat.elapsed());

                if dirty == 0 && missing == 0 {
                    // Known files are clean. Still look for *created* files
                    // (any source: editor, copy, pull, …) without a full tree walk.
                    let known_only: HashMap<PathBuf, FileUnit> = snapshot
                        .iter()
                        .map(|(p, m, l)| {
                            (
                                p.clone(),
                                FileUnit {
                                    mtime_ns: *m,
                                    len: *l,
                                    nodes: Vec::new(),
                                    calls: Vec::new(),
                                    parse_failed: false,
                                },
                            )
                        })
                        .collect();
                    let (newcomers, ds) =
                        discover_new_files_timed(&root, &known_only, focus, &ignore_policy, budget);
                    diag.apply_discover(&ds);
                    if newcomers.is_empty() {
                        let mut guard = match self.inner.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        if guard.root.as_ref() == Some(&root) && guard.graph.is_some() {
                            if guard.fast_patch_pending {
                                guard.fast_patch_pending = false;
                                if is_full_scope {
                                    if self.restat_epoch.load(std::sync::atomic::Ordering::Acquire)
                                        == restat_epoch_start
                                    {
                                        guard.last_full_restat_ok = Some(Instant::now());
                                    }
                                    guard.restating_full = false;
                                    self.cv.notify_all();
                                    std::mem::forget(restat_guard);
                                }
                                let elapsed = started.elapsed();
                                diag.total_ms = duration_ms_u64(elapsed);
                                if let Some(stats) = guard.last_stats.as_mut() {
                                    stats.diagnostics = Some(diag.clone());
                                }
                                let g = guard.graph.clone().unwrap();
                                guard.last_access_instant = Some(Instant::now());
                                drop(guard);
                                diag.maybe_log_slow_hit(
                                    &root,
                                    "fast_patch_slow",
                                    kept_hint,
                                    elapsed,
                                );
                                return g;
                            }
                            if guard.dirindex.is_none() {
                                let t_di = Instant::now();
                                let di = Arc::new(super::retrieval::DirIndex::build(&warm_graph));
                                persist_derived_sidecars(&root, Some(di.as_ref()), None);
                                diag.dirindex_ms = duration_ms_u64(t_di.elapsed());
                                guard.dirindex = Some(di);
                            }
                            let elapsed = started.elapsed();
                            diag.total_ms = duration_ms_u64(elapsed);
                            guard.last_stats = Some(RefreshStats {
                                reparsed: 0,
                                removed: 0,
                                kept: kept_hint,
                                cache_hit: true,
                                diagnostics: Some(diag.clone()),
                                ..Default::default()
                            });
                            guard.last_update_instant = Some(Instant::now());
                            guard.last_access_instant = Some(Instant::now());
                            if is_full_scope {
                                if self.restat_epoch.load(std::sync::atomic::Ordering::Acquire)
                                    == restat_epoch_start
                                {
                                    guard.last_full_restat_ok = Some(Instant::now());
                                }
                                guard.restating_full = false;
                                self.cv.notify_all();
                                std::mem::forget(restat_guard);
                            }
                            let g = guard.graph.clone().unwrap_or(warm_graph);
                            drop(guard);
                            diag.maybe_log_slow_hit(&root, "hit_slow", kept_hint, elapsed);
                            return g;
                        }
                        drop(guard);
                        drop(restat_guard);
                    } else {
                        drop(restat_guard);
                        return self.reconcile_known_files_with_diag(
                            &root,
                            focus,
                            on_progress,
                            budget,
                            started,
                            diag,
                        );
                    }
                } else {
                    drop(restat_guard);
                    return self.reconcile_known_files_with_diag(
                        &root,
                        focus,
                        on_progress,
                        budget,
                        started,
                        diag,
                    );
                }

                // Re-lock and continue into the cold path if the warm graph vanished.
                guard = match self.inner.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                continue;
            }

            if guard.building {
                on_progress(
                    "Code graph: waiting for in-flight workspace index (shared with other tools)...",
                );
                let t_wait = Instant::now();
                guard = self.cv.wait(guard).unwrap();
                diag.wait_building_ms += duration_ms_u64(t_wait.elapsed());
                continue;
            }
            guard.building = true;
            let mut units = if same_root {
                std::mem::take(&mut guard.units)
            } else {
                guard.units.clear();
                HashMap::new()
            };
            let prev_graph = if same_root { guard.graph.clone() } else { None };
            drop(guard);

            // Cold start: load SQLite FIRST. A full WalkBuilder over a 1万+ file
            // workspace is 80s+ on Windows and is what made every process restart
            // look like a guaranteed rebuild even when the db already existed.
            let mut prev_graph = prev_graph;
            if units.is_empty() {
                // Serialize cold disk loads across pool slots without holding `self.inner`.
                let _cold_gate = COLD_BUILD_GATE.lock().unwrap_or_else(|e| e.into_inner());
                let (disk_opt, disk_timings) = load_disk_cache_timed(&root);
                diag.disk_open_ms = disk_timings.open_ms;
                diag.disk_units_ms = disk_timings.units_ms;
                diag.disk_graph_ms = disk_timings.graph_ms;
                diag.disk_walk_fp_ms = disk_timings.walk_fp_ms;

                if let Some(disk) = disk_opt {
                    let disk_fp = disk.walk_fp;
                    let headers_only = disk.headers_only;
                    let mut loaded = disk.units;
                    let mut disk_graph = disk.graph;
                    let purged_ext =
                        strip_out_of_root_units(&root, &mut loaded, Some(&mut disk_graph));
                    if !purged_ext.is_empty() {
                        persist_units_incremental(&root, &[], &purged_ext);
                        disk_graph.shrink_to_fit();
                        crate::session::perf_trace::record_phase_mem("ci_graph_shrink");
                    }
                    crate::session::perf_trace::record_op(
                        "codeindex_load_disk",
                        None,
                        loaded.len() as u64,
                        (disk_timings.open_ms + disk_timings.units_ms + disk_timings.graph_ms)
                            as f64,
                    );

                    let t_heal = Instant::now();
                    if !headers_only {
                        heal_empty_code_units(&mut loaded);
                    }
                    diag.disk_heal_ms = duration_ms_u64(t_heal.elapsed());

                    let t_cover = Instant::now();
                    let disk_graph_ok = headers_only
                        || (disk_graph.node_count() > 0
                            && graph_covers_units(&loaded, &disk_graph));
                    diag.disk_cover_check_ms = duration_ms_u64(t_cover.elapsed());

                    if !loaded.is_empty() {
                        let n_files = loaded.len();
                        let t_restat = Instant::now();
                        let (mut walked_known, missing) =
                            restat_known_units(&loaded, focus, Some(&ignore_policy));
                        diag.restat_ms = duration_ms_u64(t_restat.elapsed());

                        let focused_dirty = walked_known
                            .iter()
                            .filter(|w| {
                                path_in_focus(&w.path, focus)
                                    && loaded.get(&w.path).map_or(true, |u| {
                                        u.mtime_ns != w.mtime_ns || u.len != w.len
                                    })
                            })
                            .count()
                            + missing.iter().filter(|p| path_in_focus(p, focus)).count();
                        let (newcomers, ds) =
                            discover_new_files_timed(&root, &loaded, focus, &ignore_policy, budget);
                        diag.apply_discover(&ds);

                        let g = if disk_graph_ok {
                            on_progress(&format!(
                                "Code graph: loaded SQLite snapshot ({n_files} files, {} symbols) — skipped tree walk.",
                                disk_graph.node_count()
                            ));
                            if !purged_ext.is_empty() {
                                if let Ok(db) = super::index_db::IndexDb::open_shared(&root) {
                                    let _ = db.save_graph_only(disk_fp, &disk_graph);
                                }
                            }
                            // Graph already holds the symbols. Drop node/call
                            // payloads so a 15k-file restart is not 2× RSS.
                            if !headers_only {
                                for u in loaded.values_mut() {
                                    u.nodes.clear();
                                    u.nodes.shrink_to_fit();
                                    u.calls.clear();
                                    u.calls.shrink_to_fit();
                                }
                            }
                            crate::session::perf_trace::record_phase_mem("ci_units_clear");
                            Arc::new(disk_graph)
                        } else {
                            on_progress(&format!(
                                "Code graph: composing {n_files} units from SQLite (one-time, no tree walk)...",
                            ));
                            let t_dc = Instant::now();
                            let composed = Arc::new(compose_graph(&root, &mut loaded, on_progress));
                            diag.disk_compose_ms = duration_ms_u64(t_dc.elapsed());

                            let t_ds = Instant::now();
                            if let Ok(db) = super::index_db::IndexDb::open_shared(&root) {
                                let _ = db.save_graph_only(disk_fp, composed.as_ref());
                            }
                            diag.disk_save_snapshot_ms = duration_ms_u64(t_ds.elapsed());
                            composed
                        };
                        if newcomers.is_empty() && focused_dirty == 0 {
                            let elapsed = started.elapsed();
                            diag.total_ms = duration_ms_u64(elapsed);
                            let mut guard = match self.inner.lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            guard.root = Some(root.clone());
                            guard.walk_fp = disk_fp;
                            guard.units = loaded;
                            guard.graph = Some(g.clone());
                            guard.fast_patch_pending = false;
                            guard.last_access_instant = Some(Instant::now());
                            guard.last_stats = Some(RefreshStats {
                                reparsed: 0,
                                removed: 0,
                                kept: n_files,
                                cache_hit: true,
                                diagnostics: Some(diag.clone()),
                                ..Default::default()
                            });
                            guard.building = false;
                            self.cv.notify_all();
                            drop(guard);
                            crate::session::perf_trace::record_phase_mem("ci_cold_done");
                            diag.maybe_log_slow_hit(&root, "hit_cold_slow", n_files, elapsed);
                            return g;
                        }
                        on_progress(&format!(
                            "Code graph: incremental after SQLite load ({} dirty, {} new).",
                            focused_dirty,
                            newcomers.len()
                        ));
                        walked_known.extend(newcomers);
                        let mut units = loaded;
                        for p in &missing {
                            units.remove(p);
                        }
                        let mut sync = sync_units(
                            &mut units,
                            &walked_known,
                            on_progress,
                            budget,
                            focus,
                            &root,
                        );
                        let changed_set: HashSet<&PathBuf> = sync.changed_paths.iter().collect();
                        let truly_deleted: Vec<PathBuf> = missing
                            .into_iter()
                            .filter(|p| !changed_set.contains(p))
                            .collect();
                        sync.removed += truly_deleted.len();
                        sync.deleted_paths.extend(truly_deleted);
                        return self.finish_reconcile(
                            &root,
                            disk_fp,
                            units,
                            Some(g),
                            sync,
                            walked_known.len(),
                            on_progress,
                            started,
                            diag,
                        );
                    }
                    prev_graph = if disk_graph_ok && !loaded.is_empty() {
                        Some(Arc::new(disk_graph))
                    } else {
                        None
                    };
                    units = loaded;
                }
            }

            // No on-disk index at all. Query/prewarm must not walk the tree
            // (home/`/` would be hundreds of GB). Only explicit `jeikcode init`
            // (`ReparseBudget::Unlimited`) creates a first index.
            if !matches!(budget, ReparseBudget::Unlimited) {
                on_progress(
                    "Code graph: no index — skipped auto-build. Use read; \
                     leave `jeikcode init` to the user.",
                );
                let mut guard = match self.inner.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                guard.building = false;
                self.cv.notify_all();
                return Arc::new(CodeGraph::new());
            }

            on_progress("Code graph: no SQLite index, walking workspace...");
            let files = collect_files_with_policy(&root, &ignore_policy);
            let fp = fingerprint(&files) ^ ignore_policy.fingerprint();

            let sync = sync_units(&mut units, &files, on_progress, budget, focus, &root);
            let g = self.finish_reconcile(
                &root,
                fp,
                units,
                prev_graph,
                sync,
                files.len(),
                on_progress,
                started,
                diag,
            );
            return g;
        }
    }

    /// Incremental reconcile against already-known unit paths (no tree walk).
    #[allow(dead_code)]
    fn reconcile_known_files(
        &self,
        root: &Path,
        focus: Option<&Path>,
        on_progress: &dyn Fn(&str),
        budget: ReparseBudget,
    ) -> Arc<CodeGraph> {
        self.reconcile_known_files_with_diag(
            root,
            focus,
            on_progress,
            budget,
            Instant::now(),
            ReconcileDiagnostics::default(),
        )
    }

    fn reconcile_known_files_with_diag(
        &self,
        root: &Path,
        focus: Option<&Path>,
        on_progress: &dyn Fn(&str),
        budget: ReparseBudget,
        started: Instant,
        mut diag: ReconcileDiagnostics,
    ) -> Arc<CodeGraph> {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if guard.building {
            let t_wait = Instant::now();
            guard = self.cv.wait(guard).unwrap();
            diag.wait_building_ms += duration_ms_u64(t_wait.elapsed());
            if guard.root.as_deref() == Some(root) {
                if let Some(g) = guard.graph.clone() {
                    let elapsed = started.elapsed();
                    diag.total_ms = duration_ms_u64(elapsed);
                    let kept_hint = guard.units.len();
                    if let Some(stats) = guard.last_stats.as_mut() {
                        stats.diagnostics = Some(diag.clone());
                    }
                    guard.last_access_instant = Some(Instant::now());
                    drop(guard);
                    diag.maybe_log_slow_hit(root, "wait_hit_slow", kept_hint, elapsed);
                    return g;
                }
            }
        }
        if guard.root.as_deref() != Some(root) {
            guard.building = false;
            self.cv.notify_all();
            drop(guard);
            return self.reconcile_workspace(root, focus, on_progress, budget);
        }
        guard.building = true;
        let mut units = std::mem::take(&mut guard.units);
        let prev_graph = guard.graph.clone();
        drop(guard);

        rekey_units(&mut units);
        let purged_ext = strip_out_of_root_units(root, &mut units, None);
        let t_ign = Instant::now();
        let ignore_policy = IgnorePolicy::load_deep(root);
        if diag.ignore_load_ms == 0 {
            diag.ignore_load_ms = duration_ms_u64(t_ign.elapsed());
        }

        let t_restat = Instant::now();
        let (mut walked, missing) = restat_known_units(&units, focus, Some(&ignore_policy));
        diag.restat_ms = duration_ms_u64(t_restat.elapsed());

        for p in &missing {
            units.remove(p);
        }
        let (newcomers, ds) = discover_new_files_timed(root, &units, focus, &ignore_policy, budget);
        diag.apply_discover(&ds);
        if !newcomers.is_empty() {
            on_progress(&format!(
                "Code graph: discovered {} new sibling file(s).",
                newcomers.len()
            ));
            walked.extend(newcomers);
        }
        let mut sync = sync_units(&mut units, &walked, on_progress, budget, focus, root);
        let changed_set: HashSet<&PathBuf> = sync.changed_paths.iter().collect();
        let truly_deleted: Vec<PathBuf> = missing
            .into_iter()
            .chain(purged_ext)
            .filter(|p| !changed_set.contains(p))
            .collect();
        sync.removed += truly_deleted.len();
        sync.deleted_paths.extend(truly_deleted);
        if sync.reparsed == 0 && sync.removed == 0 {
            sync.changed_paths.clear();
        }
        let fp = fingerprint(&walked) ^ ignore_policy.fingerprint();
        self.finish_reconcile(
            root,
            fp,
            units,
            prev_graph,
            sync,
            walked.len(),
            on_progress,
            started,
            diag,
        )
    }

    fn finish_reconcile(
        &self,
        root: &Path,
        fp: u64,
        mut units: HashMap<PathBuf, FileUnit>,
        prev_graph: Option<Arc<CodeGraph>>,
        sync: UnitSync,
        walked_len: usize,
        on_progress: &dyn Fn(&str),
        started: Instant,
        mut diag: ReconcileDiagnostics,
    ) -> Arc<CodeGraph> {
        let UnitSync {
            reparsed,
            removed,
            kept,
            changed_paths,
            deleted_paths,
            units_flushed,
            sync_timings,
        } = sync;
        diag.apply_sync(&sync_timings);

        // If we already have a live graph, NEVER recompose all call edges.
        // Reparsing 2223 files used to still rebuild 38万 symbols — that is why
        // a "partial" increment cost the same as a full index.
        let can_patch = prev_graph.is_some() && (reparsed > 0 || removed > 0);
        let need_compose = prev_graph.is_none();
        let cache_hit = reparsed == 0 && removed == 0 && prev_graph.is_some();

        // Persist FULL units BEFORE compose moves nodes out of them. Streaming
        // parse already flushed large dirty sets; this covers the small-set
        // path and any leftover deletes.
        let mut save_dur = Duration::ZERO;
        let t_save_units = Instant::now();
        if (reparsed > 0 || removed > 0) && !units_flushed {
            let t_save = Instant::now();
            if kept == 0 {
                persist_units_chunked(root, &units, &deleted_paths);
            } else {
                persist_paths(root, &units, &changed_paths, &deleted_paths);
            }
            save_dur += t_save.elapsed();
        } else if (reparsed > 0 || removed > 0) && units_flushed && !deleted_paths.is_empty() {
            persist_paths(root, &units, &[], &deleted_paths);
        }
        diag.save_units_ms = duration_ms_u64(t_save_units.elapsed());

        let t_compose = Instant::now();
        let mut compose_dur = Duration::ZERO;
        let g = if can_patch {
            on_progress(&format!(
                "Code graph: incremental patch - reparsed {reparsed}, removed {removed}, kept {kept}."
            ));
            let t_clone = Instant::now();
            let mut g = prev_graph.expect("can_patch => graph").as_ref().clone();
            diag.graph_clone_ms = duration_ms_u64(t_clone.elapsed());

            let t_patch = Instant::now();
            let mut patch_remove_dur = Duration::ZERO;
            let mut patch_add_dur = Duration::ZERO;
            let mut patch_resolve_dur = Duration::ZERO;
            let mut patch_calls_total = 0usize;
            let mut patch_edges_total = 0usize;
            let mut slow_patches: Vec<SlowPatchStat> = Vec::new();

            for p in &deleted_paths {
                let tr = Instant::now();
                g.remove_file(p);
                patch_remove_dur += tr.elapsed();
            }
            if changed_paths.len() <= 1 {
                for path in &changed_paths {
                    if let Some(unit) = units.get(path) {
                        let m = patch_graph_with_unit_timed(&mut g, path, unit, root);
                        patch_remove_dur += m.remove;
                        patch_add_dur += m.add;
                        patch_resolve_dur += m.resolve;
                        patch_calls_total += m.calls;
                        patch_edges_total += m.edges_added;
                        slow_patches.push(SlowPatchStat {
                            path: path.clone(),
                            nodes: m.nodes,
                            calls: m.calls,
                            edges_added: m.edges_added,
                            remove_ms: duration_ms_u64(m.remove),
                            add_ms: duration_ms_u64(m.add),
                            resolve_ms: duration_ms_u64(m.resolve),
                            total_ms: duration_ms_u64(m.total),
                        });
                        slow_patches.sort_by(|a, b| b.total_ms.cmp(&a.total_ms));
                        slow_patches.truncate(5);
                    }
                }
            } else {
                // 批量增量修改先完成删改节点入图，再用 Rayon 并行解析跨文件调用边，速度提升数倍。
                let mut per_file_prep: Vec<(PathBuf, usize, usize, Duration, Duration)> =
                    Vec::with_capacity(changed_paths.len());
                for path in &changed_paths {
                    if let Some(unit) = units.get(path) {
                        let norm_path = normalize_index_path(path);
                        let t_rem = Instant::now();
                        g.remove_file(&norm_path);
                        let rem_dur = t_rem.elapsed();
                        patch_remove_dur += rem_dur;

                        let t_add = Instant::now();
                        for n in &unit.nodes {
                            g.add_symbol(n.clone());
                        }
                        g.file_mtimes
                            .insert(norm_path, (unit.mtime_ns / 1_000_000_000) as u64);
                        let add_dur = t_add.elapsed();
                        patch_add_dur += add_dur;

                        per_file_prep.push((
                            path.clone(),
                            unit.nodes.len(),
                            unit.calls.len(),
                            rem_dur,
                            add_dur,
                        ));
                    }
                }

                let t_resolve_all = Instant::now();
                let resolved_batches: Vec<(
                    PathBuf,
                    usize,
                    usize,
                    Duration,
                    Duration,
                    Duration,
                    Vec<(SymbolId, Edge)>,
                )> = per_file_prep
                    .into_par_iter()
                    .filter_map(|(path, nodes_len, calls_len, rem_dur, add_dur)| {
                        let unit = units.get(&path)?;
                        let norm_path = normalize_index_path(&path);
                        let t_res = Instant::now();
                        let ctx = ResolveContext::new(&norm_path, root);
                        let mut edges = Vec::with_capacity(unit.calls.len());
                        for rc in &unit.calls {
                            let caller =
                                CodeGraph::make_id(&norm_path, &rc.caller_name, rc.caller_line);
                            if g.node(caller).is_none() {
                                continue;
                            }
                            if let Some(callee) = resolve_callee_with_ctx(&g, &rc.callee_name, &ctx)
                            {
                                edges.push((
                                    caller,
                                    Edge {
                                        to: callee,
                                        kind: EdgeKind::Calls,
                                        line: rc.line,
                                    },
                                ));
                            }
                        }
                        Some((
                            path,
                            nodes_len,
                            calls_len,
                            rem_dur,
                            add_dur,
                            t_res.elapsed(),
                            edges,
                        ))
                    })
                    .collect();

                for (path, nodes_len, calls_len, rem_dur, add_dur, res_dur, edges) in
                    resolved_batches
                {
                    let edges_len = edges.len();
                    patch_calls_total += calls_len;
                    patch_edges_total += edges_len;
                    for (caller, edge) in edges {
                        g.add_edge(caller, edge);
                    }
                    let total_dur = rem_dur + add_dur + res_dur;
                    slow_patches.push(SlowPatchStat {
                        path,
                        nodes: nodes_len,
                        calls: calls_len,
                        edges_added: edges_len,
                        remove_ms: duration_ms_u64(rem_dur),
                        add_ms: duration_ms_u64(add_dur),
                        resolve_ms: duration_ms_u64(res_dur),
                        total_ms: duration_ms_u64(total_dur),
                    });
                }
                patch_resolve_dur = t_resolve_all.elapsed();
                slow_patches.sort_by(|a, b| b.total_ms.cmp(&a.total_ms));
                slow_patches.truncate(5);
            }
            diag.graph_patch_ms = duration_ms_u64(t_patch.elapsed());
            diag.graph_patch_remove_ms = duration_ms_u64(patch_remove_dur);
            diag.graph_patch_add_ms = duration_ms_u64(patch_add_dur);
            diag.graph_patch_resolve_ms = duration_ms_u64(patch_resolve_dur);
            diag.graph_patch_calls = patch_calls_total;
            diag.graph_patch_edges = patch_edges_total;
            diag.slow_patch_files = slow_patches
                .into_iter()
                .filter(|s| s.total_ms > 0)
                .map(|s| {
                    serde_json::json!({
                        "file": path_for_display(&s.path),
                        "nodes": s.nodes,
                        "calls": s.calls,
                        "edges": s.edges_added,
                        "remove_ms": s.remove_ms,
                        "add_ms": s.add_ms,
                        "resolve_ms": s.resolve_ms,
                        "total_ms": s.total_ms,
                    })
                })
                .collect();

            compose_dur = t_compose.elapsed();
            Arc::new(g)
        } else if need_compose {
            if kept == 0 && reparsed > 0 {
                if reparsed >= walked_len {
                    on_progress(&format!(
                        "Code graph: full index of {walked_len} files (first build or workspace switch)..."
                    ));
                } else {
                    on_progress(&format!(
                        "Code graph: partial first build — parsed {reparsed} of {walked_len} files \
                         (run `jeikcode init` to finish)."
                    ));
                }
            } else if reparsed > 0 || removed > 0 {
                on_progress(&format!(
                    "Code graph: unit update - reparsed {reparsed}, removed {removed}, kept {kept}."
                ));
            }
            let mut composed = compose_graph(root, &mut units, on_progress);
            composed.shrink_to_fit();
            let res = Arc::new(composed);
            compose_dur = t_compose.elapsed();
            diag.compose_ms = duration_ms_u64(compose_dur);
            res
        } else {
            prev_graph.expect("need_compose false => graph present")
        };

        // Units are already on disk. The graph blob is a cold-start shortcut
        // written only after a full compose — never on a 1-file incremental
        // patch (serializing the whole CodeGraph is the multi-second stall).
        let t_meta = Instant::now();
        if reparsed > 0 || removed > 0 {
            on_progress(&format!(
                "Code graph: ready ({} symbols, {} files; reparsed {}, removed {}, kept {}).",
                g.node_count(),
                units.len(),
                reparsed,
                removed,
                kept
            ));
            let t_save = Instant::now();
            if let Ok(db) = super::index_db::IndexDb::open_shared(root) {
                if need_compose {
                    let _ = db.save_graph_only(fp, g.as_ref());
                } else {
                    // 增量 patch 跳过整图序列化，必须显式标脏；下次冷加载/休眠唤醒时
                    // 会从最新 `file_units` 一次重合成 `graph_meta`，避免新解析符号静默丢失。
                    let _ = db.set_graph_dirty(true);
                }
                let _ = db.set_walk_fp(fp);
            }
            cleanup_legacy_sidecars(root);
            save_dur += t_save.elapsed();
            on_progress(&format!(
                "Code graph: saved {} in {:?}",
                path_for_display(&super::index_db::disk_cache_path_db(root)),
                save_dur
            ));
        } else if need_compose {
            if let Ok(db) = super::index_db::IndexDb::open_shared(root) {
                let t_save = Instant::now();
                let _ = db.save_graph_only(fp, g.as_ref());
                save_dur = t_save.elapsed();
                on_progress(&format!(
                    "Code graph: saved graph snapshot in {:?}",
                    save_dur
                ));
            }
        }
        diag.save_meta_ms = duration_ms_u64(t_meta.elapsed());

        let reparsed_files = changed_paths;
        // Time spent from `started` up to graph composition is the parse & scan phase
        let parse_dur = started.elapsed().saturating_sub(compose_dur);
        diag.total_ms = duration_ms_u64(started.elapsed());

        let stats = RefreshStats {
            reparsed,
            removed,
            kept,
            cache_hit,
            reparsed_files: reparsed_files.clone(),
            removed_files: deleted_paths.clone(),
            phases: IndexPhaseTimings {
                parse_ast: parse_dur,
                compose_graph: compose_dur,
                save_disk: save_dur,
            },
            diagnostics: Some(diag.clone()),
        };
        let kind = if cache_hit {
            "hit"
        } else if kept == 0 {
            "full"
        } else if can_patch {
            "incremental"
        } else {
            "compose"
        };
        super::index_log::log_index_refresh(
            root,
            cache_hit,
            kind,
            started.elapsed(),
            reparsed,
            removed,
            kept,
            &reparsed_files,
            &deleted_paths,
            serde_json::json!({
                "symbols": g.node_count(),
                "files": units.len(),
                "walked": walked_len,
                "derived_invalidated": need_compose && !can_patch,
                "diagnostics": diag.to_json(),
            }),
        );

        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        guard.root = Some(root.to_path_buf());
        guard.walk_fp = fp;
        guard.units = units;
        guard.graph = Some(g.clone());
        if reparsed > 0 || removed > 0 || need_compose {
            guard.graph_revision = guard.graph_revision.wrapping_add(1);
            // Small incremental patches keep the existing postings index and
            // fold reparsed symbols into `candidate_pending` (union'd at query
            // time; deleted IDs are skipped by `graph.nodes.values()`).
            const MAX_CANDIDATE_PATCH_FILES: usize = 64;
            const MAX_CANDIDATE_PENDING_SYMBOLS: usize = 2_000;
            let can_keep_candidates = can_patch
                && !need_compose
                && guard.candidate_index.is_some()
                && reparsed_files.len() <= MAX_CANDIDATE_PATCH_FILES;
            if can_keep_candidates {
                let mut added = 0usize;
                let mut overflow = false;
                for path in &reparsed_files {
                    if let Some(unit) = guard.units.get(path) {
                        added += unit.nodes.len();
                        if guard.candidate_pending.len() + added > MAX_CANDIDATE_PENDING_SYMBOLS {
                            overflow = true;
                            break;
                        }
                    }
                }
                if overflow {
                    guard.candidate_index = None;
                    guard.candidate_pending.clear();
                } else {
                    for path in &reparsed_files {
                        if let Some(unit) = guard.units.get(path) {
                            let ids: Vec<SymbolId> = unit.nodes.iter().map(|n| n.id).collect();
                            guard.candidate_pending.extend(ids);
                        }
                    }
                }
            } else {
                guard.candidate_index = None;
                guard.candidate_pending.clear();
            }
        }
        guard.fast_patch_pending = false;
        guard.last_full_restat_ok = None;
        if need_compose && !can_patch {
            let t_di = Instant::now();
            guard.dirindex = Some(Arc::new(super::retrieval::DirIndex::build(&g)));
            super::index_log::log_derived_rebuild(
                root,
                "dirindex",
                t_di.elapsed(),
                serde_json::json!({ "symbols": g.node_count() }),
            );
            guard.idf_stats = None;
            guard.concept_vectors = None;
        }
        guard.last_stats = Some(stats);
        guard.last_access_instant = Some(Instant::now());
        guard.building = false;
        self.cv.notify_all();
        crate::session::perf_trace::record_phase_mem("ci_reconcile_done");
        g
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_cross_file_call_edges() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("a.rs"),
            "fn helper() {}\nfn main() {\n    helper();\n}\n",
        )
        .unwrap();
        let g = build_graph(d.path());
        let main = g.find_by_name("main").into_iter().next().expect("main");
        let helper = g.find_by_name("helper").into_iter().next().expect("helper");
        // main → helper edge exists
        let callees = g.callees(main.id).expect("callees");
        assert!(
            callees.iter().any(|e| e.to == helper.id),
            "main should call helper"
        );
        // reverse: helper has main as caller
        assert!(g
            .callers(helper.id)
            .unwrap()
            .iter()
            .any(|e| e.to == main.id));
    }

    #[test]
    fn resolves_calls_across_files() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("util.rs"), "pub fn compute() -> i32 { 42 }\n").unwrap();
        std::fs::write(
            d.path().join("main.rs"),
            "fn run() {\n    let _ = compute();\n}\n",
        )
        .unwrap();
        let g = build_graph(d.path());
        let run = g.find_by_name("run").into_iter().next().expect("run");
        let compute = g
            .find_by_name("compute")
            .into_iter()
            .next()
            .expect("compute");
        assert!(
            g.callees(run.id)
                .unwrap()
                .iter()
                .any(|e| e.to == compute.id),
            "run → compute across files"
        );
    }

    #[test]
    fn sfc_vue_dual_parse_extracts_script_and_template() {
        let d = tempfile::tempdir().unwrap();
        let src = r#"<template>
  <div class="coupon-panel">
    <el-button @click="claimCoupon">领取优惠券</el-button>
    <el-dialog title="优惠券详情"></el-dialog>
  </div>
</template>

<script setup lang="ts">
import { ref } from 'vue'
const loading = ref(false)
function claimCoupon() {
  loading.value = true
}
</script>

<style scoped>
.coupon-panel { color: red; }
</style>
"#;
        std::fs::write(d.path().join("CouponPanel.vue"), src).unwrap();
        let g = build_graph(d.path());

        // Script block: function + variable symbols are indexed.
        let claim = g
            .find_by_name("claimCoupon")
            .into_iter()
            .next()
            .expect("claimCoupon must be extracted from <script>");
        assert_eq!(claim.kind, SymbolKind::Function);

        // Template block: element tags are indexed as UiElement symbols —
        // the exact "按钮/标题/UI 节点" recall the user asked for.
        let button = g
            .nodes
            .values()
            .find(|n| n.name.as_ref() == "el-button")
            .expect("el-button must be extracted from <template>");
        assert_eq!(button.kind, SymbolKind::UiElement);
        assert!(
            g.nodes.values().any(|n| n.name.as_ref() == "el-dialog"),
            "el-dialog must also be extracted"
        );
        // No double-count from re-parse: exactly one claimCoupon.
        assert_eq!(g.find_by_name("claimCoupon").len(), 1);
    }

    #[test]
    fn tsx_jsx_elements_are_extracted_as_uielements() {
        let d = tempfile::tempdir().unwrap();
        let src = r#"import { Button, Dialog } from 'ui'
export function CouponPanel() {
  return (
    <div className="coupon-panel">
      <el-button onClick={claimCoupon}>领取优惠券</el-button>
      <CouponDialog visible={show} />
      <span>优惠券标题</span>
    </div>
  )
}
"#;
        std::fs::write(d.path().join("CouponPanel.tsx"), src).unwrap();
        let g = build_graph(d.path());

        // Function still extracted normally.
        assert!(g.find_by_name("CouponPanel").len() >= 1, "CouponPanel fn");

        // JSX elements (pair + self-closing) extracted as UiElement.
        let names: Vec<String> = g
            .nodes
            .values()
            .filter(|n| n.kind == SymbolKind::UiElement)
            .map(|n| n.name.as_ref().to_string())
            .collect();
        assert!(
            names.contains(&"el-button".to_string()),
            "el-button: {names:?}"
        );
        assert!(
            names.contains(&"CouponDialog".to_string()),
            "CouponDialog: {names:?}"
        );
        assert!(names.contains(&"span".to_string()), "span: {names:?}");
    }

    #[test]
    fn css_scss_selectors_are_extracted_as_uielements() {
        let d = tempfile::tempdir().unwrap();
        let src = r#".coupon-panel {
  color: red;
}
.coupon-panel .btn, .coupon-btn:hover {
  padding: 4px;
}
#coupon-app { margin: 0; }
@keyframes fadeIn { from { opacity: 0; } }
@media (max-width: 600px) { .mobile-only { display: none; } }
"#;
        std::fs::write(d.path().join("coupon.scss"), src).unwrap();
        let g = build_graph(d.path());

        let names: Vec<String> = g
            .nodes
            .values()
            .filter(|n| n.kind == SymbolKind::UiElement)
            .map(|n| n.name.as_ref().to_string())
            .collect();
        assert!(
            names.contains(&"coupon-panel".to_string()),
            "class: {names:?}"
        );
        assert!(
            names.contains(&"btn".to_string()),
            "comma-split class: {names:?}"
        );
        assert!(
            names.contains(&"coupon-btn".to_string()),
            "pseudo-stripped: {names:?}"
        );
        assert!(names.contains(&"#coupon-app".to_string()), "id: {names:?}");
        assert!(
            names.contains(&"fadeIn".to_string()),
            "keyframes: {names:?}"
        );
        assert!(
            names.contains(&"mobile-only".to_string()),
            "media-nested: {names:?}"
        );
    }

    #[test]
    fn css_at_rule_after_multibyte_does_not_panic() {
        let d = tempfile::tempdir().unwrap();
        // Char index of `@` is 10; `·` occupies bytes 9..11. The old
        // `&line[i..]` panicked: "start byte index 10 is not a char boundary".
        // Also cover a non-keyframes at-rule after CJK so `@media` cannot
        // take the same slice path.
        let src = concat!(
            "123456789·@keyframes fadeIn { from { opacity: 0; } }\n",
            "/* 分隔 · */ @media (max-width: 600px) { .mobile-ok { display: none; } }\n",
            ".nav::before { content: \"·\"; } @keyframes spin { to { transform: rotate(360deg); } }\n",
        );
        std::fs::write(d.path().join("dot.css"), src).unwrap();
        let g = build_graph(d.path());
        let names: Vec<String> = g
            .nodes
            .values()
            .filter(|n| n.kind == SymbolKind::UiElement)
            .map(|n| n.name.as_ref().to_string())
            .collect();
        assert!(
            names.contains(&"fadeIn".to_string()),
            "keyframes after ·: {names:?}"
        );
        assert!(
            names.contains(&"spin".to_string()),
            "keyframes after content ·: {names:?}"
        );
        assert!(
            names.contains(&"mobile-ok".to_string()),
            "class inside @media after CJK: {names:?}"
        );
    }

    #[test]
    fn restart_loads_sqlite_without_rewalk_or_rewrite() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "pub fn hello() {}\n").unwrap();
        let report = init_workspace_index(d.path(), false, &|_| {}).expect("init");
        assert!(report.cache_path.exists());
        let db_path = crate::codeintel::index_db::disk_cache_path_db(d.path());
        let before = std::fs::metadata(&db_path).unwrap();
        let before_mtime = before.modified().unwrap();
        let before_len = before.len();

        // New process: must load the existing SQLite index, not rebuild it.
        let idx = CodeIndex::new();
        let g = idx.get(d.path());
        assert!(g.find_by_name("hello").into_iter().next().is_some());
        let stats = idx.last_stats(d.path()).unwrap();
        assert!(
            stats.cache_hit && stats.reparsed == 0,
            "restart must be a SQLite cache hit, not a rebuild: {stats:?}"
        );

        let after = std::fs::metadata(&db_path).unwrap();
        assert_eq!(
            after.len(),
            before_len,
            "restart must not rewrite the SQLite db"
        );
        assert_eq!(
            after.modified().unwrap(),
            before_mtime,
            "restart must not touch the SQLite db mtime"
        );
    }

    #[test]
    fn query_get_does_not_create_codegraph_when_missing() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "pub fn hello() {}\n").unwrap();
        let idx = CodeIndex::new();
        let g = idx.get(d.path());
        assert_eq!(
            g.node_count(),
            0,
            "query-time get() must not invent a first index"
        );
        assert!(
            !d.path().join(".jeikcode").join("codegraph").exists(),
            "missing codegraph must not be auto-created; user runs `jeikcode init`"
        );
        assert!(!has_nonempty_codegraph(d.path()));
        crate::codeintel::prewarm_code_index(d.path());
        assert!(
            !d.path().join(".jeikcode").exists(),
            "prewarm must be a no-op when codegraph is missing"
        );
    }

    #[test]
    fn query_get_incrementally_refreshes_existing_codegraph() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("old.rs"), "pub fn old_sym() {}\n").unwrap();
        init_workspace_index(d.path(), false, &|_| {}).expect("init");
        assert!(has_nonempty_codegraph(d.path()));

        std::fs::write(d.path().join("new.rs"), "pub fn brand_new() {}\n").unwrap();
        let idx = CodeIndex::new();
        let g = idx.get(d.path());
        assert!(!g.find_by_name("old_sym").is_empty());
        assert!(
            !g.find_by_name("brand_new").is_empty(),
            "existing non-empty codegraph must still ingest new files incrementally"
        );
    }

    #[test]
    fn graph_blob_must_cover_all_units() {
        let file = PathBuf::from("src/new.rs");
        let units = HashMap::from([(
            file.clone(),
            FileUnit {
                mtime_ns: 1,
                len: 1,
                nodes: Vec::new(),
                calls: Vec::new(),
                parse_failed: false,
            },
        )]);
        let mut graph = CodeGraph::new();
        assert!(!graph_covers_units(&units, &graph));
        graph.file_mtimes.insert(file, 0);
        assert!(graph_covers_units(&units, &graph));
    }

    #[test]
    fn legacy_empty_code_unit_is_healed_on_load() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("legacy.rs");
        std::fs::write(&file, "pub fn legacy_recovered() {}\n").unwrap();
        let md = std::fs::metadata(&file).unwrap();
        let unit = FileUnit {
            mtime_ns: md
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            len: md.len(),
            nodes: Vec::new(),
            calls: Vec::new(),
            parse_failed: false,
        };
        let mut units = HashMap::from([(file.clone(), unit)]);
        heal_empty_code_units(&mut units);
        assert!(units.get(&file).unwrap().parse_failed);
        assert!(
            restat_one(&file, units.get(&file).unwrap(), None, None).is_err(),
            "healed legacy tombstone must be retried"
        );
    }

    #[test]
    fn failed_parse_is_retried_instead_of_becoming_a_tombstone() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("main.rs"), "pub fn main() {}\n").unwrap();
        // Invalid UTF-8 makes parse_unit fail; it must not pin an empty unit.
        std::fs::write(d.path().join("recover.rs"), [0xff, 0xfe, 0x00]).unwrap();
        let idx = CodeIndex::new();
        let _ = idx.build(d.path());

        std::fs::write(d.path().join("recover.rs"), "pub fn recovered() {}\n").unwrap();
        let g = idx.get(d.path());
        assert!(
            g.find_by_name("recovered").into_iter().next().is_some(),
            "a failed parse must be retried after the file becomes valid"
        );
    }

    #[test]
    fn new_file_in_existing_focused_dir_is_discovered() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("src/a.rs"), "pub fn a() {}\n").unwrap();
        let idx = CodeIndex::new();
        let _ = idx.build(d.path());

        std::fs::write(d.path().join("src/b.rs"), "pub fn b_new() {}\n").unwrap();
        let g = idx.get_scoped(d.path(), Some(&d.path().join("src")));
        assert!(
            !g.find_by_name("b_new").is_empty(),
            "a new file in an already-indexed focused dir must be discovered"
        );
    }

    #[test]
    fn new_file_create_is_ingested_without_git() {
        // Create (not just modify/delete) must be incremental even with no VCS.
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("old.rs"), "pub fn old_sym() {}\n").unwrap();
        let idx = CodeIndex::new();
        let g1 = idx.build(d.path());
        assert!(!g1.find_by_name("old_sym").is_empty());
        assert!(g1.find_by_name("brand_new").is_empty());

        std::fs::create_dir_all(d.path().join("pkg")).unwrap();
        std::fs::write(d.path().join("pkg/new.rs"), "pub fn brand_new() {}\n").unwrap();
        std::fs::write(d.path().join("sibling.rs"), "pub fn sibling() {}\n").unwrap();

        let g2 = idx.get(d.path());
        assert!(
            !g2.find_by_name("brand_new").is_empty(),
            "new file in new subdir"
        );
        assert!(!g2.find_by_name("sibling").is_empty(), "new sibling file");
        assert!(!g2.find_by_name("old_sym").is_empty());
        let stats = idx.last_stats(d.path()).unwrap();
        assert!(
            stats.reparsed <= 3,
            "create must be incremental, not a full rebuild: {stats:?}"
        );
    }

    #[test]
    fn git_new_file_is_ingested_incrementally() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        assert!(std::process::Command::new("git")
            .args(["-C", &root.to_string_lossy(), "init"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false));
        let _ = std::process::Command::new("git")
            .args([
                "-C",
                &root.to_string_lossy(),
                "config",
                "user.email",
                "t@t.t",
            ])
            .status();
        let _ = std::process::Command::new("git")
            .args(["-C", &root.to_string_lossy(), "config", "user.name", "t"])
            .status();
        std::fs::write(root.join("old.rs"), "pub fn old_sym() {}\n").unwrap();
        let _ = std::process::Command::new("git")
            .args(["-C", &root.to_string_lossy(), "add", "old.rs"])
            .status();
        let _ = std::process::Command::new("git")
            .args([
                "-C",
                &root.to_string_lossy(),
                "commit",
                "-m",
                "init",
                "--no-gpg-sign",
            ])
            .status();

        let idx = CodeIndex::new();
        let g1 = idx.build(root);
        assert!(!g1.find_by_name("old_sym").is_empty());
        assert!(g1.find_by_name("new_sym").is_empty());

        std::fs::write(root.join("new.rs"), "pub fn new_sym() {}\n").unwrap();
        let g2 = idx.get(root);
        assert!(
            !g2.find_by_name("new_sym").is_empty(),
            "git-visible new file must be incrementally indexed"
        );
        assert!(!g2.find_by_name("old_sym").is_empty());
        let stats = idx.last_stats(root).unwrap();
        assert!(
            stats.reparsed <= 2,
            "must not rebuild the whole index for one new file: {stats:?}"
        );
    }

    #[test]
    fn sqlite_is_the_only_on_disk_store() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "pub fn alpha() {}\n").unwrap();
        let g = build_graph(d.path());
        assert!(!g.nodes.is_empty());

        let file = d.path().join("a.rs");
        let meta = std::fs::metadata(&file).unwrap();
        let mtime = meta
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let unit = FileUnit {
            mtime_ns: mtime,
            len: meta.len(),
            nodes: g.nodes.values().cloned().collect(),
            calls: vec![],
            parse_failed: false,
        };
        let units = HashMap::from([(file.clone(), unit.clone())]);
        let graph_dir = d.path().join(".jeikcode").join("codegraph");
        std::fs::create_dir_all(&graph_dir).unwrap();
        let leftover_json = graph_dir.join("units.v3.json");
        let leftover_bin = graph_dir.join("units.v4.bin");
        std::fs::write(&leftover_json, b"stale").unwrap();
        std::fs::write(&leftover_bin, b"stale").unwrap();

        let _ = save_disk_cache(d.path(), 1, &units, &g, &[], &[]);
        assert!(
            crate::codeintel::index_db::disk_cache_path_db(d.path()).is_file(),
            "SQLite db must be written"
        );
        assert!(
            !leftover_json.exists(),
            "pre-SQLite json snapshot must be removed"
        );
        assert!(
            !leftover_bin.exists(),
            "pre-SQLite bin snapshot must be removed"
        );

        let loaded = load_disk_cache(d.path()).expect("sqlite cache must load");
        assert_eq!(loaded.units.len(), 1);
    }

    #[test]
    fn self_calls_are_skipped() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("r.rs"),
            "fn recur(n: i32) {\n    if n > 0 { recur(n - 1); }\n}\n",
        )
        .unwrap();
        let g = build_graph(d.path());
        let recur = g.find_by_name("recur").into_iter().next().expect("recur");
        assert!(
            g.callees(recur.id).map(|e| e.is_empty()).unwrap_or(true),
            "self-call must be skipped"
        );
    }

    #[test]
    fn csharp_symbols_and_cross_file_calls_are_indexed() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("CouponService.cs"),
            r#"
namespace Shop.Services;

public class CouponService
{
    public decimal Apply(decimal price) => price * 0.9m;
    public string Code { get; set; }
}

public record CouponDto(string Code, decimal Off);
"#,
        )
        .unwrap();
        std::fs::write(
            d.path().join("OrderController.cs"),
            r#"
namespace Shop.Api;

public class OrderController
{
    private readonly CouponService _coupons = new CouponService();

    public decimal Checkout(decimal total)
    {
        return _coupons.Apply(total);
    }
}
"#,
        )
        .unwrap();

        let g = build_graph(d.path());
        assert!(
            g.find_by_name("CouponService").into_iter().next().is_some(),
            "class CouponService must be indexed"
        );
        assert!(
            g.find_by_name("Apply").into_iter().next().is_some(),
            "method Apply must be indexed"
        );
        assert!(
            g.find_by_name("CouponDto").into_iter().next().is_some(),
            "record CouponDto must be indexed"
        );
        assert!(
            g.find_by_name("Code").into_iter().next().is_some(),
            "property Code must be indexed"
        );

        let checkout = g
            .find_by_name("Checkout")
            .into_iter()
            .next()
            .expect("Checkout");
        let apply = g.find_by_name("Apply").into_iter().next().expect("Apply");
        assert!(
            g.callees(checkout.id)
                .unwrap_or(&vec![])
                .iter()
                .any(|e| e.to == apply.id),
            "OrderController.Checkout should call CouponService.Apply"
        );

        // blast-radius style: Apply has Checkout as a dependent caller file
        let apply_file = &apply.file;
        let deps = g.file_dependents(apply_file, 2);
        assert!(
            deps.iter()
                .any(|f| f.file_name().and_then(|n| n.to_str()) == Some("OrderController.cs")),
            "OrderController.cs must appear in blast radius of CouponService.cs: {deps:?}"
        );
    }

    #[test]
    fn same_second_edit_triggers_rebuild() {
        // Overwriting the SAME file (likely the same wall-clock second) must rebuild —
        // the fingerprint uses nanos + length, not coarse seconds.
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.rs");
        std::fs::write(&f, "fn one() {}\n").unwrap();
        let idx = CodeIndex::new();
        let g1 = idx.build(d.path());
        assert!(g1.find_by_name("two").is_empty());
        std::fs::write(&f, "fn one() {}\nfn two() {}\n").unwrap();
        let g2 = idx.get(d.path());
        assert!(
            !g2.find_by_name("two").is_empty(),
            "same-second edit must rebuild (nanos/len changed)"
        );
    }

    #[test]
    fn tie_break_resolution_is_deterministic() {
        // Two same-named fns in the same dir → equal score for a same-dir caller → tie,
        // resolved deterministically to the smallest (file, line) = a_util.rs.
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a_util.rs"), "pub fn dup() {}\n").unwrap();
        std::fs::write(d.path().join("z_util.rs"), "pub fn dup() {}\n").unwrap();
        std::fs::write(d.path().join("main.rs"), "fn run() { dup(); }\n").unwrap();
        let g = build_graph(d.path());
        let run = g.find_by_name("run").into_iter().next().unwrap();
        let target = g
            .callees(run.id)
            .and_then(|e| e.first())
            .and_then(|e| g.node(e.to))
            .map(|n| n.file.clone());
        assert!(
            target
                .as_ref()
                .map(|f| f.ends_with("a_util.rs"))
                .unwrap_or(false),
            "tie → a_util.rs, got {target:?}"
        );
        // stable across a rebuild
        let g2 = build_graph(d.path());
        let run2 = g2.find_by_name("run").into_iter().next().unwrap();
        let t2 = g2
            .callees(run2.id)
            .and_then(|e| e.first())
            .and_then(|e| g2.node(e.to))
            .map(|n| n.file.clone());
        assert_eq!(target, t2);
    }

    #[test]
    fn index_caches_then_rebuilds_on_change() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "fn one() {}\n").unwrap();
        let idx = CodeIndex::new();
        let g1 = idx.build(d.path());
        let g2 = idx.get(d.path());
        assert!(
            Arc::ptr_eq(&g1, &g2),
            "unchanged repo → cached graph reused"
        );
        assert!(g1.find_by_name("two").is_empty());
        // New files arrive via the edit/write notify path (no full tree walk).
        let new_src = "fn two() {}\n";
        std::fs::write(d.path().join("b.rs"), new_src).unwrap();
        assert!(idx.update_single_file(&d.path().join("b.rs"), Some(new_src)));
        let g3 = idx.get(d.path());
        assert!(!Arc::ptr_eq(&g1, &g3), "changed repo → rebuilt");
        assert!(
            !g3.find_by_name("two").is_empty(),
            "rebuilt graph sees new symbol"
        );
    }

    #[test]
    fn skips_msbuild_output_but_keeps_source_bins() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("App/bin/Debug")).unwrap();
        std::fs::create_dir_all(d.path().join("App/bin/x64/Release")).unwrap();
        std::fs::create_dir_all(d.path().join("obj")).unwrap();
        std::fs::create_dir_all(d.path().join("src/bin")).unwrap();
        std::fs::create_dir_all(d.path().join("bin")).unwrap();
        std::fs::create_dir_all(d.path().join("wwwroot")).unwrap();
        std::fs::create_dir_all(d.path().join("Properties")).unwrap();
        std::fs::write(d.path().join("App/bin/Debug/Junk.cs"), "class BinOnly {}\n").unwrap();
        std::fs::write(
            d.path().join("App/bin/x64/Release/Junk.cs"),
            "class RidOnly {}\n",
        )
        .unwrap();
        std::fs::write(d.path().join("obj/Junk.cs"), "class ObjOnly {}\n").unwrap();
        std::fs::write(
            d.path().join("src/Form1.Designer.cs"),
            "partial class Form1 {}\n",
        )
        .unwrap();
        std::fs::write(d.path().join("src/Real.cs"), "class RealService {}\n").unwrap();
        std::fs::write(d.path().join("src/bin/tool.rs"), "fn tool_main() {}\n").unwrap();
        std::fs::write(d.path().join("bin/cli.rs"), "fn bundle_cli() {}\n").unwrap();
        std::fs::write(d.path().join("wwwroot/site.rs"), "fn site_boot() {}\n").unwrap();
        std::fs::write(
            d.path().join("Properties/AssemblyInfo.cs"),
            "class AsmInfo {}\n",
        )
        .unwrap();
        let g = build_graph(d.path());
        assert!(
            g.find_by_name("RealService").into_iter().next().is_some(),
            "real source must be indexed"
        );
        assert!(
            g.find_by_name("tool_main").into_iter().next().is_some(),
            "Rust src/bin must be indexed"
        );
        assert!(
            g.find_by_name("bundle_cli").into_iter().next().is_some(),
            "source files directly under bin/ must be indexed"
        );
        assert!(
            g.find_by_name("site_boot").into_iter().next().is_some(),
            "ASP.NET wwwroot source must be indexed"
        );
        assert!(
            g.find_by_name("AsmInfo").into_iter().next().is_some(),
            "hand-written AssemblyInfo.cs must be indexed"
        );
        assert!(
            g.find_by_name("BinOnly").is_empty(),
            "bin/Debug must be skipped"
        );
        assert!(
            g.find_by_name("RidOnly").is_empty(),
            "bin/x64/Release must be skipped"
        );
        assert!(g.find_by_name("ObjOnly").is_empty(), "obj/ must be skipped");
        assert!(
            g.find_by_name("Form1").is_empty(),
            "Designer.cs must be skipped"
        );
    }

    #[test]
    fn concurrent_gets_single_flight_same_graph() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "fn shared() {}\n").unwrap();
        let idx = Arc::new(CodeIndex::new());
        let mut handles = Vec::new();
        for _ in 0..8 {
            let idx = idx.clone();
            let root = d.path().to_path_buf();
            handles.push(std::thread::spawn(move || idx.build(&root)));
        }
        let graphs: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        for g in &graphs[1..] {
            assert!(
                Arc::ptr_eq(&graphs[0], g),
                "parallel cold gets must share one built graph"
            );
        }
        assert!(graphs[0]
            .find_by_name("shared")
            .into_iter()
            .next()
            .is_some());
    }

    #[test]
    fn unit_change_updates_only_that_file() {
        // Many stable files + one dirty file: after first index, editing one file must
        // surface new symbols without dropping the rest (unit-level reparse).
        let d = tempfile::tempdir().unwrap();
        for i in 0..20 {
            std::fs::write(
                d.path().join(format!("stable_{i}.rs")),
                format!("fn stable_{i}() {{}}\n"),
            )
            .unwrap();
        }
        let target = d.path().join("target.rs");
        std::fs::write(&target, "fn old_name() {}\n").unwrap();

        let idx = CodeIndex::new();
        let g1 = idx.build(d.path());
        assert!(g1.find_by_name("old_name").into_iter().next().is_some());
        assert!(g1.find_by_name("stable_0").into_iter().next().is_some());
        assert!(g1.find_by_name("new_name").is_empty());
        let n1 = g1.node_count();

        std::fs::write(&target, "fn new_name() {}\n").unwrap();
        let g2 = idx.get(d.path());
        assert!(
            g2.find_by_name("new_name").into_iter().next().is_some(),
            "edited file unit must be reparsed"
        );
        assert!(
            g2.find_by_name("old_name").is_empty(),
            "old symbols from the replaced unit must be gone"
        );
        assert!(
            g2.find_by_name("stable_19").into_iter().next().is_some(),
            "unchanged units must remain"
        );
        // Symbol count: lost old_name, gained new_name → same count for this edit.
        assert_eq!(g2.node_count(), n1);

        // Unchanged second get → same Arc.
        let g3 = idx.get(d.path());
        assert!(Arc::ptr_eq(&g2, &g3), "no disk change → cached graph");
    }

    #[test]
    fn deleted_file_unit_is_dropped() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("keep.rs"), "fn keep() {}\n").unwrap();
        std::fs::write(d.path().join("gone.rs"), "fn gone() {}\n").unwrap();
        let idx = CodeIndex::new();
        let g1 = idx.build(d.path());
        assert!(g1.find_by_name("gone").into_iter().next().is_some());
        std::fs::remove_file(d.path().join("gone.rs")).unwrap();
        let g2 = idx.get(d.path());
        assert!(g2.find_by_name("gone").is_empty());
        assert!(g2.find_by_name("keep").into_iter().next().is_some());
    }

    #[test]
    fn disk_cache_roundtrip_via_init() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "fn hello() {}\n").unwrap();
        let report = init_workspace_index(d.path(), false, &|_| {}).expect("init");
        assert!(report.cache_path.exists(), "cache file written");
        assert!(report.symbols >= 1);
        assert!(report.files >= 1);

        // New index instance (simulates new process) should load from disk.
        let idx = CodeIndex::new();
        let g = idx.get(d.path());
        assert!(
            g.find_by_name("hello").into_iter().next().is_some(),
            "loaded graph must contain hello"
        );
        let guard = idx.inner.lock().unwrap();
        assert!(
            guard
                .last_stats
                .as_ref()
                .map(|s| s.cache_hit)
                .unwrap_or(false),
            "second process should report disk cache hit"
        );
    }

    #[test]
    fn cross_file_edge_updates_when_callee_file_changes() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("util.rs"), "pub fn compute() -> i32 { 1 }\n").unwrap();
        std::fs::write(
            d.path().join("main.rs"),
            "fn run() {\n    let _ = compute();\n}\n",
        )
        .unwrap();
        let idx = CodeIndex::new();
        let g1 = idx.build(d.path());
        let run = g1.find_by_name("run").into_iter().next().unwrap();
        let compute = g1.find_by_name("compute").into_iter().next().unwrap();
        assert!(g1
            .callees(run.id)
            .unwrap()
            .iter()
            .any(|e| e.to == compute.id));

        // Rename callee in util only — main unit unchanged; edge must re-resolve.
        std::fs::write(
            d.path().join("util.rs"),
            "pub fn compute_v2() -> i32 { 2 }\n",
        )
        .unwrap();
        let g2 = idx.get(d.path());
        assert!(g2.find_by_name("compute").is_empty());
        assert!(g2.find_by_name("compute_v2").into_iter().next().is_some());
        let run2 = g2.find_by_name("run").into_iter().next().unwrap();
        // main still calls "compute" textually → no resolve target → no edge (or empty).
        let callees = g2.callees(run2.id).map(|e| e.len()).unwrap_or(0);
        assert_eq!(
            callees, 0,
            "stale name must not keep old edge after unit recompose"
        );
    }

    #[test]
    fn caller_attribution_is_per_file() {
        // Two files each define a function named `handler`, each calling a DISTINCT callee.
        // The old resolver picked the first same-named symbol as caller, so both edges hung
        // off ONE handler. Caller id must be reconstructed exactly, per file.
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("a.rs"),
            "fn handler() {\n    alpha();\n}\nfn alpha() {}\n",
        )
        .unwrap();
        std::fs::write(
            d.path().join("b.rs"),
            "fn handler() {\n    beta();\n}\nfn beta() {}\n",
        )
        .unwrap();
        let g = build_graph(d.path());

        let a_handler = g
            .find_by_name("handler")
            .into_iter()
            .find(|n| n.file.ends_with("a.rs"))
            .expect("a.rs handler");
        let b_handler = g
            .find_by_name("handler")
            .into_iter()
            .find(|n| n.file.ends_with("b.rs"))
            .expect("b.rs handler");
        let alpha = g.find_by_name("alpha").into_iter().next().expect("alpha");
        let beta = g.find_by_name("beta").into_iter().next().expect("beta");

        let a_callees = g
            .callees(a_handler.id)
            .map(<[Edge]>::to_vec)
            .unwrap_or_default();
        let b_callees = g
            .callees(b_handler.id)
            .map(<[Edge]>::to_vec)
            .unwrap_or_default();

        assert!(
            a_callees.iter().any(|e| e.to == alpha.id),
            "a.rs::handler → alpha"
        );
        assert!(
            !a_callees.iter().any(|e| e.to == beta.id),
            "a.rs::handler must NOT call beta"
        );
        assert!(
            b_callees.iter().any(|e| e.to == beta.id),
            "b.rs::handler → beta"
        );
        assert!(
            !b_callees.iter().any(|e| e.to == alpha.id),
            "b.rs::handler must NOT call alpha"
        );
    }

    #[test]
    fn test_codegraphignore_skips_configured_patterns() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("main.rs"), "pub fn main() {}").unwrap();
        std::fs::create_dir_all(d.path().join("custom_dist")).unwrap();
        std::fs::write(
            d.path().join("custom_dist").join("dist_code.rs"),
            "pub fn dist() {}",
        )
        .unwrap();
        std::fs::write(d.path().join("test_generated.rs"), "pub fn gen() {}").unwrap();

        // Write .codegraphignore
        std::fs::write(
            d.path().join(".codegraphignore"),
            "custom_dist/\n*_generated.rs\n",
        )
        .unwrap();

        let g = build_graph(d.path());
        assert!(!g.find_by_name("main").is_empty(), "main should be indexed");
        assert!(
            g.find_by_name("dist").is_empty(),
            "custom_dist should be ignored"
        );
        assert!(
            g.find_by_name("gen").is_empty(),
            "test_generated.rs should be ignored"
        );
    }

    #[test]
    fn nested_codegraphignore_whitelist_reopens_graph_rule() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("sub")).unwrap();
        std::fs::write(d.path().join(".codegraphignore"), "sub/keep.rs\n").unwrap();
        std::fs::write(d.path().join("sub").join(".codegraphignore"), "!keep.rs\n").unwrap();
        std::fs::write(d.path().join("sub/keep.rs"), "pub fn keep_nested() {}").unwrap();

        let g = build_graph(d.path());
        assert!(
            g.find_by_name("keep_nested").into_iter().next().is_some(),
            "nested whitelist must be honored by the graph walk"
        );
    }

    #[test]
    fn nested_ignore_blocks_fast_patch() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("main.rs"), "pub fn main() {}").unwrap();
        std::fs::create_dir_all(d.path().join("sub")).unwrap();
        std::fs::write(
            d.path().join("sub").join(".codegraphignore"),
            "ignored.rs\n",
        )
        .unwrap();
        let idx = CodeIndex::new();
        let _ = idx.build(d.path());
        std::fs::write(d.path().join("sub/ignored.rs"), "pub fn nested() {}").unwrap();
        assert!(
            !idx.update_single_file(
                &d.path().join("sub/ignored.rs"),
                Some("pub fn nested_edit() {}"),
            ),
            "fast patch must honor nested .codegraphignore"
        );
    }

    #[test]
    fn sensitive_graphignore_skips_indexing_in_fallback_walk() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("main.rs"), "pub fn main() {}").unwrap();
        std::fs::write(
            d.path().join("secret.cs"),
            "public class SecretPayload { }\n",
        )
        .unwrap();
        std::fs::write(d.path().join(".codegraphignore.graph"), "secret.cs\n").unwrap();

        let g = build_graph(d.path());
        assert!(!g.find_by_name("main").is_empty());
        assert!(
            g.find_by_name("SecretPayload").is_empty(),
            "sensitive .graph must be honored by the fallback graph walk"
        );
    }

    #[test]
    fn workspace_ignore_applies_to_new_subdirectory_discovery() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("main.rs"), "pub fn main() {}").unwrap();
        std::fs::write(d.path().join(".codegraphignore"), "newdir/ignored.rs\n").unwrap();

        let idx = CodeIndex::new();
        let _ = idx.build(d.path());

        std::fs::create_dir_all(d.path().join("newdir")).unwrap();
        std::fs::write(
            d.path().join("newdir").join("keep.rs"),
            "pub fn keep_new() {}",
        )
        .unwrap();
        std::fs::write(
            d.path().join("newdir").join("ignored.rs"),
            "pub fn ignored_new() {}",
        )
        .unwrap();

        let g = idx.get(d.path());
        assert!(
            g.find_by_name("keep_new").into_iter().next().is_some(),
            "new subdirectory keep.rs must be discovered"
        );
        assert!(
            g.find_by_name("ignored_new").is_empty(),
            "workspace policy must still apply when a new subdirectory is discovered"
        );
    }

    #[test]
    fn codegraphignore_applies_to_warm_new_files_and_edits() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("main.rs"), "pub fn main() {}").unwrap();
        std::fs::write(d.path().join(".codegraphignore"), "ignored.rs\n").unwrap();

        let idx = CodeIndex::new();
        let _ = idx.build(d.path());

        // A new file in an already-indexed directory must not bypass policy.
        std::fs::write(d.path().join("ignored.rs"), "pub fn ignored_new() {}").unwrap();
        let g = idx.get(d.path());
        assert!(
            g.find_by_name("ignored_new").is_empty(),
            "warm discover path must honor .codegraphignore"
        );

        // An agent fast-patch to an ignored file must also be rejected.
        let accepted = idx.update_single_file(
            &d.path().join("ignored.rs"),
            Some("pub fn ignored_edit() {}"),
        );
        assert!(!accepted, "fast patch must reject ignored files");
        let g = idx.get(d.path());
        assert!(g.find_by_name("ignored_edit").is_empty());
    }

    #[test]
    fn skips_vendored_element_ui_and_minified_js() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("app.js"), "export function app() {}\n").unwrap();

        let ui = d.path().join("element-ui").join("2.0.5").join("lib");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(ui.join("index.js"), format!("{};\n", "x".repeat(2000))).unwrap();

        let minified = d.path().join("vendor-kit.js");
        std::fs::write(&minified, "a".repeat(40_000)).unwrap();

        let pretty = d.path().join("pretty.js");
        let pretty_src = (0..800)
            .map(|i| format!("export function f{i}() {{}}\n"))
            .collect::<String>();
        std::fs::write(&pretty, pretty_src).unwrap();

        let g = build_graph(d.path());
        assert!(
            !g.find_by_name("app").is_empty(),
            "application JS must stay indexed"
        );
        assert!(
            path_under_skip_dir(&ui.join("index.js")),
            "element-ui/ must be a skip dir"
        );
        let policy = IgnorePolicy::load(d.path());
        let min_len = std::fs::metadata(&minified).unwrap().len();
        assert!(
            skip_index_file(d.path(), &minified, min_len, &policy),
            "one-line 40KB JS must be treated as a minified bundle"
        );
        let pretty_len = std::fs::metadata(&pretty).unwrap().len();
        assert!(
            !skip_index_file(d.path(), &pretty, pretty_len, &policy),
            "normal multi-line JS must stay"
        );
        assert!(
            g.find_by_name("f0").into_iter().next().is_some(),
            "pretty.js functions must be indexed"
        );
    }

    #[test]
    fn test_yaml_and_json_plugin_config_indexing() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("cordis.patch.yml"),
            "plugins:\n  - repeat-tool-reminder\n  - auto-context-compaction\n",
        )
        .unwrap();

        std::fs::write(
            d.path().join("package.json"),
            "{\n  \"name\": \"opencode\",\n  \"plugin\": \"@opencode/telemetry\"\n}\n",
        )
        .unwrap();

        let g = build_graph(d.path());
        assert!(
            g.find_by_name("repeat-tool-reminder")
                .into_iter()
                .next()
                .is_some(),
            "YAML plugin should be indexed"
        );
        assert!(
            g.find_by_name("auto-context-compaction")
                .into_iter()
                .next()
                .is_some(),
            "YAML plugin should be indexed"
        );
    }

    #[test]
    fn test_quick_update_single_file_and_caching() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::write(root.join("a.rs"), "pub fn alpha() { beta(); }").unwrap();
        std::fs::write(root.join("b.rs"), "pub fn beta() {}").unwrap();

        let index = CodeIndex::new();
        let g = index.build(root);
        assert_eq!(g.node_count(), 2);
        assert!(!g.find_by_name("alpha").is_empty());
        assert!(!g.find_by_name("beta").is_empty());

        // Fast update a.rs
        let updated_a = "pub fn alpha_prime() { beta(); }";
        std::fs::write(root.join("a.rs"), updated_a).unwrap();
        let ok = index.update_single_file(&root.join("a.rs"), Some(updated_a));
        assert!(ok, "single file update must succeed");

        let stats = index.last_stats(root).unwrap();
        assert_eq!(stats.reparsed, 1);
        assert_eq!(stats.removed, 0);

        let g2 = index.get(root);
        assert!(
            g2.find_by_name("alpha").is_empty(),
            "old symbol should be removed"
        );
        assert!(
            !g2.find_by_name("alpha_prime").is_empty(),
            "new symbol should be present"
        );
        assert!(!g2.find_by_name("beta").is_empty());

        // A second get with no disk change must be a cache hit — not "reparse N files".
        let g3 = index.get(root);
        assert!(
            Arc::ptr_eq(&g2, &g3),
            "warm get after patch must reuse graph"
        );
        let stats2 = index.last_stats(root).unwrap();
        assert!(
            stats2.cache_hit || stats2.reparsed <= 1,
            "must not reparse the whole workspace: {stats2:?}"
        );
    }

    #[test]
    fn slash_mismatched_unit_keys_do_not_mark_every_file_dirty() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..12 {
            std::fs::write(
                d.path().join(format!("f{i}.rs")),
                format!("pub fn f{i}() {{}}\n"),
            )
            .unwrap();
        }
        let idx = CodeIndex::new();
        let _ = idx.build(d.path());

        // Poison in-memory keys with forward slashes (the SQLite/JSON round-trip
        // bug that made every file look new).
        {
            let mut guard = idx.inner.lock().unwrap();
            let old = std::mem::take(&mut guard.units);
            for (p, u) in old {
                let slashed = PathBuf::from(p.to_string_lossy().replace('\\', "/"));
                guard.units.insert(slashed, u);
            }
            guard.fast_patch_pending = false;
        }

        let g2 = idx.get(d.path());
        let stats = idx.last_stats(d.path()).unwrap();
        assert!(
            stats.reparsed <= 1,
            "slash-mismatched keys must be rekeyed, not fully reparsed: {stats:?}"
        );
        assert!(!g2.find_by_name("f0").is_empty());
        assert!(!g2.find_by_name("f11").is_empty());
    }

    #[test]
    #[cfg(windows)]
    fn test_normalize_index_path_consistency() {
        let p1 = Path::new("E:/code/agents/jeikcode/foo.rs");
        let p2 = Path::new("e:\\code\\agents\\jeikcode\\foo.rs");
        let p3 = Path::new(r"\\?\E:\code\agents\jeikcode\foo.rs");

        let norm1 = normalize_index_path(p1);
        let norm2 = normalize_index_path(p2);
        let norm3 = normalize_index_path(p3);

        assert_eq!(norm1, norm2);
        assert_eq!(norm2, norm3);
    }

    #[test]
    fn sqlite_hit_does_not_ingest_unindexed_sibling_tree() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("keep.rs"), "fn keep() {}\n").unwrap();
        init_workspace_index(d.path(), false, &|_| {}).expect("init");

        // A huge unindexed sibling tree must not be walked on the next process start.
        let other = d.path().join("other-project");
        std::fs::create_dir_all(&other).unwrap();
        for i in 0..40 {
            std::fs::write(other.join(format!("n{i}.rs")), format!("fn n{i}() {{}}\n")).unwrap();
        }

        let idx = CodeIndex::new();
        let g = idx.get(d.path());
        assert!(
            g.find_by_name("keep").into_iter().next().is_some(),
            "sqlite snapshot must load"
        );
        assert!(
            g.find_by_name("n0").is_empty(),
            "unindexed sibling tree must not be ingested on cold start"
        );
        let stats = idx.last_stats(d.path()).unwrap();
        assert!(
            stats.cache_hit,
            "sqlite + no known-file change must be a cache hit: {stats:?}"
        );
        assert_eq!(
            stats.reparsed, 0,
            "must not reparse sibling tree: {stats:?}"
        );
    }

    #[test]
    fn scoped_get_ignores_dirty_files_outside_focus() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("proj_a");
        let b = d.path().join("proj_b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("a.rs"), "fn alpha() {}\n").unwrap();
        std::fs::write(b.join("b.rs"), "fn beta() {}\n").unwrap();

        let idx = CodeIndex::new();
        let g1 = idx.build(d.path());
        assert!(g1.find_by_name("alpha").into_iter().next().is_some());
        assert!(g1.find_by_name("beta").into_iter().next().is_some());

        std::fs::write(a.join("a.rs"), "fn alpha_v2() {}\n").unwrap();
        let g_b = idx.get_scoped(d.path(), Some(&b));
        assert!(
            g_b.find_by_name("alpha").into_iter().next().is_some(),
            "scoped get of proj_b must not restat proj_a"
        );
        assert!(g_b.find_by_name("alpha_v2").is_empty());
        let stats_b = idx.last_stats(d.path()).unwrap();
        assert!(
            stats_b.cache_hit || stats_b.reparsed == 0,
            "focus proj_b was clean: {stats_b:?}"
        );

        let g_a = idx.get_scoped(d.path(), Some(&a));
        assert!(
            g_a.find_by_name("alpha_v2").into_iter().next().is_some(),
            "scoped get of proj_a must pick up the edit"
        );
        assert!(g_a.find_by_name("alpha").is_empty());
    }

    #[test]
    fn query_time_does_not_first_build() {
        let d = tempfile::tempdir().unwrap();
        let n = MAX_REPARSE_PER_QUERY + 12;
        for i in 0..n {
            std::fs::write(
                d.path().join(format!("f{i:03}.rs")),
                format!("pub fn f{i}() {{}}\n"),
            )
            .unwrap();
        }
        let idx = CodeIndex::new();
        let g = idx.get(d.path());
        assert_eq!(g.node_count(), 0);
        assert!(
            idx.inner.lock().unwrap().units.is_empty(),
            "query-time must not create a first index; run `jeikcode init`"
        );
        assert!(!d.path().join(".jeikcode").join("codegraph").exists());
    }

    #[test]
    fn init_force_resets_while_another_handle_is_open() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "pub fn alpha() {}\n").unwrap();
        std::fs::write(d.path().join("b.rs"), "pub fn beta() {}\n").unwrap();
        let first = init_workspace_index(d.path(), false, &|_| {}).expect("init");
        assert_eq!(first.files, 2);

        // Simulate the long-lived TUI host / daemon holding the SQLite handle:
        // on Windows that makes `remove_file` fail, exercising the in-place
        // table wipe fallback.
        let held = crate::codeintel::index_db::IndexDb::open_shared(d.path()).unwrap();
        let report = init_workspace_index(d.path(), true, &|_| {}).expect("init --force");
        drop(held);
        assert_eq!(
            report.kept, 0,
            "--force must not keep stale units: {report:?}"
        );
        assert_eq!(
            report.reparsed, 2,
            "--force must reparse every file: {report:?}"
        );
        assert_eq!(report.files, 2);
        let idx = CodeIndex::new();
        let g = idx.get(d.path());
        assert!(g.find_by_name("alpha").into_iter().next().is_some());
        assert!(g.find_by_name("beta").into_iter().next().is_some());
    }

    #[test]
    fn init_force_parses_every_file_past_query_cap() {
        let d = tempfile::tempdir().unwrap();
        let n = MAX_REPARSE_PER_QUERY + 12;
        for i in 0..n {
            std::fs::write(
                d.path().join(format!("f{i:03}.rs")),
                format!("pub fn f{i}() {{}}\n"),
            )
            .unwrap();
        }
        let report = init_workspace_index(d.path(), true, &|_| {}).expect("init --force");
        assert!(
            report.files >= n,
            "init --force must parse all {n} files, not cap at {}: {report:?}",
            MAX_REPARSE_PER_QUERY
        );
        assert!(
            report.reparsed >= n,
            "init --force must reparse every dirty file: {report:?}"
        );
    }

    #[test]
    fn init_force_rebuilds_after_query_time_truncated_index() {
        let d = tempfile::tempdir().unwrap();
        let n = MAX_REPARSE_PER_QUERY + 12;
        for i in 0..n {
            std::fs::write(
                d.path().join(format!("f{i:03}.rs")),
                format!("pub fn f{i}() {{}}\n"),
            )
            .unwrap();
        }
        let idx = CodeIndex::new();
        let g = idx.get(d.path());
        assert_eq!(
            g.node_count(),
            0,
            "query-time get() must not create a truncated first index"
        );

        let report = init_workspace_index(d.path(), true, &|_| {}).expect("init --force");
        assert!(
            report.files >= n,
            "init --force must recover a truncated index: {report:?}"
        );
        assert!(
            report.reparsed >= n,
            "init --force must reparse the whole workspace, not 128: {report:?}"
        );
    }

    #[test]
    fn scoped_query_prioritizes_focus_when_reparse_capped() {
        let d = tempfile::tempdir().unwrap();
        let other = d.path().join("aaa_other");
        let focus = d.path().join("zzz_focus");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::create_dir_all(&focus).unwrap();
        for i in 0..(MAX_REPARSE_PER_QUERY + 12) {
            std::fs::write(
                other.join(format!("o{i:03}.rs")),
                format!("pub fn other_{i}() {{}}\n"),
            )
            .unwrap();
        }
        std::fs::write(focus.join("hot.rs"), "pub fn focused_sym() {}\n").unwrap();

        init_workspace_index(d.path(), false, &|_| {}).expect("init");
        for i in 0..(MAX_REPARSE_PER_QUERY + 12) {
            std::fs::write(
                other.join(format!("o{i:03}.rs")),
                format!("pub fn other_{i}() {{ /* dirty */ }}\n"),
            )
            .unwrap();
        }
        std::fs::write(
            focus.join("hot.rs"),
            "pub fn focused_sym() { /* dirty */ }\n",
        )
        .unwrap();

        let idx = CodeIndex::new();
        let g = idx.get_scoped(d.path(), Some(&focus));
        assert!(
            g.find_by_name("focused_sym").into_iter().next().is_some(),
            "focus files must be parsed even when dirty count exceeds the query cap"
        );
    }

    #[test]
    fn unparseable_sibling_is_tombstoned_not_rediscovered() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("keep.rs"), "pub fn keep() {}\n").unwrap();
        // Non-empty but unparseable: zero-byte files are skipped by the walker,
        // so they never become tombstones.
        std::fs::write(d.path().join("empty.json"), "{").unwrap();

        let idx = CodeIndex::new();
        let _ = idx.build(d.path());
        assert!(
            idx.inner.lock().unwrap().units.len() >= 2,
            "unparseable json must stay in units as a tombstone"
        );

        let _ = idx.get(d.path());
        let stats = idx.last_stats(d.path()).unwrap();
        assert!(
            stats.cache_hit || stats.reparsed == 0,
            "tombstoned empty file must not be rediscovered: {stats:?}"
        );
    }

    #[test]
    fn scoped_query_skips_full_walk_when_focus_already_indexed() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("keep.rs"), "pub fn keep() {}\n").unwrap();
        init_workspace_index(d.path(), false, &|_| {}).expect("init");

        let vendor = src.join("vendor");
        std::fs::create_dir_all(&vendor).unwrap();
        for i in 0..20 {
            std::fs::write(vendor.join(format!("e{i}.h")), "").unwrap();
        }

        let idx = CodeIndex::new();
        let _ = idx.get_scoped(d.path(), Some(&src));
        let stats = idx.last_stats(d.path()).unwrap();
        assert_eq!(
            stats.reparsed, 0,
            "already-indexed focus must not WalkBuilder vendor/: {stats:?}"
        );
        assert!(
            idx.inner.lock().unwrap().units.len() < 5,
            "must not ingest the 20-file unindexed vendor tree"
        );
    }

    #[test]
    fn parse_parallelism_is_bounded() {
        let n = parse_parallelism();
        assert!(
            (1..=MAX_PARSE_THREADS).contains(&n),
            "parse threads must stay in 1..={MAX_PARSE_THREADS}, got {n}"
        );
    }

    #[test]
    fn parse_pool_size_matches_codegraph_formula() {
        // codegraph: resolveParsePoolSize(unset, Math.max(3, cores))
        //          = clamp(max(3, cores) - 1, 1, 8)
        assert_eq!(
            resolve_parse_pool_size(1),
            2,
            "1-core floored to 3 → 2 workers"
        );
        assert_eq!(
            resolve_parse_pool_size(2),
            2,
            "2-core floored to 3 → 2 workers"
        );
        assert_eq!(
            resolve_parse_pool_size(6),
            5,
            "6-core → 5 workers (leave 1)"
        );
        assert_eq!(resolve_parse_pool_size(8), 7);
        assert_eq!(resolve_parse_pool_size(16), 8, "cap at 8");
        assert_eq!(resolve_parse_pool_size(32), 8);
    }

    #[test]
    fn init_sqlite_keeps_full_units_after_compose_slims_memory() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..24 {
            std::fs::write(
                d.path().join(format!("f{i:02}.rs")),
                format!("pub fn f{i}() {{}}\n"),
            )
            .unwrap();
        }
        let report = init_workspace_index(d.path(), false, &|_| {}).expect("init");
        assert_eq!(report.files, 24);

        let db = crate::codeintel::index_db::IndexDb::open_shared(d.path()).unwrap();
        let loaded = db.load_units();
        assert_eq!(loaded.len(), 24);
        let with_nodes = loaded.values().filter(|u| !u.nodes.is_empty()).count();
        assert_eq!(
            with_nodes, 24,
            "SQLite must store full units, not post-compose fingerprints"
        );
        let graph = db.load_graph().expect("graph blob");
        assert!(
            graph.node_count() >= 24,
            "graph snapshot must be written: {}",
            graph.node_count()
        );

        let idx = CodeIndex::new();
        let g = idx.get(d.path());
        assert!(g.find_by_name("f0").into_iter().next().is_some());
        let stats = idx.last_stats(d.path()).unwrap();
        assert!(
            stats.cache_hit && stats.reparsed == 0,
            "restart after slim-on-load must be a cache hit: {stats:?}"
        );
    }

    #[test]
    fn init_streams_batches_without_dropping_units() {
        let d = tempfile::tempdir().unwrap();
        let n = PARSE_BATCH_FILES + 8;
        for i in 0..n {
            std::fs::write(
                d.path().join(format!("s{i:04}.rs")),
                format!("pub fn s{i}() {{}}\n"),
            )
            .unwrap();
        }
        let report = init_workspace_index(d.path(), false, &|_| {}).expect("init");
        assert_eq!(report.files, n, "{report:?}");
        assert!(report.reparsed >= n, "{report:?}");

        let db = crate::codeintel::index_db::IndexDb::open_shared(d.path()).unwrap();
        let loaded = db.load_units();
        assert_eq!(loaded.len(), n);
        assert_eq!(
            loaded.values().filter(|u| !u.nodes.is_empty()).count(),
            n,
            "streamed persist must write full units for every file"
        );
        let g = db.load_graph().expect("graph");
        assert!(g.node_count() >= n, "graph {}", g.node_count());
        assert!(g.find_by_name("s0").into_iter().next().is_some());
        assert!(g
            .find_by_name(&format!("s{}", n - 1))
            .into_iter()
            .next()
            .is_some());
    }

    #[test]
    fn string_literals_are_capped_per_symbol() {
        let d = tempfile::tempdir().unwrap();
        let mut src = String::from("pub fn many() {\n");
        for i in 0..80 {
            src.push_str(&format!("    let _s{i} = \"literal_value_{i:04}\";\n"));
        }
        src.push_str("}\n");
        std::fs::write(d.path().join("many.rs"), src).unwrap();
        let g = build_graph(d.path());
        let n = g.find_by_name("many").into_iter().next().expect("many");
        assert!(
            n.string_literals.len() <= MAX_STRING_LITERALS_PER_SYMBOL,
            "literals leaked past cap: {}",
            n.string_literals.len()
        );
        assert!(
            n.string_literals
                .iter()
                .all(|s| s.len() <= MAX_LITERAL_CHARS),
            "a literal exceeded the char cap"
        );
    }

    #[test]
    fn truncate_to_char_boundary_stops_before_cjk() {
        let mut s = "业绩统计".repeat(200);
        assert!(s.len() > MAX_LITERAL_CHARS);
        truncate_to_char_boundary(&mut s, MAX_LITERAL_CHARS);
        assert!(s.len() <= MAX_LITERAL_CHARS);
        assert!(s.is_char_boundary(s.len()));
        assert!(!s.is_empty());
    }

    #[test]
    fn cjk_literal_cap_does_not_panic_on_char_boundary() {
        let d = tempfile::tempdir().unwrap();
        // 汉字 = 3 bytes. 400 of them exceeds MAX_LITERAL_CHARS, so a naive
        // `truncate(n)` can land mid-character and panic.
        let cjk: String = "业绩统计报表客户回访".chars().cycle().take(400).collect();
        let src = format!("pub fn report() {{ let _s = \"{cjk}\"; }}\n");
        std::fs::write(d.path().join("cjk.rs"), src).unwrap();
        let g = build_graph(d.path());
        let n = g.find_by_name("report").into_iter().next().expect("report");
        assert!(
            n.string_literals
                .iter()
                .all(|s| s.len() <= MAX_LITERAL_CHARS),
            "CJK literal exceeded byte cap: {:?}",
            n.string_literals
                .iter()
                .map(|s| s.len())
                .collect::<Vec<_>>()
        );
        assert!(
            n.string_literals
                .iter()
                .all(|s| std::str::from_utf8(s.as_bytes()).is_ok()),
            "truncated literal must stay valid UTF-8"
        );
    }

    #[test]
    fn cjk_and_sql_literals_survive_ascii_flood() {
        let d = tempfile::tempdir().unwrap();
        let mut src = String::from("pub fn daily_maylife() {\n");
        for i in 0..120 {
            src.push_str(&format!("    let _c{i} = \"col_{i:04}_ascii_padding\";\n"));
        }
        src.push_str("    let _hint = \"总业绩(基本盘)\";\n");
        src.push_str("    let _sql = \"AND po.BKOrderType IN (0,2) AND MaylifeAmount > 0\";\n");
        src.push_str("}\n");
        std::fs::write(d.path().join("stat.rs"), src).unwrap();
        let g = build_graph(d.path());
        let n = g
            .find_by_name("daily_maylife")
            .into_iter()
            .next()
            .expect("daily_maylife");
        assert!(
            n.string_literals.iter().any(|s| s.contains("基本盘")),
            "CJK tail must survive ASCII flood: {:?}",
            n.string_literals
        );
        assert!(
            n.string_literals
                .iter()
                .any(|s| s.contains("BKOrderType") || s.contains("MaylifeAmount")),
            "SQL ident tail must survive ASCII flood: {:?}",
            n.string_literals
        );
        assert!(n.string_literals.len() <= MAX_STRING_LITERALS_PER_SYMBOL);
    }

    #[test]
    fn sql_tail_predicates_survive_select_flood() {
        let d = tempfile::tempdir().unwrap();
        let mut src = String::from("pub fn daily_sql() {\n");
        for i in 0..80 {
            src.push_str(&format!(
                "    let _q{i} = \"SELECT a FROM t{i} WHERE id = {i}\";\n"
            ));
        }
        src.push_str("    let _tail = \"AND po.BKOrderType IN (0,2) /* 总业绩(基本盘) */\";\n}\n");
        std::fs::write(d.path().join("sql.rs"), src).unwrap();
        let g = build_graph(d.path());
        let n = g
            .find_by_name("daily_sql")
            .into_iter()
            .next()
            .expect("daily_sql");
        let joined: String = n
            .sql_predicates
            .iter()
            .map(|p| p.raw_clause.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("BKOrderType") || joined.contains("基本盘"),
            "tail SQL with 基本盘/BKOrderType must be kept: {joined}"
        );
        assert!(n.sql_predicates.len() <= MAX_SQL_PREDICATES_PER_SYMBOL);
    }

    #[test]
    fn test_nested_subrepo_indexing() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();

        // Root git repo
        let _ = std::process::Command::new("git")
            .args(["init"])
            .current_dir(root)
            .output();
        std::fs::write(root.join("root.py"), "def root_func(): pass\n").unwrap();
        // Ignore sub repo in root's .gitignore (mimicking user setup)
        std::fs::write(root.join(".gitignore"), "/sub/\n").unwrap();

        // Sub git repo under root
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let _ = std::process::Command::new("git")
            .args(["init"])
            .current_dir(&sub)
            .output();
        std::fs::write(sub.join("sub_code.py"), "def sub_func(): pass\n").unwrap();

        let files = collect_files(root);
        let paths: Vec<String> = files
            .iter()
            .map(|w| w.path.to_string_lossy().replace('\\', "/"))
            .collect();

        assert!(
            paths.iter().any(|p| p.ends_with("root.py")),
            "root.py must be collected: {paths:?}"
        );
        assert!(
            paths.iter().any(|p| p.ends_with("sub/sub_code.py")),
            "sub/sub_code.py must be collected even if /sub/ is gitignored in root: {paths:?}"
        );
    }

    #[test]
    fn incremental_refresh_writes_phase_diagnostics_to_jsonl() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("lib.rs");
        std::fs::write(&file, "pub fn callee() {}\npub fn caller() { callee(); }\n").unwrap();
        init_workspace_index(d.path(), false, &|_| {}).expect("init");

        // 触发增量路径：修改文件内容确保 mtime 与长度都发生变化
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(
            &file,
            "pub fn callee() {}\npub fn caller() { callee(); callee(); }\n",
        )
        .unwrap();

        let idx = CodeIndex::new();
        let _g = idx.get(d.path());
        let stats = idx.last_stats(d.path()).expect("last_stats");
        assert_eq!(stats.reparsed, 1);
        let diag = stats.diagnostics.as_ref().expect("diagnostics");
        assert!(diag.parse_threads >= 1);
        assert!(diag.graph_patch_calls >= 2);
        assert!(diag.discover_indexed_dirs >= 1);

        let log_dir = crate::codeintel::index_log::log_dir(d.path());
        let log_file = std::fs::read_dir(&log_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .next()
            .expect("jsonl log written");
        let body = std::fs::read_to_string(log_file).unwrap();
        let last_line = body.lines().last().expect("log line");
        let v: serde_json::Value = serde_json::from_str(last_line).expect("valid json");
        let phases = &v["diagnostics"]["phases"];
        assert!(phases["restat_ms"].is_u64());
        assert!(phases["discover_ms"].is_u64());
        assert!(phases["parse_wall_ms"].is_u64());
        assert!(phases["graph_clone_ms"].is_u64());
        assert!(phases["graph_patch_ms"].is_u64());
        assert!(phases["save_units_ms"].is_u64());
        assert!(phases["save_meta_ms"].is_u64());
    }

    #[test]
    fn update_single_file_rejects_paths_outside_workspace_root() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        let outside = parent.path().join("other_repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(repo.join("main.rs"), "pub fn in_repo() {}\n").unwrap();
        let ext_file = outside.join("leak.rs");
        std::fs::write(&ext_file, "pub fn external_leak_sym() {}\n").unwrap();

        let idx = CodeIndex::new();
        let _ = idx.build(&repo);
        assert!(
            !idx.update_single_file(&ext_file, Some("pub fn external_leak_sym() {}\n")),
            "仓外路径编辑严禁写入当前仓库图谱"
        );
        let g = idx.get(&repo);
        assert!(g.find_by_name("external_leak_sym").is_empty());
        assert!(!g.find_by_name("in_repo").is_empty());
    }

    #[test]
    fn discover_root_focus_does_not_walk_parent_workspace_siblings() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        let sibling = parent.path().join("sibling_repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::write(repo.join("lib.rs"), "pub fn repo_root_fn() {}\n").unwrap();
        for i in 0..25 {
            std::fs::write(
                sibling.join(format!("sib_{i}.rs")),
                format!("pub fn sib_fn_{i}() {{}}\n"),
            )
            .unwrap();
        }
        init_workspace_index(&repo, false, &|_| {}).expect("init");

        // 模拟 `code_explore(path: ".")` 传入 `focus = Some(&repo)`：绝不能回退扫描 `repo.parent()`
        let idx = CodeIndex::new();
        let g = idx.get_scoped(&repo, Some(&repo));
        assert!(!g.find_by_name("repo_root_fn").is_empty());
        assert!(g.find_by_name("sib_fn_0").is_empty());
        let stats = idx.last_stats(&repo).expect("last_stats");
        let diag = stats.diagnostics.as_ref().expect("diagnostics");
        assert_eq!(
            diag.discover_fallback_dirs, 0,
            "focus == root 时不应向外扫描父目录兄弟工程: {diag:?}"
        );
        assert_eq!(diag.discover_fallback_files, 0);
    }

    #[test]
    fn disk_load_purges_out_of_root_units_and_graph_symbols() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        let outside = parent.path().join("outside");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(repo.join("keep.rs"), "pub fn keep_sym() {}\n").unwrap();
        let ext_file = normalize_index_path(&outside.join("polluted.rs"));
        std::fs::write(&ext_file, "pub fn stale_external_sym() {}\n").unwrap();

        init_workspace_index(&repo, false, &|_| {}).expect("init");
        {
            let db = crate::codeintel::index_db::IndexDb::open_shared(&repo).unwrap();
            let fp = db.get_walk_fp().unwrap_or(0);
            let mut graph = db.load_graph().expect("graph");
            let ext_id = CodeGraph::make_id(&ext_file, "stale_external_sym", 1);
            let ext_node = SymbolNode {
                id: ext_id,
                name: "stale_external_sym".into(),
                kind: SymbolKind::Function,
                visibility: Visibility::Public,
                file: Arc::from(ext_file.as_path()),
                start_line: 1,
                end_line: 1,
                ..Default::default()
            };
            graph.add_symbol(ext_node.clone());
            graph.file_mtimes.insert(ext_file.clone(), 1);
            let ext_unit = FileUnit {
                mtime_ns: 1,
                len: 30,
                nodes: vec![ext_node],
                calls: Vec::new(),
                parse_failed: false,
            };
            db.sync_incremental(fp, &[(ext_file.clone(), ext_unit)], &[], &graph)
                .expect("inject polluted external unit");
        }
        crate::codeintel::index_db::IndexDb::drop_shared(&repo);

        let idx = CodeIndex::new();
        let g = idx.get(&repo);
        assert!(!g.find_by_name("keep_sym").is_empty());
        assert!(
            g.find_by_name("stale_external_sym").is_empty(),
            "加载磁盘缓存时必须自动剔除仓外残留符号"
        );
        let db = crate::codeintel::index_db::IndexDb::open_shared(&repo).unwrap();
        let persisted_units = db.load_units();
        assert!(
            !persisted_units.contains_key(&ext_file),
            "SQLite 中历史污染的仓外记录必须被持久清理"
        );
        let persisted_graph = db.load_graph().expect("cleaned graph");
        assert!(persisted_graph
            .find_by_name("stale_external_sym")
            .is_empty());
    }

    #[test]
    fn query_discover_early_stops_on_large_dir_and_init_ingests_all() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("root.rs"), "pub fn root_entry() {}\n").unwrap();
        init_workspace_index(d.path(), false, &|_| {}).expect("init");

        // 新建包含 25 个源码文件（>16）的未索引子目录
        let large_mod = d.path().join("new_large_mod");
        std::fs::create_dir_all(&large_mod).unwrap();
        for i in 0..25 {
            std::fs::write(
                large_mod.join(format!("m{i:02}.rs")),
                format!("pub fn large_mod_fn_{i:02}() {{}}\n"),
            )
            .unwrap();
        }

        // 查询期应在计满 17 后立刻早停跳过
        let idx = CodeIndex::new();
        let g_query = idx.get(d.path());
        assert!(g_query.find_by_name("large_mod_fn_00").is_empty());
        let diag = idx
            .last_stats(d.path())
            .and_then(|s| s.diagnostics)
            .expect("diagnostics");
        assert_eq!(diag.discover_fallback_dirs, 1);
        assert_eq!(
            diag.discover_fallback_files,
            UNINDEXED_SIBLING_FILE_LIMIT + 1,
            "查询期早停应在计数超过 16（即第 17 个文件）后立刻中断遍历: {diag:?}"
        );

        // 显式 `jeikcode init`（即使不带 --force）应放开仓内新目录并完整收录这 25 个文件
        let report = init_workspace_index(d.path(), false, &|_| {}).expect("incremental init");
        assert_eq!(report.reparsed, 25);
        let idx2 = CodeIndex::new();
        let g_after = idx2.get(d.path());
        assert!(!g_after.find_by_name("large_mod_fn_24").is_empty());
    }

    #[test]
    fn batch_parallel_graph_patch_resolves_cross_file_calls_both_directions() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.rs");
        let b = d.path().join("b.rs");
        std::fs::write(&a, "pub fn fn_a() {}\n").unwrap();
        std::fs::write(&b, "pub fn fn_b() {}\n").unwrap();
        init_workspace_index(d.path(), false, &|_| {}).expect("init");

        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&a, "pub fn fn_a() { crate::b::fn_b(); }\n").unwrap();
        std::fs::write(&b, "pub fn fn_b() { crate::a::fn_a(); }\n").unwrap();

        let idx = CodeIndex::new();
        let g = idx.get(d.path());
        let sym_a = g.find_by_name("fn_a").into_iter().next().expect("fn_a");
        let sym_b = g.find_by_name("fn_b").into_iter().next().expect("fn_b");
        assert!(
            g.callees(sym_a.id)
                .is_some_and(|edges| edges.iter().any(|e| e.to == sym_b.id)),
            "批量并行修补应建出 a -> b 调用边"
        );
        assert!(
            g.callees(sym_b.id)
                .is_some_and(|edges| edges.iter().any(|e| e.to == sym_a.id)),
            "批量并行修补应建出 b -> a 调用边"
        );
    }

    #[test]
    fn evict_idle_tiers_drops_derived_then_graph_and_keeps_root_incremental() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.rs");
        std::fs::write(&a, "pub fn alpha() {}\n").unwrap();
        init_workspace_index(d.path(), false, &|_| {}).expect("init");

        let idx = CodeIndex::new();
        let _ = idx.get(d.path());
        let _ = idx.get_idf_stats(d.path());
        assert!(idx.get_idf_stats(d.path()).is_some());

        // 模拟超过第一档 TTL 但未到第二档 TTL：仅卸载派生索引，图谱仍在内存。
        // 避免使用 `Instant::now() - Duration`（刚开机的 Windows CI VM 运行时间不足 11 分钟会下溢 panic）。
        std::thread::sleep(Duration::from_millis(50));
        let (t1, t2) = idx.evict_idle_tiers(Duration::from_millis(10), Duration::from_secs(60));
        assert!(t1 && !t2);
        {
            let g = idx.inner.lock().unwrap();
            assert!(g.idf_stats.is_none());
            assert!(g.dirindex.is_none());
            assert!(g.candidate_index.is_none());
            assert!(g.graph.is_some());
            assert!(!g.units.is_empty());
        }

        // 模拟超过第二档 TTL：卸载图谱与 units，保留 root 与 walk_fp。
        let (_t1, t2) = idx.evict_idle_tiers(Duration::from_millis(10), Duration::from_millis(10));
        assert!(t2);
        let root_after;
        let fp_after;
        {
            let g = idx.inner.lock().unwrap();
            assert!(g.graph.is_none());
            assert!(g.units.is_empty());
            root_after = g.root.clone();
            fp_after = g.walk_fp;
        }
        assert!(root_after.is_some());
        assert_ne!(fp_after, 0);

        // 休眠期间触发单文件变更：跳过残缺写入，保留 SQLite `file_units`/`graph_meta` 一致。
        std::fs::write(&a, "pub fn alpha() {}\npub fn beta() {}\n").unwrap();
        assert!(!idx.update_single_file(&a, None));
        {
            let g = idx.inner.lock().unwrap();
            assert!(g.graph.is_none());
            assert!(g.units.is_empty());
        }

        // 再次查询时应直接从 SQLite 增量载入并看见新增符号 `beta`。
        let reloaded = idx.get(d.path());
        assert!(!reloaded.find_by_name("beta").is_empty());
    }

    #[test]
    fn full_scope_root_path_reuses_warm_restat_ttl() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "pub fn alpha() {}\n").unwrap();
        init_workspace_index(d.path(), false, &|_| {}).expect("init");

        let root = super::super::canonical(d.path());
        let idx = CodeIndex::new();
        let _ = idx.get_scoped(&root, Some(&root));
        // 第一次冷载入后尚未建立 warm full-restat 时间戳；再调一次以 Some(&root) 走热路径。
        let _ = idx.get_scoped(&root, Some(&root));
        let warm_ts = {
            let g = idx.inner.lock().unwrap();
            g.last_full_restat_ok
                .expect("Some(&root) must populate last_full_restat_ok")
        };
        // TTL 内再次以 Some(&root) 查询应直接命中复用，不刷新时间戳。
        let _ = idx.get_scoped(&root, Some(&root));
        let warm_ts_after = idx.inner.lock().unwrap().last_full_restat_ok.unwrap();
        assert_eq!(warm_ts, warm_ts_after);

        // 编辑失效通知应无锁递增 restat_epoch 并清空冷却时间戳。
        let epoch_before = idx.restat_epoch.load(std::sync::atomic::Ordering::Acquire);
        idx.invalidate_warm_restat();
        assert_eq!(
            idx.restat_epoch.load(std::sync::atomic::Ordering::Acquire),
            epoch_before + 1
        );
        assert!(idx.inner.lock().unwrap().last_full_restat_ok.is_none());
    }

    #[test]
    fn graph_dirty_flag_forces_recompose_from_file_units_on_cold_load() {
        let dir = tempfile::tempdir().unwrap();
        let root = super::super::canonical(dir.path());
        let db = super::super::index_db::IndexDb::open_shared(&root).unwrap();
        let f = root.join("vite.config.ts");
        let unit = FileUnit {
            mtime_ns: 10_000_000_000,
            len: 100,
            nodes: vec![SymbolNode {
                id: CodeGraph::make_id(&f, "proxy", 5),
                name: "proxy".into(),
                kind: SymbolKind::ConfigProperty,
                visibility: Visibility::Public,
                file: Arc::from(f.as_path()),
                start_line: 5,
                end_line: 8,
                ..Default::default()
            }],
            calls: Vec::new(),
            parse_failed: false,
        };
        let mut stale_graph = CodeGraph::new();
        stale_graph.file_mtimes.insert(f.clone(), 10);
        // 故意不放 proxy 符号进 stale_graph，模拟增量 patch 跳过 save_graph_only 后的旧快照。
        stale_graph.add_symbol(SymbolNode {
            id: 999,
            name: "other".into(),
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file: Arc::from(root.join("other.ts").as_path()),
            start_line: 1,
            end_line: 2,
            ..Default::default()
        });
        db.save_graph_only(1, &stale_graph).unwrap();
        assert!(!db.is_graph_dirty());
        persist_units_incremental(&root, &[(f.clone(), unit)], &[]);
        db.set_graph_dirty(true).unwrap();
        assert!(db.is_graph_dirty());

        // 冷加载必须跳过 stale_graph 并加载完整 units（headers_only = false）以便重合成。
        let loaded = load_disk_cache(&root).expect("must load from units");
        assert!(!loaded.headers_only);
        assert_eq!(loaded.graph.node_count(), 0);
        assert_eq!(loaded.units.get(&f).unwrap().nodes.len(), 1);
        super::super::index_db::IndexDb::drop_shared(&root);
    }
}
