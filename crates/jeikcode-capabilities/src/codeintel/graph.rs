//! Cross-file code graph: symbol nodes + call edges, with BFS traversal. Ported from
//! production `graph/mod.rs` (the model + traversal the 5 graph tools need; persistence,
//! incremental remove_file, and the summary helpers are omitted — not used here).
//!
//! EDGE CONVENTION (load-bearing, from production): `edges_out[from]` holds `Edge{to:
//! callee}` (forward); `edges_in[to]` holds `Edge{to: from}` — i.e. in the reverse map
//! the `to` field stores the SOURCE (caller). Do not "fix" this.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod arc_str_serde {
    use super::*;
    pub fn serialize<S: Serializer>(val: &Arc<str>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(val)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<str>, D::Error> {
        let raw = String::deserialize(d)?;
        Ok(Arc::from(raw.as_str()))
    }
}

mod arc_path_serde {
    use super::*;
    pub fn serialize<S: Serializer>(val: &Arc<Path>, s: S) -> Result<S::Ok, S::Error> {
        val.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<Path>, D::Error> {
        let raw = PathBuf::deserialize(d)?;
        Ok(Arc::from(raw.as_path()))
    }
}

pub type SymbolId = u64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SymbolKind {
    Function,
    Method,
    Struct,
    Class,
    Trait,
    Interface,
    Enum,
    Constant,
    Variable,
    Property,
    Module,
    Import,
    TypeAlias,
    RouteEndpoint,
    SqlStatement,
    ConfigProperty,
    PluginDeclaration,
    Middleware,
    UiElement,
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Visibility {
    Public,
    Private,
    Protected,
    Internal,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommentScope {
    BranchInline { branch_kind: String },
    Docstring,
    MethodHeader,
    PropertyDoc,
    PlainInline,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StructuredComment {
    pub text: Box<str>,
    pub scope: CommentScope,
    pub line: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SqlPredicate {
    pub raw_clause: Box<str>,
    pub target_fields: Box<[Box<str>]>,
    pub line: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AstMetrics {
    #[serde(default)]
    pub cyclomatic_complexity: usize,
    #[serde(default)]
    pub branch_count: usize,
    #[serde(default)]
    pub has_sql_or_qs: bool,
    #[serde(default)]
    pub is_pure_dto: bool,
    #[serde(default)]
    pub is_active_logic: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SymbolNode {
    pub id: SymbolId,
    /// `Arc<str>` 与 `CodeGraph::by_name` 共享同一份堆分配，并保持 `bincode` 与 `String` 完全一致。
    #[serde(with = "arc_str_serde")]
    pub name: Arc<str>,
    pub kind: SymbolKind,
    pub visibility: Visibility,
    /// `Arc<Path>` 在同文件符号间共享路径分配，并保持 `bincode` 与 `PathBuf` 完全一致。
    #[serde(with = "arc_path_serde")]
    pub file: Arc<Path>,
    pub start_line: usize,
    pub end_line: usize,
    pub signature: Option<Box<str>>,
    #[serde(default)]
    pub docstring: Option<Box<str>>,
    #[serde(default)]
    pub inline_comments: Box<[Box<str>]>,
    #[serde(default)]
    pub comments: Box<[StructuredComment]>,
    #[serde(default)]
    pub sql_predicates: Box<[SqlPredicate]>,
    #[serde(default)]
    pub string_literals: Box<[Box<str>]>,
    #[serde(default)]
    pub metrics: AstMetrics,
}

impl Default for SymbolNode {
    fn default() -> Self {
        Self {
            id: 0,
            name: Arc::from(""),
            kind: SymbolKind::Other("unknown".to_string()),
            visibility: Visibility::Unknown,
            file: Arc::from(Path::new("")),
            start_line: 0,
            end_line: 0,
            signature: None,
            docstring: None,
            inline_comments: Box::new([]),
            comments: Box::new([]),
            sql_predicates: Box::new([]),
            string_literals: Box::new([]),
            metrics: AstMetrics::default(),
        }
    }
}

impl SymbolNode {
    pub fn new(
        id: SymbolId,
        name: String,
        kind: SymbolKind,
        visibility: Visibility,
        file: PathBuf,
        start_line: usize,
        end_line: usize,
    ) -> Self {
        Self {
            id,
            name: Arc::from(name.as_str()),
            kind,
            visibility,
            file: Arc::from(file.as_path()),
            start_line,
            end_line,
            signature: None,
            docstring: None,
            inline_comments: Box::new([]),
            comments: Box::new([]),
            sql_predicates: Box::new([]),
            string_literals: Box::new([]),
            metrics: AstMetrics::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EdgeKind {
    Calls,
    Imports,
    Inherits,
    Implements,
    References,
    HttpDispatches,
    MapperBinds,
    ConfigBinds,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Edge {
    pub to: SymbolId,
    pub kind: EdgeKind,
    pub line: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TextSpan {
    off: u32,
    len: u32,
}

const NONE_SPAN: TextSpan = TextSpan {
    off: u32::MAX,
    len: 0,
};
const EMPTY_SPAN: TextSpan = TextSpan { off: 0, len: 0 };

impl TextSpan {
    #[inline]
    fn is_none(self) -> bool {
        self.off == u32::MAX
    }
}

#[derive(Clone, Debug)]
struct CompactComment {
    text: TextSpan,
    scope: CommentScope,
    line: usize,
}

#[derive(Clone, Debug)]
struct CompactSql {
    raw_clause: TextSpan,
    target_fields: (u32, u32),
    line: usize,
}

#[derive(Clone, Copy, Debug, Default)]
struct NodeTextEntry {
    sig: TextSpan,
    doc: TextSpan,
    comments: (u32, u32),
    literals: (u32, u32),
    sqls: (u32, u32),
}

/// Contiguous text arena storing compacted `SymbolNode` strings (signatures,
/// docstrings, comments, string literals, SQL predicates) with `dead_bytes`
/// compaction to avoid ~100k–200k tiny `Box<str>` heap allocations.
#[derive(Clone, Debug, Default)]
struct GraphTextStore {
    active: bool,
    arena: String,
    dead_bytes: usize,
    by_node: HashMap<SymbolId, NodeTextEntry>,
    comments: Vec<CompactComment>,
    literals: Vec<TextSpan>,
    sqls: Vec<CompactSql>,
    sql_fields: Vec<TextSpan>,
}

impl GraphTextStore {
    fn push_str(&mut self, s: &str) -> TextSpan {
        if s.is_empty() {
            return EMPTY_SPAN;
        }
        assert!(
            self.arena.len().saturating_add(s.len()) <= (u32::MAX - 1) as usize,
            "GraphTextStore arena exceeds u32 offset limit"
        );
        let off = self.arena.len() as u32;
        self.arena.push_str(s);
        TextSpan {
            off,
            len: s.len() as u32,
        }
    }

    #[inline]
    fn get_str(&self, span: TextSpan) -> &str {
        if span.len == 0 || span.is_none() {
            ""
        } else {
            let start = span.off as usize;
            let end = start + span.len as usize;
            &self.arena[start..end]
        }
    }

    #[inline]
    fn get_opt(&self, span: TextSpan) -> Option<&str> {
        if span.is_none() {
            None
        } else {
            Some(self.get_str(span))
        }
    }

    fn has_inline_text(node: &SymbolNode) -> bool {
        node.signature.is_some()
            || node.docstring.is_some()
            || !node.comments.is_empty()
            || !node.string_literals.is_empty()
            || !node.sql_predicates.is_empty()
    }

    fn entry_live_bytes(&self, entry: &NodeTextEntry) -> usize {
        let mut bytes = 0usize;
        if !entry.sig.is_none() {
            bytes = bytes.saturating_add(entry.sig.len as usize);
        }
        if !entry.doc.is_none() {
            bytes = bytes.saturating_add(entry.doc.len as usize);
        }
        let (c0, cn) = (entry.comments.0 as usize, entry.comments.1 as usize);
        for c in &self.comments[c0..c0 + cn] {
            bytes = bytes.saturating_add(c.text.len as usize);
        }
        let (l0, ln) = (entry.literals.0 as usize, entry.literals.1 as usize);
        for l in &self.literals[l0..l0 + ln] {
            bytes = bytes.saturating_add(l.len as usize);
        }
        let (s0, sn) = (entry.sqls.0 as usize, entry.sqls.1 as usize);
        for sql in &self.sqls[s0..s0 + sn] {
            bytes = bytes.saturating_add(sql.raw_clause.len as usize);
            let (f0, fn_) = (sql.target_fields.0 as usize, sql.target_fields.1 as usize);
            for f in &self.sql_fields[f0..f0 + fn_] {
                bytes = bytes.saturating_add(f.len as usize);
            }
        }
        bytes
    }

    fn remove_node(&mut self, id: SymbolId) {
        if let Some(entry) = self.by_node.remove(&id) {
            self.dead_bytes = self
                .dead_bytes
                .saturating_add(self.entry_live_bytes(&entry));
            if self.should_compact() {
                self.compact();
            }
        }
    }

    fn should_compact(&self) -> bool {
        self.dead_bytes > 4 * 1024 * 1024 && self.dead_bytes.saturating_mul(4) > self.arena.len()
    }

    fn pack_node(&mut self, node: &mut SymbolNode) {
        self.remove_node(node.id);
        if !Self::has_inline_text(node) {
            return;
        }
        let sig = match node.signature.take() {
            Some(s) => self.push_str(&s),
            None => NONE_SPAN,
        };
        let doc = match node.docstring.take() {
            Some(s) => self.push_str(&s),
            None => NONE_SPAN,
        };
        let comments = if node.comments.is_empty() {
            (0, 0)
        } else {
            let start = self.comments.len() as u32;
            let raw = std::mem::take(&mut node.comments);
            for c in raw.into_vec() {
                let text = self.push_str(&c.text);
                self.comments.push(CompactComment {
                    text,
                    scope: c.scope,
                    line: c.line,
                });
            }
            (start, self.comments.len() as u32 - start)
        };
        let literals = if node.string_literals.is_empty() {
            (0, 0)
        } else {
            let start = self.literals.len() as u32;
            let raw = std::mem::take(&mut node.string_literals);
            for lit in raw.into_vec() {
                let span = self.push_str(&lit);
                self.literals.push(span);
            }
            (start, self.literals.len() as u32 - start)
        };
        let sqls = if node.sql_predicates.is_empty() {
            (0, 0)
        } else {
            let start = self.sqls.len() as u32;
            let raw = std::mem::take(&mut node.sql_predicates);
            for sql in raw.into_vec() {
                let raw_clause = self.push_str(&sql.raw_clause);
                let f_start = self.sql_fields.len() as u32;
                for field in sql.target_fields.into_vec() {
                    let f_span = self.push_str(&field);
                    self.sql_fields.push(f_span);
                }
                let f_len = self.sql_fields.len() as u32 - f_start;
                self.sqls.push(CompactSql {
                    raw_clause,
                    target_fields: (f_start, f_len),
                    line: sql.line,
                });
            }
            (start, self.sqls.len() as u32 - start)
        };
        self.by_node.insert(
            node.id,
            NodeTextEntry {
                sig,
                doc,
                comments,
                literals,
                sqls,
            },
        );
    }

    fn compact(&mut self) {
        let live_bytes = self.arena.len().saturating_sub(self.dead_bytes);
        let mut new_arena = String::with_capacity(live_bytes);
        let mut new_comments = Vec::with_capacity(self.comments.len());
        let mut new_literals = Vec::with_capacity(self.literals.len());
        let mut new_sqls = Vec::with_capacity(self.sqls.len());
        let mut new_sql_fields = Vec::with_capacity(self.sql_fields.len());
        let mut copy_span = |old_arena: &str, span: TextSpan| -> TextSpan {
            if span.is_none() || span.len == 0 {
                return span;
            }
            let off = new_arena.len() as u32;
            let start = span.off as usize;
            let end = start + span.len as usize;
            new_arena.push_str(&old_arena[start..end]);
            TextSpan { off, len: span.len }
        };
        for entry in self.by_node.values_mut() {
            entry.sig = copy_span(&self.arena, entry.sig);
            entry.doc = copy_span(&self.arena, entry.doc);
            if entry.comments.1 > 0 {
                let c0 = entry.comments.0 as usize;
                let cn = entry.comments.1 as usize;
                let ns = new_comments.len() as u32;
                for c in &self.comments[c0..c0 + cn] {
                    new_comments.push(CompactComment {
                        text: copy_span(&self.arena, c.text),
                        scope: c.scope.clone(),
                        line: c.line,
                    });
                }
                entry.comments = (ns, cn as u32);
            }
            if entry.literals.1 > 0 {
                let l0 = entry.literals.0 as usize;
                let ln = entry.literals.1 as usize;
                let ns = new_literals.len() as u32;
                for &lit in &self.literals[l0..l0 + ln] {
                    new_literals.push(copy_span(&self.arena, lit));
                }
                entry.literals = (ns, ln as u32);
            }
            if entry.sqls.1 > 0 {
                let s0 = entry.sqls.0 as usize;
                let sn = entry.sqls.1 as usize;
                let ns = new_sqls.len() as u32;
                for sql in &self.sqls[s0..s0 + sn] {
                    let raw_clause = copy_span(&self.arena, sql.raw_clause);
                    let f0 = sql.target_fields.0 as usize;
                    let fn_ = sql.target_fields.1 as usize;
                    let nf = new_sql_fields.len() as u32;
                    for &f in &self.sql_fields[f0..f0 + fn_] {
                        new_sql_fields.push(copy_span(&self.arena, f));
                    }
                    new_sqls.push(CompactSql {
                        raw_clause,
                        target_fields: (nf, fn_ as u32),
                        line: sql.line,
                    });
                }
                entry.sqls = (ns, sn as u32);
            }
        }
        new_arena.shrink_to_fit();
        new_comments.shrink_to_fit();
        new_literals.shrink_to_fit();
        new_sqls.shrink_to_fit();
        new_sql_fields.shrink_to_fit();
        self.arena = new_arena;
        self.dead_bytes = 0;
        self.comments = new_comments;
        self.literals = new_literals;
        self.sqls = new_sqls;
        self.sql_fields = new_sql_fields;
        self.by_node.shrink_to_fit();
    }

    fn shrink_to_fit(&mut self) {
        if self.should_compact() {
            self.compact();
        } else {
            self.arena.shrink_to_fit();
            self.by_node.shrink_to_fit();
            self.comments.shrink_to_fit();
            self.literals.shrink_to_fit();
            self.sqls.shrink_to_fit();
            self.sql_fields.shrink_to_fit();
        }
    }

    fn materialize_node(&self, node: &SymbolNode) -> SymbolNode {
        let Some(entry) = self.by_node.get(&node.id) else {
            return node.clone();
        };
        let mut out = node.clone();
        if out.signature.is_none() {
            out.signature = self.get_opt(entry.sig).map(Into::into);
        }
        if out.docstring.is_none() {
            out.docstring = self.get_opt(entry.doc).map(Into::into);
        }
        if out.comments.is_empty() && entry.comments.1 > 0 {
            let (c0, cn) = (entry.comments.0 as usize, entry.comments.1 as usize);
            out.comments = self.comments[c0..c0 + cn]
                .iter()
                .map(|c| StructuredComment {
                    text: self.get_str(c.text).into(),
                    scope: c.scope.clone(),
                    line: c.line,
                })
                .collect();
        }
        if out.string_literals.is_empty() && entry.literals.1 > 0 {
            let (l0, ln) = (entry.literals.0 as usize, entry.literals.1 as usize);
            out.string_literals = self.literals[l0..l0 + ln]
                .iter()
                .map(|&span| self.get_str(span).into())
                .collect();
        }
        if out.sql_predicates.is_empty() && entry.sqls.1 > 0 {
            let (s0, sn) = (entry.sqls.0 as usize, entry.sqls.1 as usize);
            out.sql_predicates = self.sqls[s0..s0 + sn]
                .iter()
                .map(|sql| {
                    let (f0, fn_) = (sql.target_fields.0 as usize, sql.target_fields.1 as usize);
                    let target_fields = self.sql_fields[f0..f0 + fn_]
                        .iter()
                        .map(|&f| self.get_str(f).into())
                        .collect();
                    SqlPredicate {
                        raw_clause: self.get_str(sql.raw_clause).into(),
                        target_fields,
                        line: sql.line,
                    }
                })
                .collect();
        }
        out
    }

    fn approx_bytes(&self) -> u64 {
        (self.arena.capacity()
            + self.comments.capacity() * std::mem::size_of::<CompactComment>()
            + self.literals.capacity() * std::mem::size_of::<TextSpan>()
            + self.sqls.capacity() * std::mem::size_of::<CompactSql>()
            + self.sql_fields.capacity() * std::mem::size_of::<TextSpan>()
            + self.by_node.capacity()
                * (std::mem::size_of::<SymbolId>() + std::mem::size_of::<NodeTextEntry>() + 8))
            as u64
    }
}

/// Read-only CSR adjacency storage replacing ~50k–100k per-symbol `Vec<Edge>` heap allocations
/// with a single contiguous `Box<[Edge]>` slice. Unpacks lazily on incremental mutation.
#[derive(Clone, Debug, Default)]
struct CompactEdges {
    ranges: HashMap<SymbolId, (u32, u32)>,
    data: Box<[Edge]>,
}

impl CompactEdges {
    fn pack(map: &mut HashMap<SymbolId, Vec<Edge>>) -> Self {
        let total: usize = map.values().map(Vec::len).sum();
        assert!(total <= u32::MAX as usize, "CompactEdges exceeds u32 limit");
        let mut ranges = HashMap::with_capacity(map.len());
        let mut data = Vec::with_capacity(total);
        for (id, edges) in map.drain() {
            if edges.is_empty() {
                continue;
            }
            let start = data.len() as u32;
            let len = edges.len() as u32;
            data.extend(edges);
            ranges.insert(id, (start, len));
        }
        map.shrink_to_fit();
        ranges.shrink_to_fit();
        Self {
            ranges,
            data: data.into_boxed_slice(),
        }
    }

    fn unpack(self, out: &mut HashMap<SymbolId, Vec<Edge>>) {
        out.reserve(self.ranges.len());
        for (id, (start, len)) in self.ranges {
            let s = start as usize;
            let e = s + len as usize;
            out.insert(id, self.data[s..e].to_vec());
        }
    }

    #[inline]
    fn get(&self, id: SymbolId) -> Option<&[Edge]> {
        let &(start, len) = self.ranges.get(&id)?;
        let s = start as usize;
        Some(&self.data[s..s + len as usize])
    }

    fn to_map(&self) -> HashMap<SymbolId, Vec<Edge>> {
        let mut out = HashMap::with_capacity(self.ranges.len());
        for (&id, &(start, len)) in &self.ranges {
            let s = start as usize;
            let e = s + len as usize;
            out.insert(id, self.data[s..e].to_vec());
        }
        out
    }
}

#[derive(Clone, Debug, Default)]
pub struct CodeGraph {
    pub nodes: HashMap<SymbolId, SymbolNode>,
    pub edges_out: HashMap<SymbolId, Vec<Edge>>,
    pub edges_in: HashMap<SymbolId, Vec<Edge>>,
    pub file_symbols: HashMap<PathBuf, Vec<SymbolId>>,
    pub file_mtimes: HashMap<PathBuf, u64>,
    /// name → symbol ids. Derivable from `nodes`; `#[serde(skip)]` keeps it out of any
    /// serialized form, so `rebuild_name_index` must be called after a deserialize.
    /// Lets `find_by_name` be O(candidates) instead of an O(nodes) scan.
    pub by_name: HashMap<Arc<str>, Vec<SymbolId>>,
    compact_edges_out: Option<CompactEdges>,
    compact_edges_in: Option<CompactEdges>,
    compact_text: GraphTextStore,
}

#[derive(Serialize, Deserialize)]
struct CodeGraphWire {
    nodes: HashMap<SymbolId, SymbolNode>,
    edges_out: HashMap<SymbolId, Vec<Edge>>,
    edges_in: HashMap<SymbolId, Vec<Edge>>,
    file_symbols: HashMap<PathBuf, Vec<SymbolId>>,
    file_mtimes: HashMap<PathBuf, u64>,
}

impl Serialize for CodeGraph {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let nodes = if self.compact_text.by_node.is_empty() {
            std::borrow::Cow::Borrowed(&self.nodes)
        } else {
            let mut materialized = HashMap::with_capacity(self.nodes.len());
            for (&id, node) in &self.nodes {
                materialized.insert(id, self.compact_text.materialize_node(node));
            }
            std::borrow::Cow::Owned(materialized)
        };
        let edges_out = match &self.compact_edges_out {
            Some(c) => std::borrow::Cow::Owned(c.to_map()),
            None => std::borrow::Cow::Borrowed(&self.edges_out),
        };
        let edges_in = match &self.compact_edges_in {
            Some(c) => std::borrow::Cow::Owned(c.to_map()),
            None => std::borrow::Cow::Borrowed(&self.edges_in),
        };
        #[derive(Serialize)]
        struct CodeGraphWireRef<'a> {
            nodes: &'a HashMap<SymbolId, SymbolNode>,
            edges_out: &'a HashMap<SymbolId, Vec<Edge>>,
            edges_in: &'a HashMap<SymbolId, Vec<Edge>>,
            file_symbols: &'a HashMap<PathBuf, Vec<SymbolId>>,
            file_mtimes: &'a HashMap<PathBuf, u64>,
        }
        CodeGraphWireRef {
            nodes: &nodes,
            edges_out: &edges_out,
            edges_in: &edges_in,
            file_symbols: &self.file_symbols,
            file_mtimes: &self.file_mtimes,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for CodeGraph {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = CodeGraphWire::deserialize(deserializer)?;
        Ok(Self {
            nodes: wire.nodes,
            edges_out: wire.edges_out,
            edges_in: wire.edges_in,
            file_symbols: wire.file_symbols,
            file_mtimes: wire.file_mtimes,
            by_name: HashMap::new(),
            compact_edges_out: None,
            compact_edges_in: None,
            compact_text: GraphTextStore::default(),
        })
    }
}

impl CodeGraph {
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure_mutable_edges(&mut self) {
        if let Some(compact) = self.compact_edges_out.take() {
            compact.unpack(&mut self.edges_out);
        }
        if let Some(compact) = self.compact_edges_in.take() {
            compact.unpack(&mut self.edges_in);
        }
    }

    /// Release excess HashMap/Vec capacities, deduplicate legacy inline comments,
    /// intern per-file `Arc<Path>`, pack symbol text into a contiguous arena, and
    /// pack adjacency lists into CSR slices.
    pub fn shrink_to_fit(&mut self) {
        self.nodes.shrink_to_fit();
        for v in self.file_symbols.values_mut() {
            v.shrink_to_fit();
        }
        self.file_symbols.shrink_to_fit();
        self.file_mtimes.shrink_to_fit();
        for v in self.by_name.values_mut() {
            v.shrink_to_fit();
        }
        self.by_name.shrink_to_fit();

        let mut path_pool: HashMap<PathBuf, Arc<Path>> =
            HashMap::with_capacity(self.file_symbols.len());
        self.compact_text.active = true;
        for node in self.nodes.values_mut() {
            if let Some(shared) = path_pool.get(node.file.as_ref()) {
                if !Arc::ptr_eq(&node.file, shared) {
                    node.file = Arc::clone(shared);
                }
            } else {
                path_pool.insert(node.file.to_path_buf(), Arc::clone(&node.file));
            }
            // 旧版 SQLite 快照同时把行内注释双写进 `inline_comments` 与 `comments`，
            // 加载/收缩时剔除已在 `comments` 中的重复文本（零召回损失，兼容 bincode）。
            if !node.comments.is_empty() && !node.inline_comments.is_empty() {
                let kept: Vec<Box<str>> = node
                    .inline_comments
                    .iter()
                    .filter(|ic| !node.comments.iter().any(|sc| sc.text == **ic))
                    .cloned()
                    .collect();
                if kept.len() != node.inline_comments.len() {
                    node.inline_comments = kept.into_boxed_slice();
                }
            }
            if GraphTextStore::has_inline_text(node) {
                self.compact_text.pack_node(node);
            }
        }
        self.compact_text.shrink_to_fit();

        if !self.edges_out.is_empty() && self.compact_edges_out.is_none() {
            self.compact_edges_out = Some(CompactEdges::pack(&mut self.edges_out));
        } else {
            for v in self.edges_out.values_mut() {
                v.shrink_to_fit();
            }
            self.edges_out.shrink_to_fit();
        }
        if !self.edges_in.is_empty() && self.compact_edges_in.is_none() {
            self.compact_edges_in = Some(CompactEdges::pack(&mut self.edges_in));
        } else {
            for v in self.edges_in.values_mut() {
                v.shrink_to_fit();
            }
            self.edges_in.shrink_to_fit();
        }
    }

    #[inline]
    pub fn node_signature<'a>(&'a self, node: &'a SymbolNode) -> Option<&'a str> {
        if let Some(s) = node.signature.as_deref() {
            return Some(s);
        }
        self.compact_text
            .by_node
            .get(&node.id)
            .and_then(|e| self.compact_text.get_opt(e.sig))
    }

    #[inline]
    pub fn node_docstring<'a>(&'a self, node: &'a SymbolNode) -> Option<&'a str> {
        if let Some(s) = node.docstring.as_deref() {
            return Some(s);
        }
        self.compact_text
            .by_node
            .get(&node.id)
            .and_then(|e| self.compact_text.get_opt(e.doc))
    }

    pub fn for_each_node_comment(
        &self,
        node: &SymbolNode,
        mut f: impl FnMut(&str, &CommentScope, usize),
    ) {
        if !node.comments.is_empty() {
            for c in &node.comments {
                f(&c.text, &c.scope, c.line);
            }
            return;
        }
        if let Some(entry) = self.compact_text.by_node.get(&node.id) {
            let (c0, cn) = (entry.comments.0 as usize, entry.comments.1 as usize);
            for c in &self.compact_text.comments[c0..c0 + cn] {
                f(self.compact_text.get_str(c.text), &c.scope, c.line);
            }
        }
    }

    pub fn for_each_node_literal(&self, node: &SymbolNode, mut f: impl FnMut(&str)) {
        if !node.string_literals.is_empty() {
            for lit in &node.string_literals {
                f(lit);
            }
            return;
        }
        if let Some(entry) = self.compact_text.by_node.get(&node.id) {
            let (l0, ln) = (entry.literals.0 as usize, entry.literals.1 as usize);
            for &span in &self.compact_text.literals[l0..l0 + ln] {
                f(self.compact_text.get_str(span));
            }
        }
    }

    pub fn for_each_node_sql(
        &self,
        node: &SymbolNode,
        mut f: impl FnMut(&str, &mut dyn Iterator<Item = &str>),
    ) {
        if !node.sql_predicates.is_empty() {
            for sql in &node.sql_predicates {
                let mut iter = sql.target_fields.iter().map(|s| s.as_ref());
                f(&sql.raw_clause, &mut iter);
            }
            return;
        }
        if let Some(entry) = self.compact_text.by_node.get(&node.id) {
            let (s0, sn) = (entry.sqls.0 as usize, entry.sqls.1 as usize);
            for sql in &self.compact_text.sqls[s0..s0 + sn] {
                let (f0, fn_) = (sql.target_fields.0 as usize, sql.target_fields.1 as usize);
                let mut iter = self.compact_text.sql_fields[f0..f0 + fn_]
                    .iter()
                    .map(|&span| self.compact_text.get_str(span));
                f(self.compact_text.get_str(sql.raw_clause), &mut iter);
            }
        }
    }

    pub fn edges_out_count(&self) -> usize {
        self.compact_edges_out.as_ref().map_or_else(
            || self.edges_out.values().map(Vec::len).sum(),
            |c| c.data.len(),
        )
    }

    pub fn edges_in_count(&self) -> usize {
        self.compact_edges_in.as_ref().map_or_else(
            || self.edges_in.values().map(Vec::len).sum(),
            |c| c.data.len(),
        )
    }

    pub fn edges_cap_bytes(&self) -> u64 {
        let out_edges = self.compact_edges_out.as_ref().map_or_else(
            || self.edges_out.values().map(Vec::capacity).sum(),
            |c| c.data.len(),
        );
        let in_edges = self.compact_edges_in.as_ref().map_or_else(
            || self.edges_in.values().map(Vec::capacity).sum(),
            |c| c.data.len(),
        );
        ((out_edges + in_edges) * std::mem::size_of::<Edge>()) as u64
    }

    pub fn edge_map_capacity(&self) -> usize {
        let out_cap = self
            .compact_edges_out
            .as_ref()
            .map_or_else(|| self.edges_out.capacity(), |c| c.ranges.capacity());
        let in_cap = self
            .compact_edges_in
            .as_ref()
            .map_or_else(|| self.edges_in.capacity(), |c| c.ranges.capacity());
        out_cap + in_cap
    }

    pub fn compact_text_stats(&self) -> (usize, usize, usize, u64) {
        (
            self.compact_text.arena.len(),
            self.compact_text.dead_bytes,
            self.compact_text.by_node.len(),
            self.compact_text.approx_bytes(),
        )
    }

    pub fn compact_node_stats_add(
        &self,
        node: &SymbolNode,
    ) -> (u64, usize, u64, usize, u64, usize, u64) {
        let Some(entry) = self.compact_text.by_node.get(&node.id) else {
            return (0, 0, 0, 0, 0, 0, 0);
        };
        let mut sig_doc = 0u64;
        if node.signature.is_none() && !entry.sig.is_none() {
            sig_doc += entry.sig.len as u64;
        }
        if node.docstring.is_none() && !entry.doc.is_none() {
            sig_doc += entry.doc.len as u64;
        }
        let (mut c_bytes, mut c_cnt) = (0u64, 0usize);
        if node.comments.is_empty() && entry.comments.1 > 0 {
            let (c0, cn) = (entry.comments.0 as usize, entry.comments.1 as usize);
            c_cnt = cn;
            for c in &self.compact_text.comments[c0..c0 + cn] {
                c_bytes += c.text.len as u64;
                if let CommentScope::BranchInline { ref branch_kind } = c.scope {
                    c_bytes += branch_kind.capacity() as u64;
                }
            }
        }
        let (mut l_bytes, mut l_cnt) = (0u64, 0usize);
        if node.string_literals.is_empty() && entry.literals.1 > 0 {
            let (l0, ln) = (entry.literals.0 as usize, entry.literals.1 as usize);
            l_cnt = ln;
            for &s in &self.compact_text.literals[l0..l0 + ln] {
                l_bytes += s.len as u64;
            }
        }
        let (mut s_bytes, mut s_cnt) = (0u64, 0usize);
        if node.sql_predicates.is_empty() && entry.sqls.1 > 0 {
            let (s0, sn) = (entry.sqls.0 as usize, entry.sqls.1 as usize);
            s_cnt = sn;
            for sql in &self.compact_text.sqls[s0..s0 + sn] {
                s_bytes += sql.raw_clause.len as u64;
                let (f0, fn_) = (sql.target_fields.0 as usize, sql.target_fields.1 as usize);
                for &f in &self.compact_text.sql_fields[f0..f0 + fn_] {
                    s_bytes += f.len as u64;
                }
            }
        }
        (sig_doc, c_cnt, c_bytes, l_cnt, l_bytes, s_cnt, s_bytes)
    }

    /// Deterministic id from (file, name, start_line) — stable across runs.
    pub fn make_id(file: &Path, name: &str, start_line: usize) -> SymbolId {
        let mut h = DefaultHasher::new();
        file.hash(&mut h);
        name.hash(&mut h);
        start_line.hash(&mut h);
        h.finish()
    }

    pub fn add_symbol(&mut self, mut node: SymbolNode) {
        let id = node.id;
        let file = node.file.to_path_buf();
        if self.compact_text.active {
            self.compact_text.pack_node(&mut node);
        }
        self.by_name
            .entry(Arc::clone(&node.name))
            .or_default()
            .push(id);
        self.nodes.insert(id, node);
        self.file_symbols.entry(file).or_default().push(id);
    }

    pub fn add_edge(&mut self, from: SymbolId, edge: Edge) {
        self.ensure_mutable_edges();
        let to = edge.to;
        let kind = edge.kind.clone();
        let line = edge.line;
        self.edges_out.entry(from).or_default().push(edge);
        // reverse map stores the SOURCE in `to` (production convention).
        self.edges_in.entry(to).or_default().push(Edge {
            to: from,
            kind,
            line,
        });
    }

    pub fn node(&self, id: SymbolId) -> Option<&SymbolNode> {
        self.nodes.get(&id)
    }
    pub fn symbols_in_file(&self, file: &Path) -> Option<&Vec<SymbolId>> {
        if let Some(ids) = self.file_symbols.get(file) {
            return Some(ids);
        }
        let key = self.resolve_file_key(file)?;
        self.file_symbols.get(&key)
    }

    /// Locate the `file_symbols` key that refers to the same on-disk file,
    /// tolerating slash / drive-letter drift between the walker and editors.
    fn resolve_file_key(&self, file: &Path) -> Option<PathBuf> {
        if self.file_symbols.contains_key(file) {
            return Some(file.to_path_buf());
        }
        self.file_symbols
            .keys()
            .find(|k| paths_equivalent(k, file))
            .cloned()
    }
    pub fn callees(&self, id: SymbolId) -> Option<&[Edge]> {
        if let Some(compact) = &self.compact_edges_out {
            return compact.get(id);
        }
        self.edges_out.get(&id).map(Vec::as_slice)
    }
    pub fn callers(&self, id: SymbolId) -> Option<&[Edge]> {
        if let Some(compact) = &self.compact_edges_in {
            return compact.get(id);
        }
        self.edges_in.get(&id).map(Vec::as_slice)
    }
    pub fn find_by_name(&self, name: &str) -> Vec<&SymbolNode> {
        match self.by_name.get(name) {
            Some(ids) => ids.iter().filter_map(|id| self.nodes.get(id)).collect(),
            None => Vec::new(),
        }
    }

    /// Rebuild `by_name` from `nodes`. Call after constructing a graph by any path that
    /// bypasses `add_symbol` (e.g. a serde deserialize, which skips `by_name`).
    pub fn rebuild_name_index(&mut self) {
        self.by_name.clear();
        for (id, node) in &self.nodes {
            self.by_name
                .entry(Arc::clone(&node.name))
                .or_default()
                .push(*id);
        }
        self.by_name.shrink_to_fit();
    }

    pub fn remove_symbol(&mut self, id: SymbolId) {
        if let Some(node) = self.nodes.remove(&id) {
            self.compact_text.remove_node(id);
            self.ensure_mutable_edges();
            if let Some(ids) = self.by_name.get_mut(node.name.as_ref()) {
                ids.retain(|&x| x != id);
            }
            if let Some(ids) = self.file_symbols.get_mut(node.file.as_ref()) {
                ids.retain(|&x| x != id);
            }
            // remove outgoing edges from id
            if let Some(outs) = self.edges_out.remove(&id) {
                for edge in outs {
                    if let Some(ins) = self.edges_in.get_mut(&edge.to) {
                        ins.retain(|e| e.to != id);
                    }
                }
            }
            // remove incoming edges to id
            if let Some(ins) = self.edges_in.remove(&id) {
                for edge in ins {
                    if let Some(outs) = self.edges_out.get_mut(&edge.to) {
                        outs.retain(|e| e.to != id);
                    }
                }
            }
        }
    }

    pub fn remove_file(&mut self, file: &Path) {
        let key = self
            .resolve_file_key(file)
            .unwrap_or_else(|| file.to_path_buf());
        if let Some(ids) = self.file_symbols.get(&key).cloned() {
            for id in ids {
                self.remove_symbol(id);
            }
        }
        self.file_symbols.remove(&key);
        self.file_mtimes.remove(&key);
        if key != file {
            self.file_symbols.remove(file);
            self.file_mtimes.remove(file);
        }
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// BFS over incoming edges (who calls `id`), up to `max_depth`. Returns
    /// (caller_id, depth) pairs, deduped.
    pub fn trace_callers(&self, id: SymbolId, max_depth: usize) -> Vec<(SymbolId, usize)> {
        self.trace(id, max_depth, true)
    }
    /// BFS over outgoing edges (what `id` calls), up to `max_depth`.
    pub fn trace_callees(&self, id: SymbolId, max_depth: usize) -> Vec<(SymbolId, usize)> {
        self.trace(id, max_depth, false)
    }
    fn trace(&self, id: SymbolId, max_depth: usize, callers: bool) -> Vec<(SymbolId, usize)> {
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        let mut result = Vec::new();
        visited.insert(id);
        queue.push_back((id, 0usize));
        while let Some((cur, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            let edges = if callers {
                self.callers(cur)
            } else {
                self.callees(cur)
            };
            if let Some(edges) = edges {
                for e in edges {
                    if visited.insert(e.to) {
                        result.push((e.to, depth + 1));
                        queue.push_back((e.to, depth + 1));
                    }
                }
            }
        }
        result
    }

    /// Shortest forward call path `from → … → to` (BFS, ≤10 hops). Includes both ends.
    pub fn shortest_path(&self, from: SymbolId, to: SymbolId) -> Option<Vec<SymbolId>> {
        if from == to {
            return Some(vec![from]);
        }
        const MAX_HOPS: usize = 10;
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        let mut parent: HashMap<SymbolId, SymbolId> = HashMap::new();
        visited.insert(from);
        queue.push_back((from, 0usize));
        while let Some((cur, depth)) = queue.pop_front() {
            if depth >= MAX_HOPS {
                continue;
            }
            if let Some(edges) = self.callees(cur) {
                for e in edges {
                    if visited.insert(e.to) {
                        parent.insert(e.to, cur);
                        if e.to == to {
                            let mut path = vec![to];
                            let mut c = to;
                            while let Some(&p) = parent.get(&c) {
                                path.push(p);
                                c = p;
                            }
                            path.reverse();
                            return Some(path);
                        }
                        queue.push_back((e.to, depth + 1));
                    }
                }
            }
        }
        None
    }

    /// Files (other than `file`) whose symbols transitively call into `file`'s symbols.
    pub fn file_dependents(&self, file: &Path, max_depth: usize) -> Vec<PathBuf> {
        let fb = file.to_path_buf();
        let ids = match self.file_symbols.get(&fb) {
            Some(i) => i.clone(),
            None => return Vec::new(),
        };
        let mut deps = HashSet::new();
        for sid in ids {
            for (cid, _) in self.trace_callers(sid, max_depth) {
                if let Some(n) = self.node(cid) {
                    if n.file.as_ref() != fb {
                        deps.insert(n.file.to_path_buf());
                    }
                }
            }
        }
        deps.into_iter().collect()
    }

    /// Extract an architectural capability capsule summarizing top types, pipelines, and plugins in a file.
    pub fn file_capsule(&self, file: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut types = Vec::new();
        let mut pipelines = Vec::new();
        let mut plugins = Vec::new();
        let mut seen_types = HashSet::new();
        let mut seen_pipelines = HashSet::new();
        let mut seen_plugins = HashSet::new();

        if let Some(ids) = self.file_symbols.get(file) {
            for &id in ids {
                if let Some(node) = self.node(id) {
                    let key = (node.name.as_ref(), node.start_line);
                    match node.kind {
                        SymbolKind::Struct
                        | SymbolKind::Class
                        | SymbolKind::Trait
                        | SymbolKind::Interface
                        | SymbolKind::Enum => {
                            if seen_types.insert(key) {
                                types.push(format!("{}:L{}", node.name, node.start_line));
                            }
                        }
                        SymbolKind::Function
                        | SymbolKind::Method
                        | SymbolKind::Middleware
                        | SymbolKind::RouteEndpoint => {
                            if seen_pipelines.insert(key) {
                                pipelines.push(format!("{}:L{}", node.name, node.start_line));
                            }
                        }
                        SymbolKind::PluginDeclaration | SymbolKind::ConfigProperty => {
                            if seen_plugins.insert(key) {
                                plugins.push(format!("{}:L{}", node.name, node.start_line));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if !types.is_empty() {
            out.push(format!(
                "**Types/Traits**: {}",
                types.iter().take(6).cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        if !pipelines.is_empty() {
            out.push(format!(
                "**Pipelines/Methods**: {}",
                pipelines
                    .iter()
                    .take(8)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !plugins.is_empty() {
            out.push(format!(
                "**Plugins/Configs**: {}",
                plugins
                    .iter()
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        out
    }
}

/// Slash- and (on Windows) drive-letter-insensitive path equality so a graph
/// keyed by the walker (`E:\foo.rs`) still matches an editor path (`E:/foo.rs`).
fn paths_equivalent(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    normalize_path_cmp(a) == normalize_path_cmp(b)
}

fn normalize_path_cmp(p: &Path) -> String {
    let s = p.to_string_lossy();
    let stripped = s
        .strip_prefix(r"\\?\")
        .or_else(|| s.strip_prefix("//?/"))
        .unwrap_or(&s);
    let unified = stripped.replace('/', "\\");
    #[cfg(windows)]
    {
        unified.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        unified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn node(id: SymbolId, name: &str, file: &str) -> SymbolNode {
        SymbolNode::new(
            id,
            name.into(),
            SymbolKind::Function,
            Visibility::Unknown,
            PathBuf::from(file),
            1,
            2,
        )
    }

    // a → b → c
    fn chain() -> CodeGraph {
        let mut g = CodeGraph::new();
        g.add_symbol(node(1, "a", "a.rs"));
        g.add_symbol(node(2, "b", "b.rs"));
        g.add_symbol(node(3, "c", "c.rs"));
        g.add_edge(
            1,
            Edge {
                to: 2,
                kind: EdgeKind::Calls,
                line: 1,
            },
        );
        g.add_edge(
            2,
            Edge {
                to: 3,
                kind: EdgeKind::Calls,
                line: 1,
            },
        );
        g
    }

    #[test]
    fn callees_and_callers() {
        let g = chain();
        assert_eq!(g.callees(1).unwrap()[0].to, 2);
        assert_eq!(g.callers(3).unwrap()[0].to, 2); // reverse map stores source
    }

    #[test]
    fn trace_callees_depth() {
        let g = chain();
        let r = g.trace_callees(1, 5);
        let ids: Vec<SymbolId> = r.iter().map(|(id, _)| *id).collect();
        assert!(ids.contains(&2) && ids.contains(&3), "{ids:?}");
        // depth-limited: only direct callee
        let r1 = g.trace_callees(1, 1);
        assert_eq!(r1, vec![(2, 1)]);
    }

    #[test]
    fn trace_callers_reverse() {
        let g = chain();
        let r = g.trace_callers(3, 5);
        let ids: Vec<SymbolId> = r.iter().map(|(id, _)| *id).collect();
        assert!(ids.contains(&2) && ids.contains(&1), "{ids:?}");
    }

    #[test]
    fn shortest_path_chain() {
        let g = chain();
        assert_eq!(g.shortest_path(1, 3), Some(vec![1, 2, 3]));
        assert_eq!(g.shortest_path(3, 1), None);
        assert_eq!(g.shortest_path(2, 2), Some(vec![2]));
    }

    #[test]
    fn file_dependents_excludes_self() {
        let g = chain();
        let deps = g.file_dependents(&PathBuf::from("c.rs"), 5);
        assert!(deps.contains(&PathBuf::from("a.rs")));
        assert!(deps.contains(&PathBuf::from("b.rs")));
        assert!(!deps.contains(&PathBuf::from("c.rs")));
    }

    #[test]
    fn name_index_finds_all_same_named() {
        let mut g = CodeGraph::new();
        g.add_symbol(node(1, "dup", "a.rs"));
        g.add_symbol(node(2, "dup", "b.rs"));
        g.add_symbol(node(3, "other", "c.rs"));
        assert_eq!(g.find_by_name("dup").len(), 2, "both dup symbols found");
        assert_eq!(g.find_by_name("other").len(), 1);
        assert!(g.find_by_name("missing").is_empty());
    }

    #[test]
    fn rebuild_name_index_restores_lookup() {
        let mut g = CodeGraph::new();
        g.add_symbol(node(1, "dup", "a.rs"));
        g.add_symbol(node(2, "dup", "b.rs"));
        // Simulate a graph produced by a path that bypasses add_symbol (serde skips by_name).
        g.by_name.clear();
        assert!(
            g.find_by_name("dup").is_empty(),
            "empty index → lookup misses"
        );
        g.rebuild_name_index();
        assert_eq!(g.find_by_name("dup").len(), 2, "rebuild restores the index");
    }

    #[test]
    fn compact_symbol_node_bincode_wire_compatible_with_legacy_strings() {
        #[derive(Serialize)]
        struct LegacyComment {
            text: String,
            scope: CommentScope,
            line: usize,
        }
        #[derive(Serialize)]
        struct LegacySql {
            raw_clause: String,
            target_fields: Vec<String>,
            line: usize,
        }
        #[derive(Serialize)]
        struct LegacyNode {
            id: SymbolId,
            name: String,
            kind: SymbolKind,
            visibility: Visibility,
            file: PathBuf,
            start_line: usize,
            end_line: usize,
            signature: Option<String>,
            docstring: Option<String>,
            inline_comments: Vec<String>,
            comments: Vec<LegacyComment>,
            sql_predicates: Vec<LegacySql>,
            string_literals: Vec<String>,
            metrics: AstMetrics,
        }

        let legacy = LegacyNode {
            id: 42,
            name: "calc".into(),
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file: PathBuf::from("src/a.rs"),
            start_line: 10,
            end_line: 20,
            signature: Some("fn calc()".into()),
            docstring: Some("doc".into()),
            inline_comments: vec!["// dup".into(), "// unique".into()],
            comments: vec![LegacyComment {
                text: "// dup".into(),
                scope: CommentScope::PlainInline,
                line: 12,
            }],
            sql_predicates: vec![LegacySql {
                raw_clause: "WHERE x = 1".into(),
                target_fields: vec!["x".into()],
                line: 13,
            }],
            string_literals: vec!["lit".into()],
            metrics: AstMetrics::default(),
        };
        let bytes = bincode::serialize(&legacy).unwrap();
        let node: SymbolNode = bincode::deserialize(&bytes).unwrap();
        assert_eq!(node.id, 42);
        assert_eq!(node.name.as_ref(), "calc");
        assert_eq!(node.file.as_ref(), Path::new("src/a.rs"));
        assert_eq!(node.signature.as_deref(), Some("fn calc()"));
        assert_eq!(node.comments.len(), 1);
        assert_eq!(node.sql_predicates[0].raw_clause.as_ref(), "WHERE x = 1");

        let mut g = CodeGraph::new();
        let mut node2 = node.clone();
        node2.id = 43;
        node2.file = Arc::from(Path::new("src/a.rs"));
        g.add_symbol(node);
        g.add_symbol(node2);
        g.shrink_to_fit();
        let n1 = g.node(42).unwrap();
        let n2 = g.node(43).unwrap();
        assert!(Arc::ptr_eq(&n1.file, &n2.file));
        assert_eq!(n1.inline_comments.len(), 1);
        assert_eq!(n1.inline_comments[0].as_ref(), "// unique");
        assert_eq!(g.node_signature(n1), Some("fn calc()"));
        assert_eq!(g.node_docstring(n1), Some("doc"));
        let mut c_texts = Vec::new();
        g.for_each_node_comment(n1, |t, _, _| c_texts.push(t.to_string()));
        assert_eq!(c_texts, vec!["// dup"]);
        let mut lits = Vec::new();
        g.for_each_node_literal(n1, |t| lits.push(t.to_string()));
        assert_eq!(lits, vec!["lit"]);
        let mut sqls = Vec::new();
        g.for_each_node_sql(n1, |raw, fields| {
            sqls.push((
                raw.to_string(),
                fields.map(str::to_string).collect::<Vec<_>>(),
            ));
        });
        assert_eq!(
            sqls,
            vec![("WHERE x = 1".to_string(), vec!["x".to_string()])]
        );

        // Re-serializing a compacted graph produces identical legacy-readable bincode bytes.
        g.add_edge(
            42,
            Edge {
                to: 43,
                kind: EdgeKind::Calls,
                line: 15,
            },
        );
        g.shrink_to_fit();
        assert!(g.compact_edges_out.is_some());
        assert_eq!(g.callees(42).unwrap()[0].to, 43);
        let roundtrip_bytes = bincode::serialize(&g).unwrap();
        let reloaded: CodeGraph = bincode::deserialize(&roundtrip_bytes).unwrap();
        assert_eq!(
            reloaded.node(42).unwrap().signature.as_deref(),
            Some("fn calc()")
        );
        assert_eq!(reloaded.callees(42).unwrap()[0].to, 43);
        assert_eq!(
            reloaded.node(42).unwrap().sql_predicates[0]
                .raw_clause
                .as_ref(),
            "WHERE x = 1"
        );

        // Removing a file compacts cleanly when dead bytes stay accounted for.
        let (_, dead_before, count_before, _) = g.compact_text_stats();
        assert_eq!(dead_before, 0);
        assert_eq!(count_before, 2);
        g.remove_file(Path::new("src/a.rs"));
        let (_, dead_after, count_after, _) = g.compact_text_stats();
        assert!(dead_after > 0);
        assert_eq!(count_after, 0);
        assert!(g.node(42).is_none());
    }

    #[test]
    fn file_capsule_deduplicates_same_name_and_line_entries() {
        let mut g = CodeGraph::new();
        let file = PathBuf::from("src/client.ts");

        let mut u1 = node(1, "User", "src/client.ts");
        u1.kind = SymbolKind::Interface;
        u1.start_line = 3;
        let mut u2 = u1.clone();
        u2.id = 2;
        let mut f1 = node(3, "fetchUsers", "src/client.ts");
        f1.kind = SymbolKind::Function;
        f1.start_line = 10;
        let mut f2 = f1.clone();
        f2.id = 4;
        let mut f3 = f1.clone();
        f3.id = 5;
        f3.start_line = 18;
        let mut p1 = node(6, "server.proxy", "src/client.ts");
        p1.kind = SymbolKind::ConfigProperty;
        p1.start_line = 25;
        let mut p2 = p1.clone();
        p2.id = 7;

        for sym in [u1, u2, f1, f2, f3, p1, p2] {
            g.add_symbol(sym);
        }

        let capsule = g.file_capsule(&file);
        assert_eq!(capsule.len(), 3);
        assert_eq!(capsule[0], "**Types/Traits**: User:L3");
        assert_eq!(
            capsule[1],
            "**Pipelines/Methods**: fetchUsers:L10, fetchUsers:L18"
        );
        assert_eq!(capsule[2], "**Plugins/Configs**: server.proxy:L25");
    }
}
