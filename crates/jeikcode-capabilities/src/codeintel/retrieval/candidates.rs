//! Cheap candidate generation for large code graphs.
//!
//! The full scorer is O(symbols × fields). On a 31万-symbol ERP that is the
//! dominant query cost. This index builds two compact postings maps once per
//! graph revision:
//!
//! - CJK 2-grams from names / docs / comments (the vocabulary Chinese business
//!   queries actually use);
//! - ASCII identifier terms from names plus a capped slice of doc text.
//!
//! Query time intersects a handful of the rarest postings and keeps candidates
//! matching at least two query terms (or one for a single-term query). When the
//! candidate set is too small, callers fall back to the full scan — this is a
//! precision-preserving prefilter, never a hard recall gate.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rayon::prelude::*;

use super::super::bilingual_nlp::{compact_ident, is_cjk, split_identifier, SearchTokens};
use super::super::graph::{CodeGraph, SymbolId};
use super::stats::{symbol_ascii_terms, symbol_cjk_phrases};

/// Cap unique terms stored per symbol. Names/docs come first in the text
/// concatenation, so identifier terms are never crowded out by comment noise.
const MAX_TERMS_PER_SYMBOL: usize = 48;
/// Cap postings scanned for one query term. A term present in >20k symbols is
/// too common to be a useful seed; other rarer terms carry the intersection.
const MAX_POSTINGS_PER_TERM: usize = 20_000;
/// Cap the final candidate set. The scorer then runs on this bounded slice.
const MAX_CANDIDATES: usize = 5_000;
/// Query-term fanout: at most this many postings lists are unioned/intersected.
const MAX_QUERY_TERMS: usize = 12;

#[derive(Debug, Default)]
pub struct CandidateIndex {
    /// 稠密符号表：倒排列表仅存 `u32` 下标而非 8 字节 `SymbolId`，直接把 posting 体积减半。
    symbols: Box<[SymbolId]>,
    cjk_bigrams: HashMap<Box<str>, Box<[u32]>>,
    ascii_terms: HashMap<Box<str>, Box<[u32]>>,
    total_symbols: usize,
}

impl CandidateIndex {
    fn pack_postings(map: HashMap<String, Vec<u32>>) -> HashMap<Box<str>, Box<[u32]>> {
        let mut out = HashMap::with_capacity(map.len());
        for (k, v) in map {
            out.insert(k.into_boxed_str(), v.into_boxed_slice());
        }
        out.shrink_to_fit();
        out
    }

    /// Release spare HashMap capacity after bulk postings construction.
    /// (`Box<[u32]>` postings and `Box<str>` keys already carry zero spare capacity.)
    pub fn shrink_to_fit(&mut self) {
        self.cjk_bigrams.shrink_to_fit();
        self.ascii_terms.shrink_to_fit();
    }

    /// Non-blocking memory occupancy breakdown for `JEIKCODE_PERF_TRACE`.
    pub fn memory_stats_json(&self) -> serde_json::Value {
        let mut cjk_postings = 0usize;
        let mut cjk_key_bytes = 0u64;
        for (k, v) in &self.cjk_bigrams {
            cjk_key_bytes = cjk_key_bytes.saturating_add(k.len() as u64);
            cjk_postings = cjk_postings.saturating_add(v.len());
        }
        let mut ascii_postings = 0usize;
        let mut ascii_key_bytes = 0u64;
        for (k, v) in &self.ascii_terms {
            ascii_key_bytes = ascii_key_bytes.saturating_add(k.len() as u64);
            ascii_postings = ascii_postings.saturating_add(v.len());
        }
        let symbols_bytes = (self.symbols.len() * std::mem::size_of::<SymbolId>()) as u64;
        let posting_bytes = (cjk_postings + ascii_postings) as u64 * 4;
        let approx_bytes = symbols_bytes
            .saturating_add(cjk_key_bytes)
            .saturating_add(ascii_key_bytes)
            .saturating_add(posting_bytes)
            // Box<str>(16) + Box<[u32]>(16) + hashbrown control/padding ≈ 40B/slot
            .saturating_add(
                (self.cjk_bigrams.capacity() + self.ascii_terms.capacity()) as u64 * 40,
            );
        serde_json::json!({
            "total_symbols": self.total_symbols,
            "symbols_bytes": symbols_bytes,
            "cjk_keys": self.cjk_bigrams.len(),
            "cjk_postings": cjk_postings,
            "cjk_key_bytes": cjk_key_bytes,
            "ascii_keys": self.ascii_terms.len(),
            "ascii_postings": ascii_postings,
            "ascii_key_bytes": ascii_key_bytes,
            "posting_bytes": posting_bytes,
            "approx_bytes": approx_bytes,
        })
    }

    /// 单符号倒排词条插入辅助函数，供顺序构建与分片并行构建复用。
    fn insert_symbol_postings(
        idx: u32,
        node: &super::super::graph::SymbolNode,
        ascii_terms: &mut HashMap<String, Vec<u32>>,
        cjk_bigrams: &mut HashMap<String, Vec<u32>>,
    ) {
        let mut seen: HashSet<String> = HashSet::new();

        for term in symbol_ascii_terms(node)
            .into_iter()
            .take(MAX_TERMS_PER_SYMBOL)
        {
            if term.len() >= 2 && seen.insert(term.clone()) {
                ascii_terms.entry(term).or_default().push(idx);
            }
        }
        let compact = compact_ident(&node.name);
        if compact.len() >= 4 && seen.insert(compact.clone()) {
            ascii_terms.entry(compact).or_default().push(idx);
        }
        // CamelCase/snake_case subwords are what users type ("double11",
        // "promotion"); the full identifier alone would miss them.
        for part in split_identifier(&node.name) {
            let part = part.to_ascii_lowercase();
            if part.len() >= 2 && seen.insert(part.clone()) {
                ascii_terms.entry(part).or_default().push(idx);
            }
        }

        let mut cjk_seen: HashSet<String> = HashSet::new();
        for phrase in symbol_cjk_phrases(node) {
            let chars = phrase.chars().count();
            if chars == 2 && cjk_seen.insert(phrase.clone()) {
                cjk_bigrams.entry(phrase).or_default().push(idx);
                if cjk_seen.len() >= MAX_TERMS_PER_SYMBOL {
                    break;
                }
            }
        }
    }

    /// Build postings from the current graph. 大图场景下按有界线程分片（<= 2 片）
    /// 并行构建后归并，并用 `u32` 稠密下标与 `Box<str>`/`Box<[u32]>` 消除冗余容量。
    pub fn build(graph: &CodeGraph) -> Self {
        let total_symbols = graph.nodes.len();
        debug_assert!(total_symbols <= u32::MAX as usize);
        if total_symbols < 1024 {
            let mut symbols = Vec::with_capacity(total_symbols);
            let mut ascii_terms = HashMap::new();
            let mut cjk_bigrams = HashMap::new();
            for (&id, node) in &graph.nodes {
                let idx = symbols.len() as u32;
                symbols.push(id);
                Self::insert_symbol_postings(idx, node, &mut ascii_terms, &mut cjk_bigrams);
            }
            return Self {
                symbols: symbols.into_boxed_slice(),
                cjk_bigrams: Self::pack_postings(cjk_bigrams),
                ascii_terms: Self::pack_postings(ascii_terms),
                total_symbols,
            };
        }

        let nodes: Vec<(SymbolId, &super::super::graph::SymbolNode)> =
            graph.nodes.iter().map(|(&id, node)| (id, node)).collect();
        let symbols: Box<[SymbolId]> = nodes.iter().map(|(id, _)| *id).collect();
        // Bound parallel shard maps to 2 so peak duplication stays ~2x instead of
        // ~8x (and avoids scattering segments across 8 allocator thread heaps).
        let workers = rayon::current_num_threads().clamp(1, 2);
        let chunk_size = nodes.len().div_ceil(workers);
        let shards: Vec<(HashMap<String, Vec<u32>>, HashMap<String, Vec<u32>>)> = nodes
            .par_chunks(chunk_size)
            .enumerate()
            .map(|(chunk_idx, chunk)| {
                let base = chunk_idx * chunk_size;
                let mut local_ascii = HashMap::new();
                let mut local_cjk = HashMap::new();
                for (offset, &(_, node)) in chunk.iter().enumerate() {
                    Self::insert_symbol_postings(
                        (base + offset) as u32,
                        node,
                        &mut local_ascii,
                        &mut local_cjk,
                    );
                }
                (local_ascii, local_cjk)
            })
            .collect();

        let mut ascii_terms: HashMap<String, Vec<u32>> = HashMap::new();
        let mut cjk_bigrams: HashMap<String, Vec<u32>> = HashMap::new();
        for (shard_ascii, shard_cjk) in shards {
            for (term, ids) in shard_ascii {
                ascii_terms
                    .entry(term)
                    .and_modify(|existing| existing.extend(ids.iter().copied()))
                    .or_insert(ids);
            }
            for (gram, ids) in shard_cjk {
                cjk_bigrams
                    .entry(gram)
                    .and_modify(|existing| existing.extend(ids.iter().copied()))
                    .or_insert(ids);
            }
        }

        Self {
            symbols,
            cjk_bigrams: Self::pack_postings(cjk_bigrams),
            ascii_terms: Self::pack_postings(ascii_terms),
            total_symbols,
        }
    }

    pub fn total_symbols(&self) -> usize {
        self.total_symbols
    }

    /// Return a bounded candidate set for one intent, or `None` when the query
    /// has no usable terms / no postings (caller should fall back to the full
    /// scan). A returned set is always non-empty.
    pub fn candidates(
        &self,
        graph: &CodeGraph,
        tokens: &SearchTokens,
        scope: Option<&Path>,
    ) -> Option<HashSet<SymbolId>> {
        let mut cjk_terms: HashSet<String> = HashSet::new();
        let mut ascii_terms: HashSet<String> = HashSet::new();
        let mut hard_ascii: HashSet<String> = HashSet::new();

        for segment in &tokens.cjk_segments {
            let chars: Vec<char> = segment.chars().collect();
            if chars.len() < 2 {
                continue;
            }
            for window in chars.windows(2) {
                if window.iter().all(|c| is_cjk(*c)) {
                    cjk_terms.insert(window.iter().copied().collect());
                }
            }
        }
        // A single-CJK-char segment (rare) is too generic to seed a candidate.
        for word in &tokens.words {
            if word.len() >= 2 {
                for part in split_identifier(word) {
                    if part.len() >= 2 {
                        ascii_terms.insert(part.to_ascii_lowercase());
                    }
                }
                ascii_terms.insert(word.to_ascii_lowercase());
                ascii_terms.insert(compact_ident(word));
            }
        }
        for ident in &tokens.code_identifiers {
            for part in split_identifier(ident) {
                if part.len() >= 2 {
                    ascii_terms.insert(part.to_ascii_lowercase());
                }
            }
            ascii_terms.insert(compact_ident(ident));
        }
        for term in tokens.hard_expanded_terms.iter() {
            let low = term.to_ascii_lowercase();
            ascii_terms.insert(low.clone());
            hard_ascii.insert(low.clone());
            for part in split_identifier(term) {
                if part.len() >= 2 {
                    let part = part.to_ascii_lowercase();
                    ascii_terms.insert(part.clone());
                    hard_ascii.insert(part);
                }
            }
            let compact = compact_ident(term);
            if compact.len() >= 2 {
                ascii_terms.insert(compact.clone());
                hard_ascii.insert(compact);
            }
        }
        for term in tokens.soft_expanded_terms.iter() {
            ascii_terms.insert(term.to_ascii_lowercase());
            for part in split_identifier(term) {
                if part.len() >= 2 {
                    ascii_terms.insert(part.to_ascii_lowercase());
                }
            }
        }
        ascii_terms.retain(|t| t.len() >= 2);

        // Seed with the rarest postings first: common terms (e.g. "order") add
        // noise and scanning cost, while a rare business term prunes hard.
        // Hard dictionary terms carry weight 2: an exact business-language
        // bridge (e.g. 部门前置喜报 -> depqzxibao) is by itself a strong seed,
        // while a shared CJK suffix is only weight 1.
        let mut seeds: Vec<(usize, u32, &str, &Box<[u32]>)> = Vec::new();
        for term in cjk_terms.iter() {
            if let Some(ids) = self.cjk_bigrams.get(term.as_str()) {
                seeds.push((ids.len(), 1, term.as_str(), ids));
            }
        }
        for term in ascii_terms.iter() {
            if let Some(ids) = self.ascii_terms.get(term.as_str()) {
                let weight = if hard_ascii.contains(term) { 2 } else { 1 };
                seeds.push((ids.len(), weight, term.as_str(), ids));
            }
        }
        seeds.sort_by_key(|(len, _, _, _)| *len);
        seeds.truncate(MAX_QUERY_TERMS);
        if seeds.is_empty() {
            return None;
        }

        let mut counts: HashMap<u32, u32> = HashMap::new();
        for (_, weight, _, ids) in &seeds {
            for idx in ids.iter().take(MAX_POSTINGS_PER_TERM) {
                *counts.entry(*idx).or_insert(0) += *weight;
            }
        }

        // Require two distinct query terms when the query has at least two
        // seeds. This is the prefilter that stops a shared "喜报" suffix from
        // pulling every sibling Xibao class into the scoring pass.
        let required = if seeds.len() >= 2 { 2 } else { 1 };
        let mut ranked: Vec<(SymbolId, u32)> = counts
            .into_iter()
            .filter(|(_, count)| *count >= required)
            .filter_map(|(idx, count)| {
                self.symbols
                    .get(idx as usize)
                    .copied()
                    .map(|id| (id, count))
            })
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1));
        // Apply the scope before the cap: a narrow `path:` query must not lose
        // its in-scope candidates because 5000 global hits filled the budget.
        ranked.retain(|(id, _)| {
            scope.is_none_or(|sc| {
                graph
                    .nodes
                    .get(id)
                    .is_some_and(|node| super::super::path_matches_scope(&node.file, sc))
            })
        });
        ranked.truncate(MAX_CANDIDATES);

        let candidates: HashSet<SymbolId> = ranked.into_iter().map(|(id, _)| id).collect();

        (!candidates.is_empty()).then_some(candidates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codeintel::bilingual_nlp::{parse_bilingual_query_with_thesaurus, DynamicThesaurus};
    use crate::codeintel::graph::{SymbolKind, Visibility};
    use std::path::PathBuf;

    fn node(id: u64, name: &str, doc: &str) -> crate::codeintel::graph::SymbolNode {
        crate::codeintel::graph::SymbolNode {
            id,
            name: name.into(),
            kind: SymbolKind::Class,
            visibility: Visibility::Public,
            file: std::sync::Arc::from(PathBuf::from(format!("backend/{name}.cs")).as_path()),
            start_line: 1,
            end_line: 10,
            docstring: Some(doc.into()),
            ..Default::default()
        }
    }

    #[test]
    fn shared_suffix_candidates_require_two_terms() {
        let mut graph = CodeGraph::new();
        graph.add_symbol(node(1, "DepQZXibao", "Render the poster"));
        graph.add_symbol(node(2, "PersonMLZTXibao", "个人美莱转推喜报"));
        graph.add_symbol(node(3, "DacuXibao", "大促喜报"));
        let index = CandidateIndex::build(&graph);

        let mut dt = DynamicThesaurus::default();
        dt.parse_and_append("部门前置喜报 = depqzxibao\n");
        let tokens = parse_bilingual_query_with_thesaurus("部门前置喜报", &dt);
        let candidates = index.candidates(&graph, &tokens, None).unwrap_or_default();
        assert!(
            candidates.contains(&1),
            "hard-expanded physical symbol must be a candidate: {candidates:?}"
        );
        assert!(
            !candidates.contains(&3),
            "a sibling matching only 喜报 must be filtered: {candidates:?}"
        );
    }

    #[test]
    fn ascii_identifier_query_finds_compact_name() {
        let mut graph = CodeGraph::new();
        graph.add_symbol(node(1, "BuildDouble11PromotionPlan", ""));
        graph.add_symbol(node(2, "UnrelatedService", ""));
        let index = CandidateIndex::build(&graph);
        let tokens = SearchTokens {
            raw_query: "double11".into(),
            words: vec!["double11".into()],
            ..Default::default()
        };
        let candidates = index.candidates(&graph, &tokens, None).unwrap_or_default();
        assert!(candidates.contains(&1), "{candidates:?}");
        assert!(!candidates.contains(&2), "{candidates:?}");
    }

    #[test]
    fn parallel_chunk_build_matches_large_graph_recall() {
        let mut graph = CodeGraph::new();
        for i in 1..=1200u64 {
            graph.add_symbol(node(
                i,
                &format!("WorkerService{i}"),
                "background telemetry dispatcher",
            ));
        }
        graph.add_symbol(node(
            9999,
            "UniquePhoenixInvoiceRouter",
            "billing settlement pipeline",
        ));
        let index = CandidateIndex::build(&graph);
        assert_eq!(index.total_symbols(), 1201);

        let dt = DynamicThesaurus::default();
        let tokens = parse_bilingual_query_with_thesaurus("PhoenixInvoice", &dt);
        let candidates = index.candidates(&graph, &tokens, None).unwrap_or_default();
        assert!(candidates.contains(&9999), "{candidates:?}");
    }
}
