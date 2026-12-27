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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CodeGraph {
    pub nodes: HashMap<SymbolId, SymbolNode>,
    pub edges_out: HashMap<SymbolId, Vec<Edge>>,
    pub edges_in: HashMap<SymbolId, Vec<Edge>>,
    pub file_symbols: HashMap<PathBuf, Vec<SymbolId>>,
    pub file_mtimes: HashMap<PathBuf, u64>,
    /// name → symbol ids. Derivable from `nodes`; `#[serde(skip)]` keeps it out of any
    /// serialized form, so `rebuild_name_index` must be called after a deserialize.
    /// Lets `find_by_name` be O(candidates) instead of an O(nodes) scan.
    #[serde(skip)]
    pub by_name: HashMap<Arc<str>, Vec<SymbolId>>,
}

impl CodeGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Release excess HashMap/Vec capacities, deduplicate legacy inline comments,
    /// and intern per-file `Arc<Path>` allocations after bulk build or deserialize.
    pub fn shrink_to_fit(&mut self) {
        self.nodes.shrink_to_fit();
        for v in self.edges_out.values_mut() {
            v.shrink_to_fit();
        }
        self.edges_out.shrink_to_fit();
        for v in self.edges_in.values_mut() {
            v.shrink_to_fit();
        }
        self.edges_in.shrink_to_fit();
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
        }
    }

    /// Deterministic id from (file, name, start_line) — stable across runs.
    pub fn make_id(file: &Path, name: &str, start_line: usize) -> SymbolId {
        let mut h = DefaultHasher::new();
        file.hash(&mut h);
        name.hash(&mut h);
        start_line.hash(&mut h);
        h.finish()
    }

    pub fn add_symbol(&mut self, node: SymbolNode) {
        let id = node.id;
        let file = node.file.to_path_buf();
        self.by_name
            .entry(Arc::clone(&node.name))
            .or_default()
            .push(id);
        self.nodes.insert(id, node);
        self.file_symbols.entry(file).or_default().push(id);
    }

    pub fn add_edge(&mut self, from: SymbolId, edge: Edge) {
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
    pub fn callees(&self, id: SymbolId) -> Option<&Vec<Edge>> {
        self.edges_out.get(&id)
    }
    pub fn callers(&self, id: SymbolId) -> Option<&Vec<Edge>> {
        self.edges_in.get(&id)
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

        if let Some(ids) = self.file_symbols.get(file) {
            for &id in ids {
                if let Some(node) = self.node(id) {
                    match node.kind {
                        SymbolKind::Struct
                        | SymbolKind::Class
                        | SymbolKind::Trait
                        | SymbolKind::Interface
                        | SymbolKind::Enum => {
                            types.push(format!("{}:L{}", node.name, node.start_line));
                        }
                        SymbolKind::Function
                        | SymbolKind::Method
                        | SymbolKind::Middleware
                        | SymbolKind::RouteEndpoint => {
                            pipelines.push(format!("{}:L{}", node.name, node.start_line));
                        }
                        SymbolKind::PluginDeclaration | SymbolKind::ConfigProperty => {
                            plugins.push(format!("{}:L{}", node.name, node.start_line));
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
    }
}
