//! BM25 lexical scoring over the symbol corpus.
//!
//! Classic Okapi BM25 (k1=1.2, b=0.75) over two term channels: ascii
//! identifier words and CJK phrases. Pure statistics — no model inference.

use std::collections::{HashMap, HashSet};

use super::super::bilingual_nlp::{is_cjk, SearchTokens};
use super::super::graph::{CodeGraph, SymbolId, SymbolNode};
use super::stats::IdfStats;

pub const BM25_K1: f64 = 1.2;
pub const BM25_B: f64 = 0.75;

/// One symbol's BM25 score against the query tokens.
#[derive(Debug, Clone)]
pub struct Bm25Hit {
    pub node_id: u64,
    pub score: f64,
}

struct Bm25Query<'a> {
    ascii_idx: HashMap<&'a str, usize>,
    ascii_idf: Vec<f64>,
    cjk_idx: HashMap<&'a str, usize>,
    cjk_idf: Vec<f64>,
}

struct Bm25Scratch {
    ascii_buf: Vec<u8>,
    cjk_chars: Vec<char>,
    phrase_buf: String,
    matched_ascii: Vec<u32>,
    matched_cjk: Vec<u32>,
}

impl Bm25Scratch {
    fn new(ascii_terms: usize, cjk_terms: usize) -> Self {
        Self {
            ascii_buf: Vec::with_capacity(64),
            cjk_chars: Vec::new(),
            phrase_buf: String::new(),
            matched_ascii: vec![0; ascii_terms],
            matched_cjk: vec![0; cjk_terms],
        }
    }

    fn reset_counts(&mut self) {
        self.matched_ascii.fill(0);
        self.matched_cjk.fill(0);
    }
}

/// Ranked BM25 hits across the workspace (respecting an optional scope), best
/// first, capped at `top_k`.
pub fn bm25_search(
    graph: &CodeGraph,
    stats: &IdfStats,
    tokens: &SearchTokens,
    scope: Option<&std::path::Path>,
    top_k: usize,
) -> Vec<Bm25Hit> {
    bm25_search_with_candidates(graph, stats, tokens, scope, top_k, None)
}

/// BM25 restricted to an optional candidate set. Large-graph queries use the
/// candidate index to avoid scoring all symbols; `None` preserves the full-scan
/// behavior for small graphs and recall fallbacks.
pub fn bm25_search_with_candidates(
    graph: &CodeGraph,
    stats: &IdfStats,
    tokens: &SearchTokens,
    scope: Option<&std::path::Path>,
    top_k: usize,
    candidate_ids: Option<&HashSet<SymbolId>>,
) -> Vec<Bm25Hit> {
    let mut hits: Vec<Bm25Hit> = Vec::new();
    let avgdl = stats.avgdl();
    let mut ascii_idx: HashMap<&str, usize> = HashMap::new();
    let mut ascii_idf: Vec<f64> = Vec::new();
    for s in &tokens.words {
        let key = s.as_str();
        if !ascii_idx.contains_key(key) {
            ascii_idx.insert(key, ascii_idf.len());
            ascii_idf.push(stats.idf(key));
        }
    }
    let mut cjk_idx: HashMap<&str, usize> = HashMap::new();
    let mut cjk_idf: Vec<f64> = Vec::new();
    for p in &tokens.cjk_phrases {
        if p.chars().count() < 2 {
            continue;
        }
        let key = p.as_str();
        if !cjk_idx.contains_key(key) {
            cjk_idx.insert(key, cjk_idf.len());
            cjk_idf.push(stats.idf(key));
        }
    }
    if ascii_idx.is_empty() && cjk_idx.is_empty() {
        return hits;
    }
    let query = Bm25Query {
        ascii_idx,
        ascii_idf,
        cjk_idx,
        cjk_idf,
    };
    let mut scratch = Bm25Scratch::new(query.ascii_idf.len(), query.cjk_idf.len());

    let mut score_node = |node: &SymbolNode| {
        if let Some(sc) = scope {
            if !super::super::path_matches_scope(&node.file, sc) {
                return;
            }
        }
        let score = bm25_symbol(graph, node, avgdl, &query, &mut scratch);
        if score > 0.0 {
            hits.push(Bm25Hit {
                node_id: node.id,
                score,
            });
        }
    };
    if let Some(ids) = candidate_ids.filter(|ids| ids.len().saturating_mul(2) < graph.nodes.len()) {
        for &id in ids {
            if let Some(node) = graph.nodes.get(&id) {
                score_node(node);
            }
        }
    } else {
        for node in graph.nodes.values() {
            if candidate_ids.is_some_and(|ids| !ids.contains(&node.id)) {
                continue;
            }
            score_node(node);
        }
    }

    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    hits.truncate(top_k);
    hits
}

fn scan_field_terms(
    field: &str,
    query: &Bm25Query<'_>,
    scratch: &mut Bm25Scratch,
    ascii_len: &mut usize,
    cjk_phrases_len: &mut usize,
) {
    // Stream raw UTF-8 bytes: ASCII word delimiters match `symbol_text().to_ascii_lowercase()`
    // identically with zero heap allocations per symbol.
    scratch.ascii_buf.clear();
    let check_ascii = !query.ascii_idx.is_empty();
    for b in field.bytes() {
        if b.is_ascii_alphanumeric() || b == b'_' {
            scratch.ascii_buf.push(b.to_ascii_lowercase());
        } else if scratch.ascii_buf.len() >= 2 {
            *ascii_len += 1;
            if check_ascii {
                if let Ok(term) = std::str::from_utf8(&scratch.ascii_buf) {
                    if let Some(&idx) = query.ascii_idx.get(term) {
                        scratch.matched_ascii[idx] += 1;
                    }
                }
            }
            scratch.ascii_buf.clear();
        } else {
            scratch.ascii_buf.clear();
        }
    }
    if scratch.ascii_buf.len() >= 2 {
        *ascii_len += 1;
        if check_ascii {
            if let Ok(term) = std::str::from_utf8(&scratch.ascii_buf) {
                if let Some(&idx) = query.ascii_idx.get(term) {
                    scratch.matched_ascii[idx] += 1;
                }
            }
        }
        scratch.ascii_buf.clear();
    }

    if query.cjk_idx.is_empty() || field.is_ascii() {
        return;
    }
    scratch.cjk_chars.clear();
    scratch.cjk_chars.extend(field.chars());
    let chars = &scratch.cjk_chars;
    let mut i = 0;
    while i < chars.len() {
        if is_cjk(chars[i]) {
            let start = i;
            while i < chars.len() && is_cjk(chars[i]) {
                i += 1;
            }
            let run = &chars[start..i];
            let run_len = run.len();
            if run_len >= 2 {
                *cjk_phrases_len += 1;
                scratch.phrase_buf.clear();
                scratch.phrase_buf.extend(run.iter().copied());
                if let Some(&idx) = query.cjk_idx.get(scratch.phrase_buf.as_str()) {
                    scratch.matched_cjk[idx] += 1;
                }
                for w in 0..run_len - 1 {
                    *cjk_phrases_len += 1;
                    scratch.phrase_buf.clear();
                    scratch.phrase_buf.push(run[w]);
                    scratch.phrase_buf.push(run[w + 1]);
                    if let Some(&idx) = query.cjk_idx.get(scratch.phrase_buf.as_str()) {
                        scratch.matched_cjk[idx] += 1;
                    }
                }
                if run_len >= 3 {
                    for w in 0..run_len - 2 {
                        *cjk_phrases_len += 1;
                        scratch.phrase_buf.clear();
                        scratch.phrase_buf.push(run[w]);
                        scratch.phrase_buf.push(run[w + 1]);
                        scratch.phrase_buf.push(run[w + 2]);
                        if let Some(&idx) = query.cjk_idx.get(scratch.phrase_buf.as_str()) {
                            scratch.matched_cjk[idx] += 1;
                        }
                    }
                }
            }
        } else {
            i += 1;
        }
    }
}

/// Zero-allocation Okapi BM25 scorer over a symbol's indexed fields (arena-aware).
fn bm25_symbol(
    graph: &CodeGraph,
    node: &SymbolNode,
    avgdl: f64,
    query: &Bm25Query<'_>,
    scratch: &mut Bm25Scratch,
) -> f64 {
    scratch.reset_counts();
    let mut ascii_len = 0usize;
    let mut cjk_phrases_len = 0usize;

    scan_field_terms(
        node.name.as_ref(),
        query,
        scratch,
        &mut ascii_len,
        &mut cjk_phrases_len,
    );
    if let Some(sig) = graph.node_signature(node) {
        scan_field_terms(sig, query, scratch, &mut ascii_len, &mut cjk_phrases_len);
    }
    if let Some(doc) = graph.node_docstring(node) {
        scan_field_terms(doc, query, scratch, &mut ascii_len, &mut cjk_phrases_len);
    }
    for c in &node.inline_comments {
        scan_field_terms(c, query, scratch, &mut ascii_len, &mut cjk_phrases_len);
    }
    graph.for_each_node_comment(node, |text, _, _| {
        scan_field_terms(text, query, scratch, &mut ascii_len, &mut cjk_phrases_len);
    });
    graph.for_each_node_literal(node, |lit| {
        scan_field_terms(lit, query, scratch, &mut ascii_len, &mut cjk_phrases_len);
    });
    graph.for_each_node_sql(node, |raw_clause, _| {
        scan_field_terms(
            raw_clause,
            query,
            scratch,
            &mut ascii_len,
            &mut cjk_phrases_len,
        );
    });

    let mut score = 0.0;
    let doc_len = ascii_len as f64;
    if doc_len > 0.0 {
        for (idx, &tf) in scratch.matched_ascii.iter().enumerate() {
            if tf > 0 {
                score += bm25_term(tf as f64, query.ascii_idf[idx], doc_len, avgdl);
            }
        }
    }
    let cjk_doc_len = (ascii_len + cjk_phrases_len) as f64;
    if cjk_doc_len > 0.0 {
        for (idx, &tf) in scratch.matched_cjk.iter().enumerate() {
            if tf > 0 {
                score += bm25_term(tf as f64, query.cjk_idf[idx], cjk_doc_len, avgdl);
            }
        }
    }
    score
}

fn bm25_term(tf: f64, idf: f64, doc_len: f64, avgdl: f64) -> f64 {
    let denom = tf + BM25_K1 * (1.0 - BM25_B + BM25_B * (doc_len / avgdl));
    idf * (tf * (BM25_K1 + 1.0)) / denom
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codeintel::graph::{SymbolKind, Visibility};
    use crate::codeintel::retrieval::stats::{symbol_ascii_terms, symbol_cjk_phrases, IdfStats};
    use std::path::PathBuf;

    fn reference_bm25_symbol(
        node: &SymbolNode,
        stats: &IdfStats,
        avgdl: f64,
        query_ascii: &HashSet<&str>,
        query_cjk: &HashSet<&str>,
    ) -> f64 {
        let mut score = 0.0;
        let ascii_terms = symbol_ascii_terms(node);
        let ascii_len = ascii_terms.len();
        if !query_ascii.is_empty() {
            let mut matched: HashMap<&str, usize> = HashMap::new();
            for t in &ascii_terms {
                if query_ascii.contains(t.as_str()) {
                    *matched.entry(t.as_str()).or_insert(0) += 1;
                }
            }
            for (term, tf) in matched {
                score += bm25_term(tf as f64, stats.idf(term), ascii_len as f64, avgdl);
            }
        }
        if !query_cjk.is_empty() {
            let cjk_phrases = symbol_cjk_phrases(node);
            let cjk_len = (ascii_len + cjk_phrases.len()) as f64;
            let mut matched: HashMap<String, usize> = HashMap::new();
            for p in &cjk_phrases {
                let p_lower = p.to_ascii_lowercase();
                if query_cjk.contains(p_lower.as_str()) {
                    *matched.entry(p_lower).or_insert(0) += 1;
                }
            }
            for (phrase, tf) in matched {
                score += bm25_term(tf as f64, stats.idf(&phrase), cjk_len, avgdl);
            }
        }
        score
    }

    #[test]
    fn zero_alloc_bm25_matches_reference_scores_for_ascii_and_cjk() {
        let mut graph = CodeGraph::new();
        let node = SymbolNode {
            id: 1,
            name: "ShardedSqliteEngine".into(),
            kind: SymbolKind::Struct,
            visibility: Visibility::Public,
            file: std::sync::Arc::from(std::path::Path::new("src/sqlite_engine.rs")),
            start_line: 1,
            end_line: 10,
            signature: Some("pub struct ShardedSqliteEngine".into()),
            docstring: Some("分片引擎 sqlite_engine 并发写入".into()),
            string_literals: Box::new(["WAL".into(), "分片".into()]),
            ..Default::default()
        };
        let other = SymbolNode {
            id: 2,
            name: "other_helper".into(),
            kind: SymbolKind::Function,
            visibility: Visibility::Private,
            file: std::sync::Arc::from(std::path::Path::new("src/other.rs")),
            start_line: 1,
            end_line: 5,
            docstring: Some("普通辅助函数".into()),
            ..Default::default()
        };
        graph.add_symbol(node.clone());
        graph.add_symbol(other);
        // Add filler symbols so `stats.idf(...)` is strictly positive (matches real corpora).
        for i in 0..20u64 {
            graph.add_symbol(SymbolNode {
                id: 100 + i,
                name: "unrelated_symbol".into(),
                kind: SymbolKind::Function,
                visibility: Visibility::Private,
                file: std::sync::Arc::from(PathBuf::from(format!("src/u_{i}.rs")).as_path()),
                start_line: 1,
                end_line: 3,
                ..Default::default()
            });
        }
        let stats = IdfStats::build(&graph);
        let mut tokens = SearchTokens::default();
        tokens.words.push("sqlite_engine".into());
        tokens.words.push("shardedsqliteengine".into());
        tokens.cjk_phrases.push("分片引擎".into());
        tokens.cjk_phrases.push("分片".into());

        let hits = bm25_search(&graph, &stats, &tokens, None, 5);
        assert_eq!(hits.len(), 1);
        let qa: HashSet<&str> = tokens.words.iter().map(|s| s.as_str()).collect();
        let qc: HashSet<&str> = tokens.cjk_phrases.iter().map(|s| s.as_str()).collect();
        let expected = reference_bm25_symbol(&node, &stats, stats.avgdl(), &qa, &qc);
        assert!((hits[0].score - expected).abs() < 1e-12);
    }

    #[test]
    fn bm25_ranks_sampler_turn_above_handle_tool_call_for_sampler_query() {
        let mut graph = CodeGraph::new();
        let a = SymbolNode {
            id: 1,
            name: "sampler_turn".into(),
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file: std::sync::Arc::from(std::path::Path::new(
                "src/session/acp_session_impl/sampler_turn.rs",
            )),
            start_line: 10,
            end_line: 20,
            signature: None,
            docstring: Some("run a turn via the sampler".into()),
            ..Default::default()
        };
        graph.add_symbol(a.clone());
        let b = SymbolNode {
            id: 2,
            name: "handle_tool_call".into(),
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file: std::sync::Arc::from(std::path::Path::new(
                "src/session/acp_session_impl/tool_calls.rs",
            )),
            start_line: 30,
            end_line: 40,
            signature: None,
            docstring: Some("dispatch a tool call".into()),
            ..Default::default()
        };
        graph.add_symbol(b.clone());
        // Make the corpus larger so idf of "sampler" is not 0.
        for i in 0..20u64 {
            let n = SymbolNode {
                id: 100 + i,
                name: "handle_tool_call".into(),
                kind: SymbolKind::Function,
                visibility: Visibility::Public,
                file: std::sync::Arc::from(
                    PathBuf::from(format!("src/tools/tool_{i}.rs")).as_path(),
                ),
                start_line: 1,
                end_line: 5,
                signature: None,
                ..Default::default()
            };
            graph.add_symbol(n);
        }
        let stats = IdfStats::build(&graph);
        let mut tokens = SearchTokens::default();
        tokens.words.push("sampler".into());
        tokens.words.push("turn".into());
        let hits = bm25_search(&graph, &stats, &tokens, None, 5);
        assert!(!hits.is_empty());
        assert_eq!(
            hits[0].node_id, a.id,
            "sampler_turn must rank first:\n{hits:?}"
        );
    }
}
