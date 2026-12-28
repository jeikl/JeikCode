//! IDF / BM25 corpus statistics, built offline from the code graph.
//!
//! Pure statistics, no model inference: at query time these are only read.
//! The corpus is the workspace symbol graph — each symbol (function / method /
//! struct / trait / …) is one "document" whose fields are name + signature +
//! docstring + inline comments.

use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::super::bilingual_nlp::is_cjk;
use super::super::graph::{CodeGraph, SymbolNode};

const STATS_VERSION: u32 = 1;

/// Tokenization helpers shared by corpus stats and query scoring.
pub fn symbol_ascii_terms(node: &SymbolNode) -> Vec<String> {
    let lower = symbol_text(node).to_ascii_lowercase();
    let mut terms: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cur.push(ch);
        } else {
            if cur.len() >= 2 {
                terms.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
    }
    if cur.len() >= 2 {
        terms.push(cur);
    }
    terms
}

/// CJK phrases present in a symbol's text with 2-gram and 3-gram sliding windows.
pub fn symbol_cjk_phrases(node: &SymbolNode) -> Vec<String> {
    let text: Vec<char> = symbol_text(node).chars().collect();
    let mut phrases = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if is_cjk(text[i]) {
            let start = i;
            while i < text.len() && is_cjk(text[i]) {
                i += 1;
            }
            let run_chars = &text[start..i];
            let run_len = run_chars.len();
            if run_len >= 2 {
                let full_run: String = run_chars.iter().collect();
                phrases.push(full_run);

                // 2-gram sliding window
                for w in 0..run_len - 1 {
                    let bi: String = run_chars[w..=w + 1].iter().collect();
                    phrases.push(bi);
                }
                // 3-gram sliding window
                if run_len >= 3 {
                    for w in 0..run_len - 2 {
                        let tri: String = run_chars[w..=w + 2].iter().collect();
                        phrases.push(tri);
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    phrases
}

/// Tokenization helpers operating against a compacted or uncompacted [`CodeGraph`].
pub fn graph_symbol_ascii_terms(graph: &CodeGraph, node: &SymbolNode) -> Vec<String> {
    let lower = graph_symbol_text(graph, node).to_ascii_lowercase();
    let mut terms: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cur.push(ch);
        } else {
            if cur.len() >= 2 {
                terms.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
    }
    if cur.len() >= 2 {
        terms.push(cur);
    }
    terms
}

/// CJK phrases present in a symbol's text (reading through [`CodeGraph`] text arena).
pub fn graph_symbol_cjk_phrases(graph: &CodeGraph, node: &SymbolNode) -> Vec<String> {
    let text: Vec<char> = graph_symbol_text(graph, node).chars().collect();
    let mut phrases = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if is_cjk(text[i]) {
            let start = i;
            while i < text.len() && is_cjk(text[i]) {
                i += 1;
            }
            let run_chars = &text[start..i];
            let run_len = run_chars.len();
            if run_len >= 2 {
                let full_run: String = run_chars.iter().collect();
                phrases.push(full_run);

                for w in 0..run_len - 1 {
                    let bi: String = run_chars[w..=w + 1].iter().collect();
                    phrases.push(bi);
                }
                if run_len >= 3 {
                    for w in 0..run_len - 2 {
                        let tri: String = run_chars[w..=w + 2].iter().collect();
                        phrases.push(tri);
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    phrases
}

/// Lowercased-ready concatenation of every indexed field of a symbol via [`CodeGraph`].
pub fn graph_symbol_text(graph: &CodeGraph, node: &SymbolNode) -> String {
    let mut s = node.name.as_ref().to_string();
    if let Some(sig) = graph.node_signature(node) {
        s.push(' ');
        s.push_str(sig);
    }
    if let Some(doc) = graph.node_docstring(node) {
        s.push(' ');
        s.push_str(doc);
    }
    for c in &node.inline_comments {
        s.push(' ');
        s.push_str(c);
    }
    graph.for_each_node_comment(node, |text, _, _| {
        s.push(' ');
        s.push_str(text);
    });
    graph.for_each_node_literal(node, |lit| {
        s.push(' ');
        s.push_str(lit);
    });
    graph.for_each_node_sql(node, |raw_clause, _| {
        s.push(' ');
        s.push_str(raw_clause);
    });
    s
}

/// Lowercased concatenation of every indexed field of a symbol.
pub fn symbol_text(node: &SymbolNode) -> String {
    let mut s = node.name.as_ref().to_string();
    if let Some(sig) = &node.signature {
        s.push(' ');
        s.push_str(sig);
    }
    if let Some(doc) = &node.docstring {
        s.push(' ');
        s.push_str(doc);
    }
    for c in &node.inline_comments {
        s.push(' ');
        s.push_str(c);
    }
    for sc in &node.comments {
        s.push(' ');
        s.push_str(&sc.text);
    }
    for lit in &node.string_literals {
        s.push(' ');
        s.push_str(lit);
    }
    for sql in &node.sql_predicates {
        s.push(' ');
        s.push_str(&sql.raw_clause);
    }
    s
}

/// Corpus statistics for BM25: document frequency per term + corpus size.
///
/// Stored internally as a sorted contiguous string arena + `u32` offset/df arrays
/// (3 heap allocations instead of ~200k `Box<str>` + `HashMap` slots), while
/// keeping wire-compatible JSON serialization (`{ "df": { ... }, ... }`).
#[derive(Debug, Clone)]
pub struct IdfStats {
    /// Sorted concatenated UTF-8 keys (`key_i = &key_arena[key_offsets[i]..key_offsets[i+1]]`).
    key_arena: Box<str>,
    key_offsets: Box<[u32]>,
    dfs: Box<[u32]>,
    /// total number of symbol documents.
    pub total_symbols: u32,
    /// total ascii term occurrences across the corpus (for avgdl).
    pub total_ascii_terms: u64,
    /// total CJK phrase occurrences across the corpus (for avgdl).
    pub total_cjk_phrases: u64,
    /// blob format version (gate for loading).
    pub version: u32,
}

#[derive(Serialize, Deserialize)]
struct IdfStatsWire {
    df: HashMap<String, u32>,
    total_symbols: u32,
    total_ascii_terms: u64,
    total_cjk_phrases: u64,
    version: u32,
}

impl Serialize for IdfStats {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut df = HashMap::with_capacity(self.dfs.len());
        for i in 0..self.dfs.len() {
            df.insert(self.key_at(i).to_string(), self.dfs[i]);
        }
        IdfStatsWire {
            df,
            total_symbols: self.total_symbols,
            total_ascii_terms: self.total_ascii_terms,
            total_cjk_phrases: self.total_cjk_phrases,
            version: self.version,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for IdfStats {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = IdfStatsWire::deserialize(deserializer)?;
        let (key_arena, key_offsets, dfs) = Self::pack_df_map(wire.df);
        Ok(Self {
            key_arena,
            key_offsets,
            dfs,
            total_symbols: wire.total_symbols,
            total_ascii_terms: wire.total_ascii_terms,
            total_cjk_phrases: wire.total_cjk_phrases,
            version: wire.version,
        })
    }
}

impl Default for IdfStats {
    fn default() -> Self {
        Self {
            key_arena: "".into(),
            key_offsets: Box::new([0]),
            dfs: Box::new([]),
            total_symbols: 0,
            total_ascii_terms: 0,
            total_cjk_phrases: 0,
            version: STATS_VERSION,
        }
    }
}

impl IdfStats {
    fn pack_df_map<K: Into<String> + AsRef<str>>(
        map: HashMap<K, u32>,
    ) -> (Box<str>, Box<[u32]>, Box<[u32]>) {
        if map.is_empty() {
            return ("".into(), Box::new([0]), Box::new([]));
        }
        let mut pairs: Vec<(String, u32)> = map.into_iter().map(|(k, v)| (k.into(), v)).collect();
        pairs.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let total_key_bytes: usize = pairs.iter().map(|(k, _)| k.len()).sum();
        assert!(
            total_key_bytes <= u32::MAX as usize,
            "IdfStats key arena exceeds u32 offset limit"
        );
        let mut arena = String::with_capacity(total_key_bytes);
        let mut offsets = Vec::with_capacity(pairs.len() + 1);
        let mut dfs = Vec::with_capacity(pairs.len());
        offsets.push(0u32);
        for (k, v) in pairs {
            arena.push_str(&k);
            offsets.push(arena.len() as u32);
            dfs.push(v);
        }
        (
            arena.into_boxed_str(),
            offsets.into_boxed_slice(),
            dfs.into_boxed_slice(),
        )
    }

    #[inline]
    fn key_at(&self, idx: usize) -> &str {
        let start = self.key_offsets[idx] as usize;
        let end = self.key_offsets[idx + 1] as usize;
        &self.key_arena[start..end]
    }

    fn find_idx(&self, term: &str) -> Option<usize> {
        let mut lo = 0usize;
        let mut hi = self.dfs.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.key_at(mid).cmp(term) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }

    pub fn df(&self, term: &str) -> u32 {
        self.find_idx(term).map_or(0, |idx| self.dfs[idx])
    }

    pub fn contains_term(&self, term: &str) -> bool {
        self.find_idx(term).is_some()
    }

    pub fn df_len(&self) -> usize {
        self.dfs.len()
    }

    /// Arena `Box` slices already carry zero spare capacity.
    pub fn shrink_to_fit(&mut self) {}

    /// Non-blocking memory occupancy breakdown for `JEIKCODE_PERF_TRACE`.
    pub fn memory_stats_json(&self) -> serde_json::Value {
        let key_bytes = self.key_arena.len() as u64;
        let offsets_bytes = (self.key_offsets.len() * std::mem::size_of::<u32>()) as u64;
        let dfs_bytes = (self.dfs.len() * std::mem::size_of::<u32>()) as u64;
        let approx_bytes = key_bytes
            .saturating_add(offsets_bytes)
            .saturating_add(dfs_bytes);
        serde_json::json!({
            "df_entries": self.dfs.len(),
            "total_symbols": self.total_symbols,
            "key_bytes": key_bytes,
            "approx_bytes": approx_bytes,
            "arena_flat": true,
        })
    }

    /// Build corpus statistics from the whole workspace graph with bounded
    /// parallel shards (<= 2) to avoid spawning up to 16 full `df` HashMaps.
    pub fn build(graph: &CodeGraph) -> Self {
        let total_symbols = graph.nodes.len() as u32;
        if total_symbols == 0 {
            return Self::default();
        }
        let nodes: Vec<&SymbolNode> = graph.nodes.values().collect();
        let workers = rayon::current_num_threads().clamp(1, 2);
        let chunk_size = nodes.len().div_ceil(workers);
        let shards: Vec<(u64, u64, HashMap<String, u32>)> = nodes
            .par_chunks(chunk_size)
            .map(|chunk| {
                let mut total_ascii = 0u64;
                let mut total_cjk = 0u64;
                let mut df: HashMap<String, u32> = HashMap::new();
                let mut local_seen = HashSet::new();
                for &node in chunk {
                    let ascii = graph_symbol_ascii_terms(graph, node);
                    let cjk = graph_symbol_cjk_phrases(graph, node);
                    total_ascii += ascii.len() as u64;
                    total_cjk += cjk.len() as u64;
                    local_seen.clear();
                    for t in ascii {
                        if local_seen.insert(t.clone()) {
                            *df.entry(t).or_insert(0) += 1;
                        }
                    }
                    for p in cjk {
                        let pl = p.to_ascii_lowercase();
                        if local_seen.insert(pl.clone()) {
                            *df.entry(pl).or_insert(0) += 1;
                        }
                    }
                }
                (total_ascii, total_cjk, df)
            })
            .collect();

        let mut total_ascii = 0u64;
        let mut total_cjk = 0u64;
        let mut merged_df: HashMap<Box<str>, u32> = HashMap::new();
        for (a, c, df) in shards {
            total_ascii += a;
            total_cjk += c;
            for (k, v) in df {
                if let Some(slot) = merged_df.get_mut(k.as_str()) {
                    *slot += v;
                } else {
                    merged_df.insert(k.into_boxed_str(), v);
                }
            }
        }

        let (key_arena, key_offsets, dfs) = Self::pack_df_map(merged_df);
        IdfStats {
            key_arena,
            key_offsets,
            dfs,
            total_symbols,
            total_ascii_terms: total_ascii,
            total_cjk_phrases: total_cjk,
            version: STATS_VERSION,
        }
    }

    /// Standard BM25 IDF with additive smoothing and high-frequency noise damping.
    pub fn idf(&self, term: &str) -> f64 {
        let df = self.df(term) as f64;
        let n = self.total_symbols as f64;
        if n <= 1.0 {
            return 1.0;
        }
        let ratio = df / n;
        let damping = if ratio > 0.20 {
            (1.0 - ratio).max(0.15)
        } else {
            1.0
        };
        let raw_idf = ((n - df + 0.5) / (df + 0.5)).ln().max(0.0);
        raw_idf * damping
    }

    /// Average document length (ascii terms + cjk phrases).
    pub fn avgdl(&self) -> f64 {
        let total = (self.total_ascii_terms + self.total_cjk_phrases) as f64;
        let n = self.total_symbols.max(1) as f64;
        (total / n).max(1.0)
    }

    /// Persist as JSON (used by tests and SQLite meta blobs).
    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, &bytes)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Load from a JSON file. Returns `None` on missing/corrupt/version-mismatch.
    pub fn load(path: &std::path::Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        let mut stats: IdfStats = serde_json::from_slice(&bytes).ok()?;
        if stats.version == STATS_VERSION {
            stats.shrink_to_fit();
            Some(stats)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codeintel::graph::{SymbolKind, Visibility};

    fn node(name: &str, doc: Option<&str>) -> SymbolNode {
        SymbolNode {
            id: 1,
            name: name.into(),
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file: std::sync::Arc::from(std::path::Path::new("crates/x/src/y.rs")),
            start_line: 1,
            end_line: 5,
            signature: None,
            docstring: doc.map(|s| s.into()),
            inline_comments: Box::new([]),
            comments: Box::new([]),
            sql_predicates: Box::new([]),
            string_literals: Box::new([]),
            metrics: Default::default(),
        }
    }

    #[test]
    fn idf_penalizes_common_terms_and_boosts_rare_ones() {
        let mut graph = CodeGraph::new();
        for i in 0..10u64 {
            let mut n = node("handle_tool_call", Some("执行工具调用"));
            n.id = i + 1;
            graph.add_symbol(n);
        }
        let mut rare = node("sampler_turn", None);
        rare.id = 100;
        graph.add_symbol(rare);

        let stats = IdfStats::build(&graph);
        assert_eq!(stats.total_symbols, 11);
        // "handle_tool_call" appears in 10 symbols → low idf.
        let common_idf = stats.idf("handle_tool_call");
        // "sampler_turn" appears in 1 symbol → high idf.
        let rare_idf = stats.idf("sampler_turn");
        assert!(
            rare_idf > common_idf,
            "rare term should have higher idf: {rare_idf} vs {common_idf}"
        );
        // A term absent from the corpus gets the highest idf (df=0).
        let absent_idf = stats.idf("sampler_turn_xyz");
        assert!(
            absent_idf > rare_idf,
            "absent term should have the highest idf"
        );
    }

    #[test]
    fn cjk_phrase_detection_and_df() {
        let mut graph = CodeGraph::new();
        let mut n = node("run_loop", Some("主循环处理"));
        n.id = 1;
        graph.add_symbol(n);
        let stats = IdfStats::build(&graph);
        assert!(
            stats.contains_term("主循环处理"),
            "full cjk phrase must be indexed"
        );
        assert!(
            stats.contains_term("主循环"),
            "2-gram cjk sub-phrase must be indexed"
        );
        assert!(
            stats.contains_term("循环"),
            "2-gram cjk sub-phrase must be indexed"
        );

        let json = serde_json::to_vec(&stats).unwrap();
        let reloaded: IdfStats = serde_json::from_slice(&json).unwrap();
        assert_eq!(reloaded.df_len(), stats.df_len());
        assert_eq!(reloaded.df("主循环处理"), stats.df("主循环处理"));
        assert!((reloaded.idf("run_loop") - stats.idf("run_loop")).abs() < 1e-12);
    }
}
