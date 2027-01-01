//! Lightweight weighted BM25 retrieval over MCP tool metadata.
//!
//! Documents contain tool/server names, descriptions, parameter names and
//! descriptions, and enum values. JSON Schema structure keywords are excluded.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use crate::bilingual_nlp::{parse_bilingual_query_with_thesaurus, DynamicThesaurus};
use crate::paths::config_dir;

use super::client::McpToolInfo;
use super::tool::mcp_tool_full_name;

const NAME_WEIGHT: f64 = 8.0;
const SERVER_WEIGHT: f64 = 2.0;
const DESCRIPTION_WEIGHT: f64 = 3.0;
const PARAMETER_WEIGHT: f64 = 4.0;
const K1: f64 = 1.2;
const B: f64 = 0.75;

#[derive(Clone, Debug)]
pub struct ToolSearchHit {
    pub tool: McpToolInfo,
    pub score: f64,
}

#[derive(Clone, Debug)]
struct Document {
    tool: McpToolInfo,
    fields: [HashSet<String>; 4],
    name_compact: String,
}

pub struct ToolSearchIndex {
    documents: Vec<Document>,
    idf: HashMap<String, f64>,
    average_length: f64,
    thesaurus: DynamicThesaurus,
}

pub(crate) fn matches_exact_tool_query(tool: &McpToolInfo, query: &str) -> bool {
    let normalized_query = query.trim();
    if normalized_query.is_empty() {
        return false;
    }
    let alias = mcp_tool_full_name(&tool.server_name, &tool.tool_name);
    alias.eq_ignore_ascii_case(normalized_query)
        || tool.tool_name.eq_ignore_ascii_case(normalized_query)
        || format!("mcp__{}__{}", tool.server_name, tool.tool_name)
            .eq_ignore_ascii_case(normalized_query)
        || format!("{}__{}", tool.server_name, tool.tool_name)
            .eq_ignore_ascii_case(normalized_query)
}

impl ToolSearchIndex {
    pub fn build(tools: Vec<McpToolInfo>) -> Self {
        Self::build_with_thesaurus(tools, default_thesaurus(None))
    }

    pub fn build_for_project(
        tools: Vec<McpToolInfo>,
        project_dir: Option<&std::path::Path>,
    ) -> Self {
        Self::build_with_thesaurus(tools, default_thesaurus(project_dir))
    }

    fn build_with_thesaurus(tools: Vec<McpToolInfo>, thesaurus: DynamicThesaurus) -> Self {
        let documents: Vec<_> = tools
            .into_iter()
            .map(|tool| {
                let parameter_text = schema_search_text(&tool.input_schema);
                let fields = [
                    tokenize(&tool.tool_name),
                    tokenize(&tool.server_name),
                    tokenize(&tool.description),
                    tokenize(&parameter_text),
                ];
                let name_compact = tool.tool_name.to_ascii_lowercase().replace(['_', '-'], "");
                Document {
                    tool,
                    fields,
                    name_compact,
                }
            })
            .collect();
        let mut df: HashMap<String, usize> = HashMap::new();
        for document in &documents {
            for term in document.fields.iter().flatten() {
                *df.entry(term.clone()).or_default() += 1;
            }
        }
        let count = documents.len().max(1) as f64;
        let idf = df
            .into_iter()
            .map(|(term, frequency)| {
                let frequency = frequency as f64;
                (
                    term,
                    (1.0 + (count - frequency + 0.5) / (frequency + 0.5)).ln(),
                )
            })
            .collect();
        let total_length: usize = documents
            .iter()
            .map(|document| document.fields.iter().map(HashSet::len).sum::<usize>())
            .sum();
        let average_length = total_length as f64 / documents.len().max(1) as f64;
        Self {
            documents,
            idf,
            average_length,
            thesaurus,
        }
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<ToolSearchHit> {
        if self.documents.is_empty() || limit == 0 {
            return Vec::new();
        }
        let normalized_query = query.trim();
        if let Some(exact) = self.documents.iter().find(|document| {
            matches_exact_tool_query(&document.tool, normalized_query)
                || (!normalized_query.is_empty()
                    && document
                        .tool
                        .description
                        .eq_ignore_ascii_case(normalized_query))
        }) {
            return vec![ToolSearchHit {
                tool: exact.tool.clone(),
                score: 10_000.0,
            }];
        }

        let parsed = parse_bilingual_query_with_thesaurus(normalized_query, &self.thesaurus);
        let query_terms = query_term_weights(&parsed);
        if query_terms.is_empty() {
            return Vec::new();
        }
        let query_compact = normalized_query
            .chars()
            .filter(|character| character.is_ascii_alphanumeric())
            .flat_map(|character| character.to_lowercase())
            .collect::<String>();
        let weights = [
            NAME_WEIGHT,
            SERVER_WEIGHT,
            DESCRIPTION_WEIGHT,
            PARAMETER_WEIGHT,
        ];
        let mut hits = Vec::new();
        for document in &self.documents {
            let mut score = 0.0;
            let mut matched = HashSet::new();
            for (field_index, field) in document.fields.iter().enumerate() {
                let length = field.len().max(1) as f64;
                let normalization = K1 * (1.0 - B + B * length / self.average_length.max(1.0));
                for (term, query_weight) in &query_terms {
                    if !field.contains(term) {
                        continue;
                    }
                    matched.insert(term.as_str());
                    let idf = self.idf.get(term).copied().unwrap_or(0.0).max(0.05);
                    score += weights[field_index]
                        * query_weight
                        * idf
                        * ((K1 + 1.0) / (1.0 + normalization));
                }
            }
            if matched.is_empty() {
                continue;
            }
            let coverage = matched.len() as f64 / query_terms.len() as f64;
            score *= 0.25 + 0.75 * coverage;
            if !query_compact.is_empty()
                && query_compact.len() >= 4
                && document.name_compact.contains(&query_compact)
            {
                score += 20.0;
            }
            if score > 0.0 {
                hits.push(ToolSearchHit {
                    tool: document.tool.clone(),
                    score,
                });
            }
        }
        hits.sort_by(|left, right| {
            right
                .score
                .partial_cmp(&left.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    mcp_tool_full_name(&left.tool.server_name, &left.tool.tool_name).cmp(
                        &mcp_tool_full_name(&right.tool.server_name, &right.tool.tool_name),
                    )
                })
        });
        hits.truncate(limit);
        hits
    }
}

fn default_thesaurus(project_dir: Option<&std::path::Path>) -> DynamicThesaurus {
    let mut directories = vec![config_dir().join("thesaurus")];
    if let Some(project_dir) = project_dir {
        let project_thesaurus = project_dir.join(".jeikcode").join("thesaurus");
        if !directories.contains(&project_thesaurus) {
            directories.push(project_thesaurus);
        }
    }
    let mut thesaurus = DynamicThesaurus::new();
    thesaurus.parse_and_append(include_str!("../../assets/thesaurus/mcp.txt"));
    for directory in directories {
        thesaurus.load_from_dir(&directory);
    }
    thesaurus
}

fn query_term_weights(tokens: &crate::bilingual_nlp::SearchTokens) -> BTreeMap<String, f64> {
    let mut terms = BTreeMap::new();
    for term in &tokens.words {
        *terms.entry(term.clone()).or_insert(1.0) += 1.0;
    }
    for phrase in &tokens.cjk_phrases {
        if phrase.chars().count() >= 2 {
            *terms.entry(phrase.clone()).or_insert(0.65) += 0.65;
        }
    }
    for term in &tokens.hard_expanded_terms {
        *terms.entry(term.clone()).or_insert(0.8) += 0.8;
    }
    for term in &tokens.soft_expanded_terms {
        *terms.entry(term.clone()).or_insert(0.25) += 0.25;
    }
    for identifier in &tokens.code_identifiers {
        *terms.entry(identifier.to_ascii_lowercase()).or_insert(1.2) += 1.2;
    }
    terms
}

fn tokenize(text: &str) -> HashSet<String> {
    let mut terms = HashSet::new();
    for word in text.split_whitespace() {
        for part in crate::bilingual_nlp::split_identifier(word) {
            let lower = part.to_ascii_lowercase();
            if lower.chars().count() >= 2 {
                terms.insert(lower);
            }
        }
    }
    let mut ascii_run = String::new();
    let mut cjk_run = String::new();
    for character in text.chars() {
        if crate::bilingual_nlp::is_cjk(character) {
            if !ascii_run.is_empty() {
                add_ascii_run(&ascii_run, &mut terms);
                ascii_run.clear();
            }
            cjk_run.push(character);
        } else {
            if !cjk_run.is_empty() {
                add_cjk_run(&cjk_run, &mut terms);
                cjk_run.clear();
            }
            if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
                ascii_run.push(character);
            } else if !ascii_run.is_empty() {
                add_ascii_run(&ascii_run, &mut terms);
                ascii_run.clear();
            }
        }
    }
    if !ascii_run.is_empty() {
        add_ascii_run(&ascii_run, &mut terms);
    }
    if !cjk_run.is_empty() {
        add_cjk_run(&cjk_run, &mut terms);
    }
    terms
}

fn add_cjk_run(run: &str, terms: &mut HashSet<String>) {
    let characters: Vec<char> = run.chars().collect();
    if characters.len() >= 2 {
        for window in characters.windows(2) {
            terms.insert(window.iter().collect());
        }
    }
    if characters.len() >= 3 {
        for window in characters.windows(3) {
            terms.insert(window.iter().collect());
        }
    }
}

fn add_ascii_run(run: &str, terms: &mut HashSet<String>) {
    for word in run.split_whitespace() {
        for part in crate::bilingual_nlp::split_identifier(word) {
            let lower = part.to_ascii_lowercase();
            if lower.len() >= 2 {
                terms.insert(lower);
            }
        }
    }
}

fn schema_search_text(schema: &Value) -> String {
    let mut parts = Vec::new();
    collect_schema_text(schema, &mut parts);
    parts.join(" ")
}

fn collect_schema_text(value: &Value, parts: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                match key.as_str() {
                    "properties" => {
                        if let Some(properties) = child.as_object() {
                            for (name, schema) in properties {
                                parts.push(name.clone());
                                collect_schema_text(schema, parts);
                            }
                        }
                    }
                    "description" | "enum" | "title" => {
                        if let Some(text) = child.as_str() {
                            parts.push(text.to_string());
                        } else if let Some(values) = child.as_array() {
                            parts.extend(
                                values.iter().filter_map(Value::as_str).map(str::to_string),
                            );
                        }
                    }
                    "items" | "anyOf" | "oneOf" | "allOf" | "$defs" | "definitions" => {
                        collect_schema_text(child, parts);
                    }
                    _ => {}
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                collect_schema_text(value, parts);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(server: &str, name: &str, description: &str, schema: Value) -> McpToolInfo {
        McpToolInfo {
            server_name: server.into(),
            tool_name: name.into(),
            description: description.into(),
            input_schema: schema,
            read_only: false,
        }
    }

    #[test]
    fn exact_name_precedes_keyword_matches() {
        let index = ToolSearchIndex::build(vec![
            tool(
                "rea",
                "analyze_function",
                "Analyze a native function",
                json!({}),
            ),
            tool(
                "rea",
                "procedure_info",
                "Inspect procedure metadata",
                json!({}),
            ),
        ]);
        let hits = index.search("mcp__rea__analyze_function", 3);
        assert_eq!(hits[0].tool.tool_name, "analyze_function");
        assert_eq!(hits[0].score, 10_000.0);
    }

    #[test]
    fn synthetic_mcp_prefix_does_not_match_unrelated_tools() {
        let index = ToolSearchIndex::build(vec![
            tool(
                "rea",
                "analyze_function",
                "Analyze a native function",
                json!({}),
            ),
            tool(
                "rea",
                "procedure_info",
                "Inspect procedure metadata",
                json!({}),
            ),
        ]);
        assert!(index
            .search("mcp__other__totally_nonexistent", 3)
            .is_empty());

        let full = index.search("mcp__rea__analyze_function", 3);
        assert_eq!(full[0].tool.tool_name, "analyze_function");
        assert_eq!(full[0].score, 10_000.0);

        let half = index.search("rea__analyze_function", 3);
        assert_eq!(half[0].tool.tool_name, "analyze_function");
        assert_eq!(half[0].score, 10_000.0);
    }

    #[test]
    fn bilingual_intent_matches_tool_name_and_description() {
        let index = ToolSearchIndex::build(vec![
            tool(
                "rea",
                "analyze_function",
                "Analyze a native function",
                json!({}),
            ),
            tool("rea", "open_binary", "Open a binary image", json!({})),
        ]);
        let hits = index.search("分析函数", 3);
        assert_eq!(hits[0].tool.tool_name, "analyze_function");
    }

    #[test]
    fn english_description_terms_match_individual_words() {
        let index = ToolSearchIndex::build(vec![tool(
            "sample",
            "opaque",
            "Capture a visible webpage screenshot with the browser",
            json!({}),
        )]);
        assert_eq!(
            index.search("webpage screenshot", 3)[0].tool.tool_name,
            "opaque"
        );
    }

    #[test]
    fn project_thesaurus_extends_mcp_search_without_code_changes() {
        let project = tempfile::tempdir().unwrap();
        let thesaurus = project.path().join(".jeikcode").join("thesaurus");
        std::fs::create_dir_all(&thesaurus).unwrap();
        std::fs::write(
            thesaurus.join("mcp.txt"),
            "压力验证, 压测 = stresscheck, loadcheck\n",
        )
        .unwrap();
        let index = ToolSearchIndex::build_for_project(
            vec![tool(
                "custom",
                "run_stresscheck",
                "Run the project's stresscheck workflow",
                json!({}),
            )],
            Some(project.path()),
        );
        let hits = index.search("压力验证", 3);
        assert_eq!(hits[0].tool.tool_name, "run_stresscheck");
    }

    #[test]
    fn realistic_256_tool_catalog_keeps_exact_and_intent_recall() {
        let mut tools = vec![
            tool(
                "rea",
                "analyze_function",
                "Analyze one native function and return its pseudocode, calls, and references",
                json!({"type":"object","properties":{"procedure":{"type":"string","description":"Function name or address"}}}),
            ),
            tool(
                "rea",
                "batch_decompile",
                "Decompile multiple native functions in a batch",
                json!({"type":"object","properties":{"addresses":{"type":"array","items":{"type":"string"}}}}),
            ),
            tool(
                "rea",
                "inspect_pe_imports",
                "Inspect the imported functions declared by a PE binary",
                json!({"type":"object","properties":{"path":{"type":"string"}}}),
            ),
            tool(
                "rea",
                "capture_web_screenshot",
                "Capture the current visible viewport of a web page as a PNG image",
                json!({"type":"object","properties":{"target_id":{"type":"string"}}}),
            ),
            tool(
                "rea",
                "list_adb_processes",
                "List all running processes reported by the connected Android device",
                json!({"type":"object","properties":{"serial":{"type":"string"}}}),
            ),
            tool(
                "rea",
                "address_to_file_offset",
                "Map a virtual memory address to its original file offset",
                json!({"type":"object","properties":{"address":{"type":"string"}}}),
            ),
            tool(
                "rea",
                "search_strings",
                "Search extracted strings in the analyzed binary",
                json!({"type":"object","properties":{"query":{"type":"string"}}}),
            ),
            tool(
                "rea",
                "open_binary",
                "Open a local executable or binary for static analysis",
                json!({"type":"object","properties":{"path":{"type":"string"}}}),
            ),
        ];
        for index in 0..248 {
            tools.push(tool(
                "extensions",
                &format!("inspect_extension_{index:03}"),
                &format!("Inspect metadata and configuration for extension number {index}"),
                json!({"type":"object","properties":{"extension_id":{"type":"string"},"offset":{"type":"integer"}}}),
            ));
        }
        let index = ToolSearchIndex::build(tools);
        for hit in &index.documents {
            let alias = mcp_tool_full_name(&hit.tool.server_name, &hit.tool.tool_name);
            assert_eq!(
                index.search(&alias, 3)[0].tool.tool_name,
                hit.tool.tool_name
            );
            assert_eq!(
                index.search(&hit.tool.description, 3)[0].tool.tool_name,
                hit.tool.tool_name
            );
        }
        for (query, expected) in [
            ("分析函数", "analyze_function"),
            ("反编译函数", "batch_decompile"),
            ("inspect PE imports", "inspect_pe_imports"),
            ("屏幕截图", "capture_web_screenshot"),
            ("运行进程", "list_adb_processes"),
            ("内存地址", "address_to_file_offset"),
            ("搜索字符串", "search_strings"),
            ("打开二进制", "open_binary"),
        ] {
            let hits = index.search(query, 3);
            assert!(
                hits.iter().any(|hit| hit.tool.tool_name == expected),
                "{query} should recall {expected}; got {:?}",
                hits.iter()
                    .map(|hit| hit.tool.tool_name.as_str())
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn parameter_names_are_searchable_without_schema_structure_noise() {
        let index = ToolSearchIndex::build(vec![
            tool(
                "rea",
                "first",
                "First tool",
                json!({"type":"object","properties":{"chromosome":{"type":"string","description":"A chromosome identifier"}}}),
            ),
            tool("rea", "second", "Second tool", json!({"type":"object"})),
        ]);
        let hits = index.search("chromosome", 3);
        assert_eq!(hits[0].tool.tool_name, "first");
    }
}
