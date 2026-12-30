/// JSON repair utilities for malformed LLM tool-call output.
///
/// LLMs frequently produce JSON with issues such as trailing commas, single quotes,
/// unquoted keys, invalid backslash escapes, and markdown code fences.
/// These functions attempt to repair such output before falling back to
/// last-resort key-value extraction.

const MAX_REPAIR_BYTES: usize = 512 * 1024;

/// True iff `name` matches the canonical edit tool name (`"edit"`) or legacy alias (`"edit_file"`).
#[inline]
pub fn is_edit_tool_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("edit") || name.eq_ignore_ascii_case("edit_file")
}

/// Normalize tool-call arguments into valid JSON before execution.
///
/// Runs the repair chain: direct parse → repair_json → tool-specific extractor →
/// generic key-value extraction. Returns the original string unchanged if all
/// strategies fail (caller can then surface a parse error to the model).
///
/// `tool_name` selects a specialized extractor when available (e.g. `edit_file`
/// which may contain unescaped source code in `old_string`/`new_string`).
pub fn repair_tool_args(tool_name: &str, args: &str) -> String {
    // Defense-in-depth bound. Repair is best-effort salvage of weak-model
    // output: a multi-hundred-KB argument is either already-valid (the tool
    // parses it directly) or hopeless — don't run the structural passes over a
    // giant blob. The passes below are O(N), but this caps total work and
    // allocation on pathological input and is a hard ceiling for the middleware
    // (which runs synchronously on the host thread under panic=abort).
    if args.len() > MAX_REPAIR_BYTES {
        return args.to_string();
    }

    // Validate the original edits before any repair can close or discard a cut
    // hunk. A complete sibling must never authorize a partial edits request.
    if is_edit_tool_name(tool_name) && original_edits_are_incomplete(args) {
        return args.to_string();
    }

    // Pre-pass: rescue ambiguous Windows paths BEFORE any JSON parsing
    // touches them. `{"file_path": "D:\test\foo.py"}` is *valid* JSON
    // (`\t` and `\f` are spec-legal escapes), so the fast path would
    // hand it straight to `serde_json::from_str`, which would decode
    // `D:<TAB>est<FF>oo.py` and write to the wrong file. The pre-pass
    // detects drive-letter strings and double-escapes their ambiguous
    // `\X` sequences so the resulting JSON encodes the path the model
    // actually meant. Idempotent on already-correctly-escaped input.
    let lossless = if is_edit_tool_name(tool_name) {
        normalize_complete_edit_quotes(args)
            .map(|raw| strip_complete_edit_trailing_commas(&raw))
            .ok()
            .filter(|raw| serde_json::from_str::<serde_json::Value>(raw).is_ok())
    } else {
        None
    };
    let pre = pre_escape_windows_paths_in_json(lossless.as_deref().unwrap_or(args));

    // Fast path: already valid JSON.
    if serde_json::from_str::<serde_json::Value>(&pre).is_ok() {
        return pre;
    }
    // Generic JSON repair (trailing commas, unquoted keys, fence strip, etc.).
    let repaired = repair_json(&pre);
    if serde_json::from_str::<serde_json::Value>(&repaired).is_ok() {
        return repaired;
    }
    // Specialized: edit/edit_file often ships source code with unescaped quotes/newlines.
    // Case-insensitive and covers both canonical `"edit"` and legacy alias `"edit_file"`
    // (the middleware passes the resolved tool's canonical name — see `RepairToolArgsMiddleware`).
    if is_edit_tool_name(tool_name) {
        if let Some(v) = extract_edit_file_args(&pre) {
            if let Ok(s) = serde_json::to_string(&v) {
                return s;
            }
        }
    }
    // Last resort: key-value field extraction. Only return this if it actually
    // recovered something — an empty object is no better than the original garbage.
    let extracted = extract_json_fields(&pre);
    if let Some(obj) = extracted.as_object() {
        if !obj.is_empty() {
            if let Ok(s) = serde_json::to_string(&extracted) {
                return s;
            }
        }
    }
    args.to_string()
}

// Repair syntax only after proving the entire candidate is structurally complete.
// In particular, repair_json must not close cut strings/containers or extract a
// complete prefix while silently discarding a truncated later hunk.
fn parse_candidate(raw: &str) -> Result<serde_json::Value, serde_json::Error> {
    let original = serde_json::from_str::<serde_json::Value>(raw);
    if original.is_ok() || raw.len() > MAX_REPAIR_BYTES {
        return original;
    }
    let quote = if !raw.contains('"') && raw.contains('\'') {
        '\''
    } else {
        '"'
    };
    let mut in_string = false;
    let mut escaped = false;
    let mut stack = Vec::new();
    let mut started = false;
    let mut finished = false;
    for ch in raw.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                in_string = false;
            }
            continue;
        }
        if ch.is_whitespace() {
            continue;
        }
        if finished {
            return original;
        }
        match ch {
            c if c == quote && started => in_string = true,
            '{' | '[' => {
                started = true;
                stack.push(ch);
                if stack.len() > MAX_COMPLETE_EDITS_DEPTH {
                    return original;
                }
            }
            '}' | ']' => {
                let expected = if ch == '}' { '{' } else { '[' };
                if stack.pop() != Some(expected) {
                    return original;
                }
                finished = stack.is_empty();
            }
            _ if !started => return original,
            _ => {}
        }
    }
    if in_string || !stack.is_empty() || !finished {
        return original;
    }
    serde_json::from_str(&repair_json(raw))
}

/// Decode one stringified JSON layer for top-level fields whose tool schema
/// requires an array or object.
///
/// Some OpenAI-compatible providers emit otherwise-valid arguments such as
/// `{"todos":"[{...}]"}`. The ordinary repair fast path cannot distinguish
/// that provider defect from an intentional string, so this pass is explicitly
/// schema-bound: string fields are never touched, nested fields are not walked,
/// and the decoded value must have the required container kind.
fn repair_stringified_structured_fields(args: &str, schema: &serde_json::Value) -> String {
    if args.len() > MAX_REPAIR_BYTES {
        return args.to_string();
    }
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(args) else {
        return args.to_string();
    };
    let (Some(arguments), Some(properties)) = (
        value.as_object_mut(),
        schema
            .get("properties")
            .and_then(serde_json::Value::as_object),
    ) else {
        return args.to_string();
    };

    let mut changed = false;
    for (name, property_schema) in properties {
        let Some(raw) = arguments.get(name).and_then(serde_json::Value::as_str) else {
            continue;
        };
        let mut types = std::collections::BTreeSet::new();
        collect_schema_types(property_schema, &mut types, 0);
        // A union that explicitly permits strings is ambiguous; preserve it.
        if types.contains("string") {
            continue;
        }
        let wants_array = types.contains("array");
        let wants_object = types.contains("object");
        if !wants_array && !wants_object {
            continue;
        }
        let decoded = if name == "edits" {
            parse_complete_edits_string(raw)
        } else {
            parse_candidate(raw).map_err(|e| e.to_string())
        };
        let Ok(decoded) = decoded else {
            // `string[]` fields (custom search `paths`, …): a bare path is a 1-element list.
            if wants_array && schema_items_are_strings(property_schema) && !raw.trim().is_empty() {
                arguments.insert(name.clone(), serde_json::Value::Array(vec![raw.into()]));
                changed = true;
            }
            continue;
        };
        if (wants_array && decoded.is_array()) || (wants_object && decoded.is_object()) {
            arguments.insert(name.clone(), decoded);
            changed = true;
        }
    }

    // Schema TYPE-layer repair (grok-inspired absorption): weak models emit
    // JSON-legal but type-wrong values — `"quantity":"3"` for an integer field,
    // `"retry":"true"` for boolean. The syntax layer above cannot fix these
    // (they parse fine); this pass coerces string values to the schema's
    // expected scalar type (number/integer/boolean) when unambiguous.
    // String-only unions stay untouched (ambiguous); `null` is left alone
    // (serde handles it). Never touches non-string values.
    for (name, property_schema) in properties {
        let Some(raw) = arguments.get(name) else {
            continue;
        };
        let Some(s) = raw.as_str() else { continue };
        let mut types = std::collections::BTreeSet::new();
        collect_schema_types(property_schema, &mut types, 0);
        // A union that explicitly permits strings is ambiguous; preserve it.
        if types.contains("string") {
            continue;
        }
        let coerced = if types.contains("boolean") && !types.contains("number") {
            match s.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Some(serde_json::Value::Bool(true)),
                "false" | "0" | "no" | "off" => Some(serde_json::Value::Bool(false)),
                _ => None,
            }
        } else if types.contains("number") || types.contains("integer") {
            let t = s.trim();
            if let Ok(n) = t.parse::<i64>() {
                if types.contains("integer") {
                    Some(serde_json::Value::Number(n.into()))
                } else {
                    serde_json::Number::from_f64(n as f64).map(serde_json::Value::Number)
                }
            } else if let Ok(f) = t.parse::<f64>() {
                serde_json::Number::from_f64(f).map(serde_json::Value::Number)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(v) = coerced {
            arguments.insert(name.clone(), v);
            changed = true;
        }
    }

    if changed {
        serde_json::to_string(&value).unwrap_or_else(|_| args.to_string())
    } else {
        args.to_string()
    }
}

/// Route unmistakably-native PowerShell scripts through the bash tool's native
/// PowerShell mode on Windows. This is deliberately narrow: generic `$name`,
/// pipes, redirects, and command names are not enough because they are valid in
/// POSIX shells too. The repair only absorbs the common model mistake where a
/// PowerShell cmdlet/pipe variable was emitted while `shell` was omitted (or
/// left at its schema default), which would otherwise let Git Bash expand `$_`
/// before PowerShell ever sees it.
/// Protocol- and platform-independent shell argument repair and routing.
/// 1. Self-heals missing `command` when the model passes `cmd`.
/// 2. Self-heals trailing unclosed quotes in inline scripts (e.g. `python -c "..."` missing closing quote)
///    to eliminate Bash "unexpected EOF while looking for matching" errors.
/// 3. On Windows, normalizes shell aliases and routes unmistakable PowerShell/cmd commands.
fn repair_and_route_shell_args(tool_name: &str, args: &str) -> String {
    if !super::is_shell_tool_name(tool_name) {
        return args.to_string();
    }
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(args) else {
        return args.to_string();
    };
    let Some(object) = value.as_object_mut() else {
        return args.to_string();
    };
    let mut changed = false;

    // 1. 协议无关/跨平台的命令与工作目录字段自愈（兼容 cmd / CommandLine / Command 等别名）。
    //    别名集合定义在 `shell_names`，与门禁/策略/展示共用同一真源。
    //    即使 canonical 字段已存在，也要删除同义别名，否则 serde alias 会报 duplicate field。
    if crate::shell_names::collapse_alias_field_keys(
        object,
        crate::shell_names::SHELL_COMMAND_KEY,
        crate::shell_names::SHELL_COMMAND_ALIASES,
    ) {
        changed = true;
    }
    if crate::shell_names::collapse_alias_field_keys(
        object,
        crate::shell_names::SHELL_CWD_KEY,
        crate::shell_names::SHELL_CWD_ALIASES,
    ) {
        changed = true;
    }

    // 1b. summary 兼容别名（含常见拼写错误 decripiton / description）归一化。
    //     仅当 canonical `summary` 缺失时提升别名，已有 summary 时保持原样。
    let has_summary = object
        .keys()
        .any(|key| key.eq_ignore_ascii_case(crate::shell_names::SHELL_SUMMARY_KEY));
    if !has_summary {
        let mut found_summary: Option<(String, serde_json::Value)> = None;
        'summary_aliases: for alias in crate::shell_names::SHELL_SUMMARY_ALIASES {
            for (key, value) in object.iter() {
                if key.eq_ignore_ascii_case(alias) && value.is_string() {
                    found_summary = Some((key.clone(), value.clone()));
                    break 'summary_aliases;
                }
            }
        }
        if let Some((key, value)) = found_summary {
            object.remove(&key);
            object.insert(crate::shell_names::SHELL_SUMMARY_KEY.into(), value);
            changed = true;
        }
    }

    // 2. 引号平衡与跨语言内联脚本转义自愈：
    //    a) 自动自愈内联解释器脚本（Python, Node/Vue, C/C++, Java, C#, Rust, Go 等）单引号内的非合规 \' 转义为标准 '\''
    //    b) 自动自愈双引号内的孤立反引号（`），阻断 Bash 命令替换 EOF 错误
    //    c) 自动修复尾部缺失的闭合引号，阻断 Bash unexpected EOF
    if let Some(command) = object.get("command").and_then(serde_json::Value::as_str) {
        let mut cur = command.to_string();
        if let Some(healed_cmd) = crate::process_utils::heal_inline_script_single_quotes(&cur) {
            cur = healed_cmd;
            changed = true;
        }
        if let Some(healed_cmd) = heal_inline_script_backticks(&cur) {
            cur = healed_cmd;
            changed = true;
        }
        if let Some(healed_cmd) = heal_unclosed_quotes(&cur) {
            cur = healed_cmd;
            changed = true;
        }
        if changed {
            object.insert("command".into(), serde_json::Value::String(cur));
        }
    }

    // 3. Windows 平台特有的原生 Shell 别名归一化与自动路由
    #[cfg(target_os = "windows")]
    {
        if let Some(shell) = object
            .get("shell")
            .and_then(serde_json::Value::as_str)
            .map(str::to_ascii_lowercase)
        {
            let canonical = match shell.as_str() {
                "powershell.exe" | "pwsh" | "pwsh.exe" | "ps" => Some("powershell"),
                "cmd.exe" | "command_prompt" => Some("cmd"),
                _ => None,
            };
            if let Some(canonical) = canonical {
                object.insert(
                    "shell".into(),
                    serde_json::Value::String(canonical.to_string()),
                );
                changed = true;
            }
        }
        let shell_is_default = object
            .get("shell")
            .and_then(serde_json::Value::as_str)
            .is_none_or(|shell| shell.eq_ignore_ascii_case("default"));

        if shell_is_default {
            if let Some(command) = object.get("command").and_then(serde_json::Value::as_str) {
                let inferred = if looks_unmistakably_powershell(command) {
                    Some("powershell")
                } else if looks_unmistakably_cmd(command) {
                    Some("cmd")
                } else {
                    None
                };
                if let Some(inf) = inferred {
                    object.insert(
                        "shell".to_string(),
                        serde_json::Value::String(inf.to_string()),
                    );
                    changed = true;
                }
            }
        }
    }

    if changed {
        serde_json::to_string(&value).unwrap_or_else(|_| args.to_string())
    } else {
        args.to_string()
    }
}

/// 检测并自动补齐末尾未闭合的单双引号（专为截断的内联脚本如 python -c / node -e 自愈）
fn heal_unclosed_quotes(cmd: &str) -> Option<String> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for ch in trimmed.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && !in_single {
            escaped = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
        } else if ch == '"' && !in_single {
            in_double = !in_double;
        }
    }

    if in_double || in_single {
        let mut fixed = trimmed.to_string();
        if in_single {
            fixed.push('\'');
        }
        if in_double {
            fixed.push('"');
        }
        return Some(fixed);
    }
    None
}

/// 自动转义双引号内包含的孤立反引号（`），阻断 Bash 命令替换引发的 `unexpected EOF while looking for matching ``'`
fn heal_inline_script_backticks(cmd: &str) -> Option<String> {
    crate::process_utils::escape_unquoted_backticks_in_inline_script(cmd)
}

fn looks_unmistakably_powershell(command: &str) -> bool {
    let lower = command.trim_start().to_ascii_lowercase();
    // Do not reinterpret an explicit nested shell invocation. Its quoting is
    // user/model-authored and unwrapping it would be a semantics-changing repair.
    if [
        "powershell ",
        "powershell.exe ",
        "pwsh ",
        "pwsh.exe ",
        "cmd ",
        "cmd.exe ",
        "bash ",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
    {
        return false;
    }
    const SIGNALS: &[&str] = &[
        "get-ciminstance",
        "get-process",
        "get-childitem",
        "where-object",
        "foreach-object",
        "select-object",
        "format-table",
        "format-list",
        "convertto-json",
        "convertfrom-json",
        "invoke-webrequest",
        "invoke-restmethod",
        "test-path",
        "resolve-path",
        "get-content",
        "set-content",
        "remove-item",
        "new-item",
        "copy-item",
        "move-item",
        "get-service",
        "get-command",
        "$psversiontable",
        "$env:",
        "$_.",
        "${_}.",
    ];
    SIGNALS.iter().any(|signal| lower.contains(signal))
}

fn looks_unmistakably_cmd(command: &str) -> bool {
    let lower = command.trim_start().to_ascii_lowercase();
    if [
        "powershell ",
        "powershell.exe ",
        "pwsh ",
        "pwsh.exe ",
        "cmd ",
        "cmd.exe ",
        "bash ",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
    {
        return false;
    }
    lower.starts_with("for /f ")
        || lower.starts_with("if exist ")
        || lower.starts_with("if not exist ")
        || lower.starts_with("set /a ")
        || lower.starts_with("set /p ")
        || lower.starts_with("dir /b")
        || lower.contains("%errorlevel%")
        || lower.contains("%cd%")
        || lower.contains("%~dp0")
}

fn collect_schema_types(
    schema: &serde_json::Value,
    types: &mut std::collections::BTreeSet<String>,
    depth: u8,
) {
    if depth > 8 {
        return;
    }
    if let Some(kind) = schema.get("type") {
        match kind {
            serde_json::Value::String(kind) => {
                types.insert(kind.clone());
            }
            serde_json::Value::Array(kinds) => {
                types.extend(
                    kinds
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned),
                );
            }
            _ => {}
        }
    }
    for keyword in ["anyOf", "oneOf", "allOf"] {
        if let Some(branches) = schema.get(keyword).and_then(serde_json::Value::as_array) {
            for branch in branches {
                collect_schema_types(branch, types, depth + 1);
            }
        }
    }
}

fn schema_items_are_strings(property_schema: &serde_json::Value) -> bool {
    let Some(items) = property_schema.get("items") else {
        return false;
    };
    let mut types = std::collections::BTreeSet::new();
    collect_schema_types(items, &mut types, 0);
    types.contains("string") && !types.contains("object") && !types.contains("array")
}

/// Decode one stringified JSON layer for a top-level field whose public schema is
/// an array. Hidden compatibility — never advertised:
/// - `"[{...}]"` / `[...]` with raw newlines (via `repair_json`)
/// - a single object → one-element array
/// - when `wrap_plain_string`, a bare string (`"src/a.rs"`) → `["src/a.rs"]`
pub(crate) fn decode_lenient_array_field(
    root: &mut serde_json::Value,
    field: &str,
    wrap_plain_string: bool,
) {
    let Some(obj) = root.as_object_mut() else {
        return;
    };
    let Some(raw) = obj.get(field).cloned() else {
        return;
    };
    match raw {
        serde_json::Value::Array(_) => {}
        serde_json::Value::Object(_) => {
            obj.insert(field.to_string(), serde_json::Value::Array(vec![raw]));
        }
        serde_json::Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                obj.insert(field.to_string(), serde_json::Value::Array(vec![]));
                return;
            }
            let parsed = parse_candidate(t);
            match parsed {
                Ok(v) if v.is_array() => {
                    obj.insert(field.to_string(), v);
                }
                Ok(v) if v.is_object() => {
                    obj.insert(field.to_string(), serde_json::Value::Array(vec![v]));
                }
                _ if wrap_plain_string => {
                    obj.insert(field.to_string(), serde_json::json!([s]));
                }
                _ => {}
            }
        }
        _ => {}
    }
}

/// `string[]` serde helper: array, single string, or stringified JSON array.
pub(crate) fn deserialize_lenient_string_list<'de, D>(d: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    let value = Option::<serde_json::Value>::deserialize(d)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(Vec::new()),
        Some(serde_json::Value::Array(items)) => items
            .into_iter()
            .map(|v| match v {
                serde_json::Value::String(s) => Ok(s),
                other => Ok(other.to_string().trim_matches('"').to_string()),
            })
            .collect(),
        Some(serde_json::Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                return Ok(Vec::new());
            }
            let parsed = serde_json::from_str::<serde_json::Value>(t)
                .or_else(|_| serde_json::from_str(&repair_json(t)));
            match parsed {
                Ok(serde_json::Value::Array(items)) => items
                    .into_iter()
                    .map(|v| match v {
                        serde_json::Value::String(s) => Ok(s),
                        other => Ok(other.to_string().trim_matches('"').to_string()),
                    })
                    .collect(),
                _ => Ok(vec![s]),
            }
        }
        Some(_) => Ok(Vec::new()),
    }
}

/// Pre-escape ambiguous backslash sequences inside JSON string literals
/// that look like Windows paths.
///
/// Why: `{"file_path": "D:\test\foo.py"}` parses as valid JSON, but
/// `serde_json` decodes `\t`→TAB and `\f`→FF, corrupting the path. The
/// model almost certainly meant literal backslashes. KEY-SCOPED: this only
/// applies to the VALUE of a path-typed key (`file_path`/`path`) that contains
/// a drive-letter prefix (`[A-Za-z]:[\\/]`), where it treats the bare `\X`
/// (X ∈ {t,n,r,b,f,u}) as a literal backslash and doubles it. A `\n`/`\t` in a
/// `content`/`old_string` value is left as the model's intended JSON escape —
/// rewriting there silently corrupted valid code/text.
///
/// Idempotent: already-correctly-escaped `\\` is preserved (the second
/// backslash is consumed as part of the escape pair, not a fresh one).
/// JSON-legal `\"` and `\/` are also passed through verbatim.
///
/// Heuristic precision: the drive-letter detector requires the alpha
/// char to be a *single* letter (not the tail of a longer word), so
/// strings like `"category:\nimportant"` don't trip it — the byte
/// preceding the alpha must not itself be alphabetic.
fn pre_escape_windows_paths_in_json(s: &str) -> String {
    // KEY-SCOPED: only the VALUE of a path-typed key is eligible for the rewrite.
    // A `\n`/`\t` inside `content`/`old_string`/`new_string` (or any non-path
    // value) is almost always an intended JSON escape, not a path separator;
    // rewriting there silently corrupted valid model output (a code blob with a
    // drive-label + newline like `print('C:\ndone')` became literal `\n`).
    // `file_path`/`path` are the file-targeting keys where a lone-backslash drive
    // path is genuinely ambiguous and worth disambiguating.
    const PATH_KEYS: &[&str] = &["path", "file_path", "target_file", "filePath", "filename"];

    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(n + 16);
    let mut i = 0;
    // The most recently seen object key. A string is a KEY when the next
    // non-whitespace char after it is `:`; otherwise it is a VALUE whose key is
    // `current_key` (carries across array elements, reset by the next real key).
    let mut current_key: Option<String> = None;
    while i < n {
        if chars[i] != '"' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        // Opening quote — find the matching close, honoring JSON
        // backslash escapes so `\"` doesn't terminate.
        let body_start = i + 1;
        let mut j = body_start;
        while j < n {
            if chars[j] == '\\' && j + 1 < n {
                j += 2;
                continue;
            }
            if chars[j] == '"' {
                break;
            }
            j += 1;
        }
        let body_end = j.min(n);
        let body: String = chars[body_start..body_end].iter().collect();
        let after = if body_end < n { body_end + 1 } else { body_end };

        // Key vs value: peek past the close quote and any whitespace for `:`.
        let mut k = after;
        while k < n && chars[k].is_whitespace() {
            k += 1;
        }
        let is_key = k < n && chars[k] == ':';

        out.push('"');
        if is_key {
            out.push_str(&body);
            current_key = Some(body);
        } else {
            let is_path_value = current_key
                .as_deref()
                .is_some_and(|kk| PATH_KEYS.iter().any(|p| kk.eq_ignore_ascii_case(p)));
            if is_path_value && looks_like_windows_path(&body) {
                rewrite_windows_path_body(&body, &mut out);
            } else {
                out.push_str(&body);
            }
        }
        if body_end < n {
            out.push('"');
            i = body_end + 1;
        } else {
            i = body_end;
        }
    }
    out
}

/// True iff `s` contains an **under-escaped** Windows drive-letter path
/// prefix (`[A-Za-z]:\` with a *single* backslash) in a path-shaped context.
///
/// Required context: the drive letter is at the start of the body,
/// or the byte before it is `\` (UNC long-path `\\?\D:\…`), `'`,
/// or `"` (quoted path literal embedded in code). Without this
/// guard, natural-language strings whose contents happen to match
/// the alpha-colon-backslash shape — e.g. `class A:\n`, `case X:\n`,
/// `Section B:\nContent` — would be misread as Windows paths and
/// every `\n`/`\t` in the body would be doubled to a literal
/// backslash+letter, corrupting the file. The earlier
/// "preceded-by-alphabetic" guard only ruled out multi-letter
/// words like `category:\n`; single-letter labels slipped through
/// and broke `write_file` on common Python sources.
///
/// **Single-backslash requirement (the 审核 / Windows-desktop bug).**
/// Only a *lone* `\` after the colon can mis-decode under `serde_json`
/// (`D:\test` → `D:<TAB>est`). Two cases must NOT trigger the body
/// rewrite, because rewriting then doubles every real `\n`/`\t`
/// elsewhere in the same string:
/// * `X:/…` forward-slash paths — never escape-ambiguous.
/// * `X:\\…` already-escaped paths — valid JSON that decodes
///   correctly. A multi-line `content`/`old_string` blob frequently
///   *contains* such a path (`excel_path = r'C:\\Users\\…\\文章.xlsx'`)
///   right next to real `\n` newlines; firing here doubled all of
///   them and landed a 30-line script on disk as ONE line of literal
///   backslash-n → broken Python → the agent looped forever trying
///   to "fix the encoding". Gate on the lone backslash so the
///   correctly-escaped path leaves the surrounding newlines intact.
fn looks_like_windows_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 3 {
        return false;
    }
    for i in 0..bytes.len().saturating_sub(2) {
        if !bytes[i].is_ascii_alphabetic() {
            continue;
        }
        if bytes[i + 1] != b':' {
            continue;
        }
        // Only a single backslash is ambiguous. `/` and `\\` decode
        // correctly already — see the doc note above.
        if bytes[i + 2] != b'\\' {
            continue;
        }
        if bytes.get(i + 3) == Some(&b'\\') {
            continue;
        }
        // Path-context guard: only accept at start of body, or
        // immediately after a path-shaped delimiter. Everything
        // else (whitespace, alpha, punctuation, JSON escapes) is
        // a false-positive surface for prose content.
        if i > 0 {
            let prev = bytes[i - 1];
            if !matches!(prev, b'\\' | b'"' | b'\'') {
                continue;
            }
        }
        return true;
    }
    false
}

/// Walk an already-extracted JSON string body (between but not
/// including the surrounding quotes) and double any bare `\X` that
/// `looks_like_windows_path` flagged as ambiguous, while leaving
/// already-escaped sequences alone.
fn rewrite_windows_path_body(body: &str, out: &mut String) {
    let chars: Vec<char> = body.chars().collect();
    let mut k = 0;
    while k < chars.len() {
        if chars[k] != '\\' {
            out.push(chars[k]);
            k += 1;
            continue;
        }
        match chars.get(k + 1).copied() {
            Some('\\') => {
                // Already escaped — preserve both bytes.
                out.push_str("\\\\");
                k += 2;
            }
            Some(c @ ('"' | '/' | 'u')) => {
                // JSON-legal escape unrelated to single-char ambiguity
                // — preserve verbatim.
                //
                // `\u` is the JSON Unicode escape `\uXXXX` (always 6
                // chars total, 4 hex digits follow). Unlike `\t`/`\n`/
                // `\r`/`\b`/`\f` — single-letter shortcuts that a
                // Windows path could naturally produce as
                // backslash+letter — `\u` is unambiguous: a Windows
                // path containing literal `\u` is impossible (drive
                // letter + `:` + `\` then directory char; no shell or
                // model would normalise a directory called "u…" to a
                // `\u` glyph). Treating `\u` as ambiguous corrupted
                // legitimate Unicode escapes inside drive-letter
                // strings: `"D:A\foo"` → `"D:\\u0041\\foo"`
                // decoded to literal `D:A\foo` instead of `D:A\foo`.
                out.push('\\');
                out.push(c);
                k += 2;
            }
            Some(c @ ('t' | 'n' | 'r' | 'b' | 'f')) => {
                // Ambiguous in Windows-path context: model meant a
                // literal backslash, not a JSON escape. Double the
                // backslash so the JSON parser decodes `\X` back to
                // the two chars `\` and X.
                out.push_str("\\\\");
                out.push(c);
                k += 2;
            }
            Some(other) => {
                // Invalid JSON escape — leave for repair_json to fix.
                out.push('\\');
                out.push(other);
                k += 2;
            }
            None => {
                out.push('\\');
                k += 1;
            }
        }
    }
}

/// For each position in `chars`, true iff that char is structural
/// JSON (outside any string body). The surrounding `"` chars themselves
/// are considered structural; everything between them — including
/// escape pairs like `\"` and `\n` — is non-structural so structural
/// passes don't mistake string content for grammar.
///
/// Used by the unquoted-key fix, trailing-comma removal, and brace
/// balance to skip work that would otherwise corrupt strings whose
/// contents look like JSON fragments (source code with `{`/`,}`/
/// `class:`/etc.).
fn structural_mask(chars: &[char]) -> Vec<bool> {
    let mut mask = vec![true; chars.len()];
    let mut in_string = false;
    let mut i = 0;
    while i < chars.len() {
        if !in_string {
            if chars[i] == '"' {
                in_string = true;
            }
            i += 1;
            continue;
        }
        if chars[i] == '\\' && i + 1 < chars.len() {
            mask[i] = false;
            mask[i + 1] = false;
            i += 2;
            continue;
        }
        if chars[i] == '"' {
            in_string = false;
            i += 1;
            continue;
        }
        mask[i] = false;
        i += 1;
    }
    mask
}

fn escape_unescaped_control_chars_in_strings(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";

    let chars: Vec<char> = s.chars().collect();
    let mask = structural_mask(&chars);
    let mut escaped = String::with_capacity(s.len());

    for (i, c) in chars.into_iter().enumerate() {
        if mask[i] {
            escaped.push(c);
            continue;
        }

        match c {
            '\u{0008}' => escaped.push_str("\\b"),
            '\t' => escaped.push_str("\\t"),
            '\n' => escaped.push_str("\\n"),
            '\u{000c}' => escaped.push_str("\\f"),
            '\r' => escaped.push_str("\\r"),
            '\u{0000}'..='\u{001f}' => {
                let byte = c as usize;
                escaped.push_str("\\u00");
                escaped.push(HEX[byte >> 4] as char);
                escaped.push(HEX[byte & 0x0f] as char);
            }
            _ => escaped.push(c),
        }
    }

    escaped
}

/// 剥离最外层的 Markdown 代码块、XML 标签或前置后置闲聊文本，提取纯净 JSON
fn extract_outermost_json(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return None;
    }
    // 检测 Markdown 代码块 ```json ... ``` 或 ``` ... ```
    if let Some(start) = trimmed.find("```") {
        let after_fence = &trimmed[start + 3..];
        let content_start = if let Some(nl) = after_fence.find('\n') {
            start + 3 + nl + 1
        } else {
            start + 3
        };
        if let Some(end) = trimmed[content_start..].rfind("```") {
            let inner = trimmed[content_start..content_start + end].trim();
            if (inner.starts_with('{') && inner.ends_with('}'))
                || (inner.starts_with('[') && inner.ends_with(']'))
            {
                return Some(inner.to_string());
            }
        }
    }
    // 检测 XML 标签包裹或自然语言闲聊包裹，如 <arguments>{...}</arguments> 或 Here is the JSON: {...}
    if let Some(first_brace) = trimmed.find('{') {
        if let Some(last_brace) = trimmed.rfind('}') {
            if last_brace > first_brace {
                return Some(trimmed[first_brace..=last_brace].to_string());
            }
        }
    }
    if let Some(first_bracket) = trimmed.find('[') {
        if let Some(last_bracket) = trimmed.rfind(']') {
            if last_bracket > first_bracket {
                return Some(trimmed[first_bracket..=last_bracket].to_string());
            }
        }
    }
    None
}

/// 替换仅位于 JSON 结构外部的全角标点与中文引号
/// 关键安全保障：通过 structural_mask 判定，严格仅在普通字符串外部生效。
/// 任何位于双引号字符串内部的中文冒号（：）、逗号（，）、顿号（、）、中文双引号（“”）
/// 均属于合法正文内容（如 Markdown、文件正文、代码），绝对保持原汁原味，不作任何替换！
fn normalize_structural_punctuation(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mask = structural_mask(&chars);
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        if mask[i] {
            match c {
                '\u{201C}' | '\u{201D}' => out.push('"'), // 中文双引号 “ ” (仅在结构层生效)
                '\u{2018}' | '\u{2019}' => out.push('\''), // 中文单引号 ‘ ’ (仅在结构层生效)
                '\u{FF1A}' => out.push(':'),              // 全角冒号 ：
                '\u{FF0C}' | '\u{3001}' => out.push(','), // 全角逗号 ，与顿号 、
                '\u{FF1B}' => out.push(','),              // 全角分号 ；
                '\u{FF5B}' => out.push('{'),              // 全角大括号 ｛
                '\u{FF5D}' => out.push('}'),              // 全角大括号 ｝
                '\u{FF3B}' => out.push('['),              // 全角方括号 ［
                '\u{FF3D}' => out.push(']'),              // 全角方括号 ］
                _ => out.push(c),
            }
        } else {
            // 字符串内容内部：绝对不可变！保留所有中文标点与符号
            out.push(c);
        }
    }
    out
}

/// 过滤 JSON 结构外部的 JavaScript 注释（单行 // 与多行 /* ... */）
fn strip_json_comments(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mask = structural_mask(&chars);
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if mask[i] && chars[i] == '/' && i + 1 < chars.len() {
            if chars[i + 1] == '/' {
                i += 2;
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            } else if chars[i + 1] == '*' {
                i += 2;
                while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                    i += 1;
                }
                i += 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 规范化结构外部的 Python / JS 裸字面量（True / False / None / undefined / NaN）
fn normalize_bare_literals(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mask = structural_mask(&chars);
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if mask[i] && chars[i].is_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_alphanumeric() {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            match token.as_str() {
                "True" => out.push_str("true"),
                "False" => out.push_str("false"),
                "None" | "undefined" | "NaN" => out.push_str("null"),
                _ => out.push_str(&token),
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Attempt to repair common JSON issues from LLM output:
/// - Trailing commas before } or ]
/// - Single quotes instead of double quotes (outside of string values)
/// - Missing closing braces
/// - Unescaped newlines in strings
/// - Invalid backslash escapes
/// - Unquoted keys
/// - Missing commas between key-value pairs
/// - Markdown code fences
/// - Chinese fullwidth punctuation & Chinese quotes
/// - Python/JS bare literals (True/False/None)
/// - Stripping explanatory wrappers and JS comments
pub fn repair_json(s: &str) -> String {
    let mut result = s.to_string();

    // 0. 剥离外层解释性文本、XML 标签包裹与 Markdown 代码块
    if let Some(extracted) = extract_outermost_json(&result) {
        result = extracted;
    }

    // 1. 过滤结构外部的 JS 注释 (// 与 /* */)
    result = strip_json_comments(&result);

    // 2. 结构外部全角标点与结构中文引号规范化 (严格仅在普通字符串外部生效，绝不污染正文)
    result = normalize_structural_punctuation(&result);

    // 3. 规范化 Python/JS 裸字面量 (True -> true, False -> false, None -> null)
    result = normalize_bare_literals(&result);

    // Fix invalid JSON backslash escapes: \. \( \) \| \w \d \s \+ \* etc.
    // JSON only allows: \\ \" \/ \n \r \t \b \f \uXXXX
    // Models often write regex like @app\.(get|post) which has \. — invalid in JSON.
    // Fix by doubling the backslash: \. → \\. so JSON parses it as literal backslash + dot.
    let valid_escapes = ['\\', '"', '/', 'n', 'r', 't', 'b', 'f', 'u'];
    let chars: Vec<char> = result.chars().collect();
    let mut fixed = String::with_capacity(result.len() + 20);
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if valid_escapes.contains(&next) {
                // Valid JSON escape — keep as-is
                fixed.push('\\');
                fixed.push(next);
                i += 2;
            } else {
                // Invalid JSON escape (like \. \( \| \w \d \s \+ \*)
                // Double the backslash so JSON parser sees \\ followed by the char
                fixed.push('\\');
                fixed.push('\\');
                fixed.push(next);
                i += 2;
            }
        } else {
            fixed.push(chars[i]);
            i += 1;
        }
    }
    result = fixed;

    // JSON forbids literal control characters inside quoted values. Preserve
    // structural whitespace while escaping only characters inside strings, so
    // nested arrays and objects remain intact for the normal parser.
    result = escape_unescaped_control_chars_in_strings(&result);

    // Remove leading/trailing whitespace and any markdown code fences
    result = result.trim().to_string();
    if result.starts_with("```json") {
        result = result
            .strip_prefix("```json")
            .unwrap_or(&result)
            .to_string();
    }
    if result.starts_with("```") {
        result = result.strip_prefix("```").unwrap_or(&result).to_string();
    }
    if result.ends_with("```") {
        result = result.strip_suffix("```").unwrap_or(&result).to_string();
    }
    result = result.trim().to_string();

    // Replace single quotes with double quotes for keys/values
    // Be careful not to break strings containing apostrophes
    // Simple heuristic: replace ' at JSON structural positions
    if !result.contains('"') && result.contains('\'') {
        result = result.replace('\'', "\"");
    }

    // Fix missing commas between key-value pairs: }" " → }", "
    // Pattern: value followed by whitespace then another key
    // e.g., {"path": "src" "depth": 2} → {"path": "src", "depth": 2}
    let chars: Vec<char> = result.chars().collect();
    let mut insertions = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        // Look for pattern: " <whitespace> " where the second " starts a key
        if chars[i] == '"' {
            let j = i + 1;
            // Skip whitespace
            let mut k = j;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            // If next non-whitespace is " and it looks like a key (followed by :), insert comma
            if k < chars.len() && chars[k] == '"' && k > j {
                // Check if this looks like key: find the closing " then :
                let mut q = k + 1;
                while q < chars.len() && chars[q] != '"' {
                    q += 1;
                }
                if q + 1 < chars.len() {
                    let mut r = q + 1;
                    while r < chars.len() && chars[r].is_whitespace() {
                        r += 1;
                    }
                    if r < chars.len() && chars[r] == ':' {
                        // This is a missing comma: insert after position i
                        insertions.push(j);
                    }
                }
            }
        }
        i += 1;
    }
    // Insert the queued commas in a single O(N) pass. Replaying with
    // `Vec::insert` (each O(N), shifting the tail) over O(N) insertions was
    // O(N^2) — a long run of comma-less fields from a weak model would pin a
    // core. `insertions` is ascending (collected in a forward scan), so a single
    // ordered rebuild is byte-identical to the reverse `insert` replay.
    if insertions.is_empty() {
        result = chars.into_iter().collect();
    } else {
        let mut rebuilt = Vec::with_capacity(chars.len() + insertions.len());
        let mut ins = insertions.into_iter().peekable();
        for (idx, c) in chars.into_iter().enumerate() {
            // `chars.insert(pos, ',')` inserts BEFORE chars[pos], so emit a comma
            // before each char whose index is queued (a while-loop tolerates
            // duplicate positions, though the forward scan can't produce them).
            while ins.peek() == Some(&idx) {
                rebuilt.push(',');
                ins.next();
            }
            rebuilt.push(c);
        }
        // Any insertion queued at end-of-string (pos == chars.len()).
        for _ in ins {
            rebuilt.push(',');
        }
        result = rebuilt.into_iter().collect();
    }

    // Fix unquoted keys: {path: "src"} → {"path": "src"}
    // Guarded by `structural_mask` so a `{`/`,` INSIDE a string value
    // doesn't trigger the rewrite — otherwise source code like
    // `"snippet { class: foo }"` would have `"class"` injected into
    // the string body, corrupting both content and JSON validity.
    let mut fixed = String::with_capacity(result.len() + 20);
    let rchars: Vec<char> = result.chars().collect();
    let mask = structural_mask(&rchars);
    let mut ri = 0;
    while ri < rchars.len() {
        if mask[ri] && (rchars[ri] == '{' || rchars[ri] == ',') {
            fixed.push(rchars[ri]);
            ri += 1;
            // Skip whitespace
            while ri < rchars.len() && rchars[ri].is_whitespace() {
                fixed.push(rchars[ri]);
                ri += 1;
            }
            // Check if next is an unquoted key (alphanumeric/underscore followed by :)
            if ri < rchars.len() && rchars[ri].is_alphanumeric() {
                let key_start = ri;
                while ri < rchars.len() && (rchars[ri].is_alphanumeric() || rchars[ri] == '_') {
                    ri += 1;
                }
                // Skip whitespace after key
                let mut ki = ri;
                while ki < rchars.len() && rchars[ki].is_whitespace() {
                    ki += 1;
                }
                if ki < rchars.len() && rchars[ki] == ':' {
                    // Unquoted key — add quotes
                    fixed.push('"');
                    for c in &rchars[key_start..ri] {
                        fixed.push(*c);
                    }
                    fixed.push('"');
                } else {
                    // Not a key, just copy
                    for c in &rchars[key_start..ri] {
                        fixed.push(*c);
                    }
                }
            }
        } else {
            fixed.push(rchars[ri]);
            ri += 1;
        }
    }
    result = fixed;

    // Remove trailing commas before } or ]. Both the `,` and the
    // closing brace must be structural — a literal `,}` inside a
    // string value (e.g. `"tail,}"`) must survive unchanged.
    //
    // Single right-to-left pass. The previous fixpoint loop removed only ONE
    // comma per closing brace per pass and recomputed `structural_mask` each
    // pass → O(N^2), a host-freeze on a long `,,,,]` run from a weak model.
    // `structural_mask` is invariant under structural-comma removal (it depends
    // only on quote positions), so one pass suffices: a structural comma is
    // dropped iff its nearest kept right-neighbor — reachable through a run of
    // already-dropped structural commas — is a structural `}`/`]`. Whitespace or
    // any other char breaks the run (matching the old loop, which required the
    // IMMEDIATE right neighbor to be the brace). Output is identical.
    {
        let rchars: Vec<char> = result.chars().collect();
        let mask = structural_mask(&rchars);
        let mut keep = vec![true; rchars.len()];
        let mut right_is_close = false;
        for i in (0..rchars.len()).rev() {
            if mask[i] && rchars[i] == ',' {
                if right_is_close {
                    keep[i] = false; // drop; a removed comma is transparent
                } else {
                    right_is_close = false;
                }
            } else if mask[i] && (rchars[i] == '}' || rchars[i] == ']') {
                right_is_close = true;
            } else {
                right_is_close = false;
            }
        }
        result = rchars
            .into_iter()
            .enumerate()
            .filter_map(|(i, c)| if keep[i] { Some(c) } else { None })
            .collect();
    }

    // 自动闭合末尾因模型流式截断而未闭合的字符串
    {
        let mut in_string = false;
        let mut escaped = false;
        for c in result.chars() {
            if escaped {
                escaped = false;
                continue;
            }
            if c == '\\' && in_string {
                escaped = true;
                continue;
            }
            if c == '"' {
                in_string = !in_string;
            }
        }
        if in_string {
            result.push('"');
        }
    }

    // If it doesn't start with { or [, wrap it
    if !result.starts_with('{') && !result.starts_with('[') {
        result = format!("{{{}}}", result);
    }

    // Close unclosed structural `{` / `[` in reverse open order. Only
    // structural delimiters count — source braces inside a string value
    // must not provoke extra closers. Mixed nesting (`[{` vs `{[`) needs
    // a stack: dumping all `}` then all `]` would turn `{[` into `{[}]`.
    {
        let rchars: Vec<char> = result.chars().collect();
        let mask = structural_mask(&rchars);
        let mut stack: Vec<char> = Vec::new();
        for (i, &c) in rchars.iter().enumerate() {
            if !mask[i] {
                continue;
            }
            match c {
                '{' | '[' => stack.push(c),
                '}' => {
                    if stack.last() == Some(&'{') {
                        stack.pop();
                    }
                }
                ']' => {
                    if stack.last() == Some(&'[') {
                        stack.pop();
                    }
                }
                _ => {}
            }
        }
        for open in stack.into_iter().rev() {
            result.push(if open == '{' { '}' } else { ']' });
        }
    }

    // 禁止把仅含左括号/空白的明显截断前缀（如 `"{"`、`"[ "`）静默补成空容器 `"{}"` / `"[]"`，
    // 让中间件直接返回结构化缺失字段提示。
    let orig_trimmed = s.trim();
    if !orig_trimmed.is_empty()
        && orig_trimmed
            .chars()
            .all(|c| matches!(c, '{' | '[' | ' ' | '\t' | '\r' | '\n'))
    {
        return s.to_string();
    }

    result
}

/// Last-resort: extract ALL key-value pairs from malformed JSON by string matching.
/// Tool-agnostic — no hardcoded field lists. Finds any `"key": "value"` or `key: value` pattern.
pub fn extract_json_fields(s: &str) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        // Find a key: either "key" or bare_key followed by :
        let key = if chars[i] == '"' {
            // Quoted key
            let start = i + 1;
            i = start;
            while i < len && chars[i] != '"' {
                i += 1;
            }
            if i >= len {
                break;
            }
            let k: String = chars[start..i].iter().collect();
            i += 1; // skip closing "
            k
        } else if chars[i].is_alphabetic() || chars[i] == '_' {
            // Bare key
            let start = i;
            while i < len && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            chars[start..i].iter().collect()
        } else {
            i += 1;
            continue;
        };

        // Skip whitespace, expect :
        while i < len && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= len || chars[i] != ':' {
            continue;
        }
        i += 1; // skip :
        while i < len && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }

        // Read value
        if chars[i] == '"' {
            // String value — extract and unescape JSON escape sequences
            let start = i + 1;
            i = start;
            while i < len && chars[i] != '"' {
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            let raw: String = chars[start..i.min(len)].iter().collect();
            let val = unescape_json_string_contents(&raw);
            map.insert(key, serde_json::json!(val));
            if i < len {
                i += 1;
            }
        } else if chars[i] == 't' || chars[i] == 'f' {
            // Boolean
            let start = i;
            while i < len && chars[i].is_alphabetic() {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            match word.as_str() {
                "true" => {
                    map.insert(key, serde_json::json!(true));
                }
                "false" => {
                    map.insert(key, serde_json::json!(false));
                }
                _ => {
                    map.insert(key, serde_json::json!(word));
                }
            }
        } else if chars[i].is_ascii_digit() || chars[i] == '-' {
            // Number
            let start = i;
            while i < len && (chars[i].is_ascii_digit() || chars[i] == '.' || chars[i] == '-') {
                i += 1;
            }
            let num_str: String = chars[start..i].iter().collect();
            if let Ok(n) = num_str.parse::<i64>() {
                map.insert(key, serde_json::json!(n));
            } else if let Ok(f) = num_str.parse::<f64>() {
                map.insert(key, serde_json::json!(f));
            }
        } else {
            // Unquoted string value — read until , } ]
            let start = i;
            while i < len && !matches!(chars[i], ',' | '}' | ']' | '\n') {
                i += 1;
            }
            let val: String = chars[start..i]
                .iter()
                .collect::<String>()
                .trim()
                .to_string();
            if !val.is_empty() {
                map.insert(key, serde_json::json!(val));
            }
        }
    }

    serde_json::Value::Object(map)
}

/// Locate `"key"` followed by `:`, returning the byte index of the key quote.
fn find_json_key(haystack: &str, key: &str) -> Option<usize> {
    let needle = format!("\"{key}\"");
    let mut from = 0;
    while let Some(rel) = haystack[from..].find(&needle) {
        let at = from + rel;
        let after = haystack[at + needle.len()..].trim_start();
        if after.starts_with(':') {
            return Some(at);
        }
        from = at + needle.len();
    }
    None
}

/// Parse a JSON string value at the start of `raw`. `None` if the quotes never
/// close — a truncated `new_string` must not be applied as a file edit.
fn take_complete_quoted_value(raw: &str) -> Option<String> {
    let t = raw.trim();
    if !t.starts_with('"') {
        let s = t
            .trim_end_matches(|c: char| c == ',' || c == '}' || c == ']' || c.is_whitespace())
            .trim();
        if s.is_empty() {
            return None;
        }
        return Some(s.to_string());
    }
    let mut escaped = false;
    for (i, c) in t[1..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if c == '"' {
            return Some(unescape_json_string_contents(&t[1..1 + i]));
        }
    }
    None
}

/// Recover complete `{old_string,new_string}` hunks from a possibly truncated
/// or stringified `edits` payload. A hunk whose quoted value never closes is
/// dropped — applying a cut-off `new_string` would write the wrong bytes.
pub(crate) fn extract_edit_hunks_from_text(raw: &str) -> Vec<serde_json::Value> {
    let mut hunks = Vec::new();
    let mut search_from = 0usize;
    while let Some(rel) = find_json_key(&raw[search_from..], "old_string") {
        let old_key = search_from + rel;
        let Some(colon) = raw[old_key..].find(':') else {
            break;
        };
        let old_val_at = old_key + colon + 1;
        let Some(old_string) = take_complete_quoted_value(&raw[old_val_at..]) else {
            break;
        };
        let Some(rel_new) = find_json_key(&raw[old_val_at..], "new_string") else {
            break;
        };
        let new_key = old_val_at + rel_new;
        let Some(new_colon) = raw[new_key..].find(':') else {
            break;
        };
        let new_val_at = new_key + new_colon + 1;
        let Some(new_string) = take_complete_quoted_value(&raw[new_val_at..]) else {
            break;
        };
        if old_string.is_empty() && new_string.is_empty() {
            search_from = new_val_at.max(old_key + 1);
            continue;
        }
        let after_new = &raw[new_val_at..];
        let next_old = find_json_key(after_new, "old_string");
        let replace_window = match next_old {
            Some(n) => &after_new[..n],
            None => after_new,
        };
        let replace_all = find_json_key(replace_window, "replace_all").is_some_and(|at| {
            replace_window[at..]
                .split(':')
                .nth(1)
                .is_some_and(|v| v.trim_start().starts_with("true"))
        });
        hunks.push(serde_json::json!({
            "old_string": old_string,
            "new_string": new_string,
            "replace_all": replace_all,
        }));
        search_from = match next_old {
            Some(n) => new_val_at + n,
            None => raw.len(),
        };
        if search_from <= old_key {
            break;
        }
    }
    hunks
}

fn extract_simple_string_field(raw: &str, key: &str) -> Option<String> {
    let at = find_json_key(raw, key)?;
    let colon = raw[at..].find(':')?;
    take_complete_quoted_value(&raw[at + colon + 1..]).filter(|v| !v.is_empty())
}

/// Specialized parser for edit_file arguments when JSON parsing fails.
/// Models often generate old_string/new_string with unescaped quotes/newlines.
/// This parser uses the known field order to extract content by position.
pub fn extract_edit_file_args(raw: &str) -> Option<serde_json::Value> {
    // Preserve whichever path field the model used; Args accepts every alias.
    let (path_key, file_path) = ["path", "file_path", "target_file", "filePath", "filename"]
        .iter()
        .find_map(|key| {
            extract_simple_string_field(raw, key).map(|value| ((*key).to_string(), value))
        })?;
    let hunks = extract_edit_hunks_from_text(raw);
    if hunks.is_empty() {
        // Truncated or missing hunks: never salvage a cut-off new_string.
        return None;
    }
    let first_old = hunks[0]["old_string"].clone();
    let first_new = hunks[0]["new_string"].clone();
    let first_replace = hunks[0]["replace_all"].clone();
    let mut out = serde_json::Map::new();
    out.insert(path_key, serde_json::Value::String(file_path));
    out.insert("edits".into(), serde_json::Value::Array(hunks));
    out.insert("old_string".into(), first_old);
    out.insert("new_string".into(), first_new);
    out.insert("replace_all".into(), first_replace);
    Some(serde_json::Value::Object(out))
}

/// Absorb common model/provider shape mistakes for `edit_file` without changing
/// the public schema. Idempotent on already-correct payloads.
///
/// Chỉ chuẩn hóa khi toàn bộ edits đủ dữ liệu; hunk anh em không được
/// che khuất danh sách sửa bị cắt.
// Phải chứng minh toàn bộ danh sách sửa đã đủ dữ liệu; không bỏ hunk bị cắt
// và không dùng hunk anh em để che phần edits chưa hoàn chỉnh.
const MAX_COMPLETE_EDITS_DEPTH: usize = 32;

// Dùng chung giới hạn cho cả cây JSON và JSON nằm trong chuỗi; không đặt lại
// độ sâu khi giải mã lớp chuỗi, nếu không dữ liệu lồng nhau có thể tràn stack.
fn guard_complete_edits(depth: usize, bytes: usize) -> Result<(), String> {
    if depth > MAX_COMPLETE_EDITS_DEPTH {
        return Err(
            "edits exceeded the nesting depth limit. Pass a flat JSON array of {old_string, new_string} objects."
                .into(),
        );
    }
    if bytes > MAX_REPAIR_BYTES {
        return Err("incomplete edits: byte limit exceeded".into());
    }
    Ok(())
}

fn format_stringified_edits_parse_error(err: &serde_json::Error) -> String {
    if err.is_eof() {
        "edits JSON ended unexpectedly before closing. Retry with a complete JSON array of {old_string, new_string} objects."
            .to_string()
    } else {
        format!(
            "edits was sent as a string with invalid JSON syntax ({err}). Pass `edits` directly as a JSON array of {{old_string, new_string}} objects."
        )
    }
}

// Lexer sửa cấu trúc chỉ hiểu dấu nháy kép. Chuyển literal nháy đơn trước
// khi sửa để dấu câu/comment trong nội dung sửa không bị thay đổi.
fn normalize_complete_edit_quotes(raw: &str) -> Result<String, String> {
    let mut chars = raw.chars();
    let mut out = String::with_capacity(raw.len());
    while let Some(ch) = chars.next() {
        if ch != '\'' && ch != '"' {
            out.push(ch);
            continue;
        }
        let quote = ch;
        let mut literal = String::from("\"");
        let mut closed = false;
        while let Some(c) = chars.next() {
            if c == quote {
                closed = true;
                break;
            }
            if c == '\\' {
                let next = chars.next().ok_or("incomplete edits: dangling escape")?;
                if quote == '\'' && next == '\'' {
                    literal.push('\'');
                } else {
                    literal.push('\\');
                    literal.push(next);
                }
            } else if c.is_control() || (quote == '\'' && c == '"') {
                let encoded = serde_json::to_string(&c.to_string()).unwrap();
                literal.push_str(&encoded[1..encoded.len() - 1]);
            } else {
                literal.push(c);
            }
        }
        if !closed {
            return Err("incomplete edits: unclosed string".into());
        }
        literal.push('"');
        if quote == '\'' {
            // Từ chối escape không rõ nghĩa thay vì đoán và làm đổi byte.
            let decoded: String =
                serde_json::from_str(&literal).map_err(|e| format!("incomplete edits: {e}"))?;
            out.push_str(&serde_json::to_string(&decoded).unwrap());
        } else {
            out.push_str(&literal);
        }
    }
    Ok(out)
}

// Remove only commas immediately preceding a closing delimiter outside strings.
// No closers, fields, or string bytes can be manufactured or discarded.
fn strip_complete_edit_trailing_commas(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_string = false;
    let mut escaped = false;
    for (at, ch) in raw.char_indices() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
            out.push(ch);
        } else if ch != ',' || !raw[at + 1..].trim_start().starts_with(['}', ']']) {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn parse_complete_edits_string(raw: &str) -> Result<serde_json::Value, String> {
    parse_complete_edits_at_depth(raw, 0)
}

fn parse_complete_edits_at_depth(raw: &str, depth: usize) -> Result<serde_json::Value, String> {
    guard_complete_edits(depth, raw.len())?;
    let normalized = match normalize_complete_edit_quotes(raw) {
        Ok(n) => n,
        Err(e) => {
            if e.contains("unclosed string") || e.contains("dangling escape") {
                if let Err(je) = serde_json::from_str::<serde_json::Value>(raw) {
                    if !je.is_eof() {
                        return Err(format_stringified_edits_parse_error(&je));
                    }
                }
                return Err(
                    "edits JSON ended unexpectedly before closing. Retry with a complete JSON array of {old_string, new_string} objects."
                        .into(),
                );
            }
            return Err(e);
        }
    };
    // Stringified layers share the same depth budget as native containers.
    if normalized.trim_start().starts_with(['{', '[']) {
        match complete_edit_envelope_status(&normalized, depth) {
            EditEnvelopeStatus::Complete => {}
            EditEnvelopeStatus::DepthLimit => {
                return Err(
                    "edits exceeded the nesting depth limit. Pass a flat JSON array of {old_string, new_string} objects."
                        .into(),
                );
            }
            EditEnvelopeStatus::Truncated => {
                let stripped = strip_complete_edit_trailing_commas(&normalized);
                if let Err(e) = serde_json::from_str::<serde_json::Value>(&stripped) {
                    return Err(format_stringified_edits_parse_error(&e));
                }
                return Err(
                    "edits JSON ended unexpectedly before closing. Retry with a complete JSON array of {old_string, new_string} objects."
                        .into(),
                );
            }
            EditEnvelopeStatus::SyntaxError => {
                let stripped = strip_complete_edit_trailing_commas(&normalized);
                if let Err(e) = serde_json::from_str::<serde_json::Value>(&stripped) {
                    return Err(format_stringified_edits_parse_error(&e));
                }
                return Err(
                    "edits was sent as a string with invalid JSON syntax. Pass `edits` directly as a JSON array of {old_string, new_string} objects."
                        .into(),
                );
            }
        }
    }
    let normalized = strip_complete_edit_trailing_commas(&normalized);
    // Only the lossless quote/control-character transform is allowed here.
    // Generic repair can extract a complete prefix and lose later cut hunks.
    let value: serde_json::Value =
        serde_json::from_str(&normalized).map_err(|e| format_stringified_edits_parse_error(&e))?;
    if let serde_json::Value::String(inner) = &value {
        return parse_complete_edits_at_depth(inner, depth + 1);
    }
    validate_complete_edits_at_depth(&value, depth)?;
    Ok(value)
}

pub(crate) fn validate_complete_edits(value: &serde_json::Value) -> Result<(), String> {
    validate_complete_edits_at_depth(value, 0)
}

fn validate_complete_edits_at_depth(value: &serde_json::Value, depth: usize) -> Result<(), String> {
    guard_complete_edits(depth, value.as_str().map_or(0, str::len))?;
    match value {
        serde_json::Value::String(s) => parse_complete_edits_at_depth(s, depth + 1).map(|_| ()),
        serde_json::Value::Array(items) => items
            .iter()
            .try_for_each(|v| validate_complete_edits_at_depth(v, depth + 1)),
        serde_json::Value::Object(map) => {
            if let Some(nested) = map.get("edits") {
                return validate_complete_edits_at_depth(nested, depth + 1);
            }
            for (key, v) in map {
                guard_complete_edits(depth + 1, key.len())?;
                if let Some(s) = v.as_str() {
                    guard_complete_edits(depth + 1, s.len())?;
                }
            }
            let old = ["old_string", "old_str", "oldText", "search"];
            let new = ["new_string", "new_str", "newText", "replace"];
            if old
                .iter()
                .chain(new.iter())
                .any(|key| map.contains_key(*key))
            {
                if old
                    .iter()
                    .any(|key| map.get(*key).is_some_and(|v| v.is_string()))
                    && new
                        .iter()
                        .any(|key| map.get(*key).is_some_and(|v| v.is_string()))
                {
                    Ok(())
                } else {
                    Err("incomplete edits: each hunk needs old_string and new_string".into())
                }
            } else if !map.is_empty() {
                map.values()
                    .try_for_each(|v| validate_complete_edits_at_depth(v, depth + 1))
            } else {
                Err("incomplete edits object".into())
            }
        }
        _ => Err("incomplete edits value".into()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditEnvelopeStatus {
    Complete,
    DepthLimit,
    Truncated,
    SyntaxError,
}

// Iterative source scan before serde or generic prefix salvage. Quoted literals
// have already been normalized, so braces inside replacement text are inert.
fn complete_edit_envelope_status(raw: &str, depth: usize) -> EditEnvelopeStatus {
    let mut stack = Vec::new();
    let mut quoted = false;
    let mut escaped = false;
    let mut finished = false;
    for ch in raw.chars() {
        if quoted {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
            continue;
        }
        if ch.is_whitespace() {
            continue;
        }
        if finished {
            return EditEnvelopeStatus::SyntaxError;
        }
        match ch {
            '"' => quoted = true,
            '{' | '[' => {
                stack.push(ch);
                if depth + stack.len() > MAX_COMPLETE_EDITS_DEPTH {
                    return EditEnvelopeStatus::DepthLimit;
                }
            }
            '}' | ']' => {
                if stack.pop() != Some(if ch == '}' { '{' } else { '[' }) {
                    return EditEnvelopeStatus::SyntaxError;
                }
                finished = stack.is_empty();
            }
            _ if stack.is_empty() => return EditEnvelopeStatus::SyntaxError,
            _ => {}
        }
    }
    if finished && !quoted && stack.is_empty() {
        EditEnvelopeStatus::Complete
    } else {
        EditEnvelopeStatus::Truncated
    }
}

fn original_edits_are_incomplete(args: &str) -> bool {
    let Ok(normalized) = normalize_complete_edit_quotes(args) else {
        return true;
    };
    if complete_edit_envelope_status(&normalized, 0) != EditEnvelopeStatus::Complete {
        return true;
    }
    let normalized = strip_complete_edit_trailing_commas(&normalized);
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&normalized) {
        return value
            .get("edits")
            .is_some_and(|edits| !edits.is_null() && validate_complete_edits(edits).is_err());
    }
    // Even if the outer object is malformed, do not repair an original
    // stringified edits field into a shorter, apparently complete request.
    let Some(at) = find_json_key(args, "edits") else {
        return false;
    };
    let Some(colon) = args[at..].find(':') else {
        return true;
    };
    let field = args[at + colon + 1..].trim_start();
    if field.starts_with('"') || field.starts_with('\'') {
        return take_complete_quoted_value(field)
            .is_none_or(|raw| parse_complete_edits_string(&raw).is_err());
    }
    if field.starts_with('[') || field.starts_with('{') {
        return normalize_complete_edit_quotes(args)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|value| value.get("edits").cloned())
            .is_none_or(|edits| validate_complete_edits(&edits).is_err());
    }
    false
}

fn is_canonical_edit_args(obj: &serde_json::Map<String, serde_json::Value>) -> bool {
    const TOP_LEVEL_HUNK_KEYS: &[&str] = &[
        "old_string",
        "new_string",
        "old_str",
        "new_str",
        "oldText",
        "newText",
        "search",
        "replace",
        "hunk",
        "edit",
    ];
    if TOP_LEVEL_HUNK_KEYS.iter().any(|k| obj.contains_key(*k)) {
        return false;
    }
    let Some(arr) = obj.get("edits").and_then(serde_json::Value::as_array) else {
        return false;
    };
    if arr.is_empty() {
        return false;
    }
    for item in arr {
        let Some(h) = item.as_object() else {
            return false;
        };
        if [
            "old_str", "oldText", "search", "new_str", "newText", "replace",
        ]
        .iter()
        .any(|k| h.contains_key(*k))
        {
            return false;
        }
        let Some(old) = h.get("old_string").and_then(serde_json::Value::as_str) else {
            return false;
        };
        let Some(new) = h.get("new_string").and_then(serde_json::Value::as_str) else {
            return false;
        };
        if old.is_empty() && new.is_empty() {
            return false;
        }
        if h.get("replace_all").is_some_and(|v| !v.is_boolean()) {
            return false;
        }
        if h.get("occurrence").is_some_and(|v| !v.is_u64()) {
            return false;
        }
    }
    true
}

pub(crate) fn normalize_edit_file_args(args: &str) -> String {
    if args.len() > MAX_REPAIR_BYTES {
        return args.to_string();
    }
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(args) else {
        return args.to_string();
    };
    let Some(obj) = value.as_object_mut() else {
        return args.to_string();
    };

    if obj
        .get("edits")
        .is_some_and(|v| validate_complete_edits(v).is_err())
    {
        return args.to_string();
    }

    // 已经是标准 `{path, edits: [{old_string, new_string, ...}]}` 形态时原样透传，
    // 避免强制补默认值或重排键序导致 `repaired_args` 假阳性。
    if is_canonical_edit_args(obj) {
        return args.to_string();
    }

    // Path aliases are accepted by the tool's serde Args. Do NOT rewrite the
    // incoming parameter name here: rewriting would retrain models to call
    // `file_path` even though the public schema exposes `path`.

    let mut hunks: Vec<serde_json::Value> = Vec::new();
    if let Some(edits) = obj.get("edits").cloned() {
        collect_hunks_from_edits_value(&edits, &mut hunks);
    }
    for key in ["new_string", "old_string", "hunk", "edit"] {
        if let Some(v) = obj.get(key) {
            if v.is_object() {
                if let Some(h) = coerce_edit_hunk(v) {
                    push_unique_hunk(&mut hunks, h);
                }
            }
        }
    }
    if let Some(h) = top_level_string_hunk(obj) {
        push_unique_hunk(&mut hunks, h);
    }
    if hunks.is_empty() {
        return args.to_string();
    }

    obj.insert("edits".into(), serde_json::Value::Array(hunks));
    for key in ["new_string", "old_string", "hunk", "edit"] {
        if obj.get(key).is_some_and(|v| v.is_object()) {
            obj.remove(key);
        }
    }
    serde_json::to_string(&value).unwrap_or_else(|_| args.to_string())
}

/// Merge N already-classified `edit_file` payloads into one `edits` array so the
/// in-file topological sort / WAR reorder runs. Returns `None` when any call has
/// no recoverable hunk — those stay independent so a truncated payload still
/// surfaces its own parse error instead of being silently dropped.
#[cfg(test)]
pub(crate) fn merge_edit_file_args(args_list: &[&str]) -> Option<String> {
    if args_list.len() < 2 {
        return None;
    }
    let mut path_field = None::<(String, String)>;
    let mut hunks = Vec::new();
    for args in args_list {
        let normalized = normalize_edit_file_args(args);
        let v: serde_json::Value = serde_json::from_str(&normalized).ok()?;
        let obj = v.as_object()?;
        if path_field.is_none() {
            for key in ["path", "file_path", "target_file", "filePath", "filename"] {
                if let Some(p) = obj.get(key).and_then(|x| x.as_str()) {
                    if !p.is_empty() {
                        path_field = Some((key.to_string(), p.to_string()));
                        break;
                    }
                }
            }
        }
        let before = hunks.len();
        if let Some(edits) = obj.get("edits") {
            validate_complete_edits(edits).ok()?;
            collect_hunks_from_edits_value(edits, &mut hunks);
        }
        if hunks.len() == before {
            return None;
        }
    }
    let (path_key, path_value) = path_field?;
    let mut out = serde_json::Map::new();
    out.insert(path_key, serde_json::Value::String(path_value));
    out.insert("edits".into(), serde_json::Value::Array(hunks));
    Some(serde_json::Value::Object(out).to_string())
}

fn collect_hunks_from_edits_value(edits: &serde_json::Value, hunks: &mut Vec<serde_json::Value>) {
    match edits {
        serde_json::Value::Array(arr) => {
            for item in arr {
                if let Some(h) = coerce_edit_hunk(item) {
                    hunks.push(h);
                }
            }
        }
        serde_json::Value::Object(_) => {
            if let Some(h) = coerce_edit_hunk(edits) {
                hunks.push(h);
                return;
            }
            if let Some(map) = edits.as_object() {
                let mut keys: Vec<_> = map.keys().cloned().collect();
                keys.sort();
                for k in keys {
                    collect_hunks_from_edits_value(&map[&k], hunks);
                }
            }
        }
        serde_json::Value::String(s) => {
            let inner = unwrap_stringified_json_layers(s);
            if let Ok(v) = parse_complete_edits_string(&inner) {
                if let Some(nested) = v.get("edits") {
                    collect_hunks_from_edits_value(nested, hunks);
                } else {
                    collect_hunks_from_edits_value(&v, hunks);
                }
            }
        }
        _ => {}
    }
}

fn unwrap_stringified_json_layers(s: &str) -> String {
    let mut cur = s.trim().to_string();
    for _ in 0..3 {
        let t = cur.trim();
        if t.len() < 2 || !t.starts_with('"') {
            break;
        }
        let Ok(inner) = serde_json::from_str::<String>(t) else {
            break;
        };
        let inner_trim = inner.trim_start();
        if inner == cur
            || !(inner_trim.starts_with('[')
                || inner_trim.starts_with('{')
                || inner_trim.starts_with('"'))
        {
            break;
        }
        cur = inner;
    }
    cur
}

fn coerce_edit_hunk(v: &serde_json::Value) -> Option<serde_json::Value> {
    let obj = v.as_object()?;
    let old = obj
        .get("old_string")
        .or_else(|| obj.get("old_str"))
        .or_else(|| obj.get("oldText"))
        .or_else(|| obj.get("search"))
        .and_then(|x| x.as_str())?;
    let new = obj
        .get("new_string")
        .or_else(|| obj.get("new_str"))
        .or_else(|| obj.get("newText"))
        .or_else(|| obj.get("replace"))
        .and_then(|x| x.as_str())?;
    if old.is_empty() && new.is_empty() {
        return None;
    }
    let replace_all = match obj.get("replace_all") {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::String(s)) => {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "true" | "1" | "yes" | "on"
            )
        }
        _ => false,
    };
    let occurrence = match obj.get("occurrence") {
        Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(serde_json::Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    };
    Some(serde_json::json!({
        "old_string": old,
        "new_string": new,
        "replace_all": replace_all,
        "occurrence": occurrence,
    }))
}

fn top_level_string_hunk(
    obj: &serde_json::Map<String, serde_json::Value>,
) -> Option<serde_json::Value> {
    let old = ["old_string", "old_str", "oldText", "search"]
        .into_iter()
        .find_map(|k| obj.get(k).and_then(|x| x.as_str()))?;
    let new = ["new_string", "new_str", "newText", "replace"]
        .into_iter()
        .find_map(|k| obj.get(k).and_then(|x| x.as_str()))?;
    if old.is_empty() && new.is_empty() {
        return None;
    }
    let replace_all = obj
        .get("replace_all")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let occurrence = obj.get("occurrence").and_then(|x| x.as_u64()).unwrap_or(0);
    Some(serde_json::json!({
        "old_string": old,
        "new_string": new,
        "replace_all": replace_all,
        "occurrence": occurrence,
    }))
}

fn push_unique_hunk(hunks: &mut Vec<serde_json::Value>, h: serde_json::Value) {
    let old = h.get("old_string").and_then(|x| x.as_str()).unwrap_or("");
    let new = h.get("new_string").and_then(|x| x.as_str()).unwrap_or("");
    let dup = hunks.iter().any(|e| {
        e.get("old_string").and_then(|x| x.as_str()) == Some(old)
            && e.get("new_string").and_then(|x| x.as_str()) == Some(new)
    });
    if !dup {
        hunks.push(h);
    }
}

#[allow(dead_code)] // kept for last-resort sibling-field recovery
fn unescape_field_value(raw: &str) -> String {
    let t = raw.trim().trim_end_matches(',').trim();
    let inner = if t.starts_with('"') { &t[1..] } else { t };
    let inner = inner.trim_end_matches('"');
    unescape_json_string_contents(inner)
}

#[allow(dead_code)]
fn unescape_field_value_end(raw: &str) -> String {
    let t = raw.trim();
    let inner = if t.starts_with('"') { &t[1..] } else { t };
    // Remove trailing "} or ", "replace_all": ... }
    let end = inner
        .rfind("\", \"replace_all\"")
        .or_else(|| inner.rfind("\"}"))
        .or_else(|| inner.rfind("\"\n}"))
        .unwrap_or(inner.len());
    let content = &inner[..end];
    unescape_json_string_contents(content)
}

/// Single-pass JSON-string unescape.
///
/// Sequential `s.replace("\\t", "\t")` chains are unsafe for this: a properly
/// escaped Windows path like `\\test` (raw chars `\` `\` `t`) gets its second
/// `\` + `t` matched as a `\t` escape, corrupting the path. We must consume
/// each backslash + char as one unit.
///
/// Recognized: `\\` `\"` `\/` `\n` `\r` `\t` `\b` `\f`. Unknown `\X` keeps the
/// backslash literal (callers may receive paths that were never JSON-escaped).
/// `\u` Unicode escapes are intentionally not interpreted — out of scope for
/// this last-resort recovery path.
fn unescape_json_string_contents(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('/') => out.push('/'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('b') => out.push('\u{0008}'),
            Some('f') => out.push('\u{000C}'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- repair_json tests ---

    #[test]
    fn repair_trailing_comma() {
        let input = r#"{"key": "value",}"#;
        let repaired = repair_json(input);
        let parsed: serde_json::Value =
            serde_json::from_str(&repaired).expect("should be valid JSON");
        assert_eq!(parsed["key"], "value");
    }

    #[test]
    fn complete_edits_single_quotes_preserve_content() {
        let raw = r#"[{'old_string': '注意：， // literal /* keep */ don\'t "quote"', 'new_string': 'next：， // still /* literal */ can\'t',},]"#;
        let value = parse_complete_edits_string(raw).unwrap();
        assert_eq!(
            value[0]["old_string"],
            "注意：， // literal /* keep */ don't \"quote\""
        );
        assert_eq!(
            value[0]["new_string"],
            "next：， // still /* literal */ can't"
        );
        assert!(parse_complete_edits_string("[{'old_string':'ok','new_string':'cut").is_err());
        let mixed = r#"[{"old_string": 'don\'t： // keep', 'new_string': "can't， /* keep */",}]"#;
        let value = parse_complete_edits_string(mixed).unwrap();
        assert_eq!(value[0]["old_string"], "don't： // keep");
        assert_eq!(value[0]["new_string"], "can't， /* keep */");
    }

    #[test]
    fn complete_edits_shared_depth_and_byte_limits() {
        let hunk = serde_json::json!({"old_string": "old", "new_string": "new"});
        let mut nested = hunk.clone();
        for _ in 0..40 {
            nested = serde_json::json!([nested]);
        }
        assert!(validate_complete_edits(&nested).is_err());
        assert!(parse_complete_edits_string(&nested.to_string()).is_err());

        // Xen kẽ object/mảng/chuỗi để kiểm tra ngân sách không bị đặt lại.
        let mut layered = hunk.to_string();
        for _ in 0..12 {
            layered = serde_json::json!({"edits": [layered]}).to_string();
        }
        assert!(layered.len() < MAX_REPAIR_BYTES);
        assert!(parse_complete_edits_string(&layered).is_err());
        let mut shallow = hunk.to_string();
        for _ in 0..4 {
            shallow = serde_json::to_string(&shallow).unwrap();
        }
        assert_eq!(parse_complete_edits_string(&shallow).unwrap(), hunk);
        assert!(parse_complete_edits_string(&" ".repeat(MAX_REPAIR_BYTES + 1)).is_err());
        let oversized = serde_json::Value::String("x".repeat(MAX_REPAIR_BYTES + 1));
        assert!(validate_complete_edits(&oversized).is_err());
    }

    #[test]
    fn stringified_edits_with_unescaped_raw_string_quote_reports_syntax_not_depth_limit() {
        let broken = r##"[{"old_string": "search.execute(x)", "new_string": "search.execute(r#"{\"query\":\"chromosome\"}"#, &ctx)"}]"##;
        let err = parse_complete_edits_string(broken).unwrap_err();
        assert!(err.contains("invalid JSON syntax"), "got: {err}");
        assert!(
            err.contains("Pass `edits` directly as a JSON array"),
            "got: {err}"
        );
        assert!(!err.contains("depth limit"), "got: {err}");
        assert!(!err.contains("incomplete envelope"), "got: {err}");
    }

    #[test]
    fn stringified_edits_truncated_reports_unexpected_end_not_depth_limit() {
        let cut = r#"[{"old_string": "alpha", "new_string": "beta"#;
        let err = parse_complete_edits_string(cut).unwrap_err();
        assert!(
            err.contains("ended unexpectedly before closing"),
            "got: {err}"
        );
        assert!(!err.contains("depth limit"), "got: {err}");
    }

    #[test]
    fn stringified_edits_deeply_nested_reports_depth_limit() {
        let hunk = serde_json::json!({"old_string": "old", "new_string": "new"});
        let mut nested = hunk;
        for _ in 0..40 {
            nested = serde_json::json!([nested]);
        }
        let err = parse_complete_edits_string(&nested.to_string()).unwrap_err();
        assert!(err.contains("nesting depth limit"), "got: {err}");
    }

    #[test]
    fn repair_single_quotes() {
        let input = "{'key': 'value'}";
        let repaired = repair_json(input);
        let parsed: serde_json::Value =
            serde_json::from_str(&repaired).expect("should be valid JSON");
        assert_eq!(parsed["key"], "value");
    }

    #[test]
    fn repair_missing_closing_brace() {
        let input = r#"{"key": "value""#;
        let repaired = repair_json(input);
        let parsed: serde_json::Value =
            serde_json::from_str(&repaired).expect("should be valid JSON");
        assert_eq!(parsed["key"], "value");
    }

    #[test]
    fn repair_unquoted_keys() {
        let input = r#"{path: "src/main.rs"}"#;
        let repaired = repair_json(input);
        let parsed: serde_json::Value =
            serde_json::from_str(&repaired).expect("should be valid JSON");
        assert_eq!(parsed["path"], "src/main.rs");
    }

    #[test]
    fn repair_invalid_backslash_escape() {
        // \. is not a valid JSON escape — should be doubled to \\.
        let input = r#"{"pattern": "app\.rs"}"#;
        let repaired = repair_json(input);
        let parsed: serde_json::Value =
            serde_json::from_str(&repaired).expect("should be valid JSON after escape repair");
        // After repair \. becomes \\. which JSON parses as literal backslash + dot
        assert!(parsed["pattern"].as_str().unwrap().contains('.'));
    }

    #[test]
    fn repair_missing_comma_between_fields() {
        let input = r#"{"path": "src" "depth": 2}"#;
        let repaired = repair_json(input);
        // Should either parse or at least not panic
        let _ = serde_json::from_str::<serde_json::Value>(&repaired);
    }

    #[test]
    fn repair_markdown_fence_json() {
        let input = "```json\n{\"key\": \"value\"}\n```";
        let repaired = repair_json(input);
        let parsed: serde_json::Value =
            serde_json::from_str(&repaired).expect("should strip fences");
        assert_eq!(parsed["key"], "value");
    }

    #[test]
    fn repair_markdown_fence_no_lang() {
        let input = "```\n{\"key\": \"value\"}\n```";
        let repaired = repair_json(input);
        let parsed: serde_json::Value =
            serde_json::from_str(&repaired).expect("should strip fences");
        assert_eq!(parsed["key"], "value");
    }

    #[test]
    fn repair_json_escapes_unescaped_newline_inside_string() {
        let input = "{\n\"instruction\":\"line 1\nline 2\"\n}";
        let repaired = repair_json(input);
        let parsed: serde_json::Value =
            serde_json::from_str(&repaired).expect("should escape the literal newline");
        assert_eq!(parsed["instruction"], "line 1\nline 2");
    }

    // --- extract_json_fields tests ---

    #[test]
    fn extract_fields_basic_key_value() {
        let input = r#"{"file_path": "/src/main.rs", "pattern": "hello"}"#;
        let result = extract_json_fields(input);
        assert_eq!(result["file_path"], "/src/main.rs");
        assert_eq!(result["pattern"], "hello");
    }

    #[test]
    fn extract_fields_boolean_values() {
        let input = r#"{"recursive": true, "case_sensitive": false}"#;
        let result = extract_json_fields(input);
        assert_eq!(result["recursive"], true);
        assert_eq!(result["case_sensitive"], false);
    }

    #[test]
    fn extract_fields_bare_keys() {
        let input = r#"{path: "/tmp/foo", depth: 3}"#;
        let result = extract_json_fields(input);
        assert_eq!(result["path"], "/tmp/foo");
    }

    // --- extract_edit_file_args tests ---

    #[test]
    fn extract_edit_file_standard_escaped_newlines() {
        let input = r#"{"file_path": "/src/lib.rs", "old_string": "fn old(){\n}", "new_string": "fn new(){\n}"}"#;
        let result = extract_edit_file_args(input).expect("should parse");
        assert_eq!(result["file_path"], "/src/lib.rs");
        // \n sequences in old_string/new_string get unescaped to real newlines
        assert!(result["old_string"].as_str().unwrap().contains('\n'));
        assert!(result["new_string"].as_str().unwrap().contains('\n'));
    }

    #[test]
    fn extract_edit_file_returns_none_on_missing_markers() {
        let input = r#"{"file_path": "/src/lib.rs"}"#;
        assert!(extract_edit_file_args(input).is_none());
    }

    #[test]
    fn extract_edit_file_replace_all_true() {
        let input = r#"{"file_path": "/src/lib.rs", "old_string": "foo", "new_string": "bar", "replace_all": true}"#;
        let result = extract_edit_file_args(input).expect("should parse");
        assert_eq!(result["replace_all"], true);
    }

    #[test]
    fn extract_edit_hunks_recovers_truncated_array_closers() {
        let input = r#"[{"old_string":"fn a() { 1 }","new_string":"fn a() { 10 }""#;
        let hunks = extract_edit_hunks_from_text(input);
        assert_eq!(hunks.len(), 1, "{hunks:?}");
        assert_eq!(hunks[0]["old_string"], "fn a() { 1 }");
        assert_eq!(hunks[0]["new_string"], "fn a() { 10 }");
    }

    #[test]
    fn extract_edit_hunks_drops_truncated_new_string() {
        let input = r#"[{"old_string":"keep-me","new_string":"cut-off"#;
        let hunks = extract_edit_hunks_from_text(input);
        assert!(
            hunks.is_empty(),
            "truncated new_string must not become a hunk: {hunks:?}"
        );
    }

    #[test]
    fn extract_edit_hunks_keeps_complete_prefix_when_later_hunk_is_cut() {
        let input = concat!(
            r#"[{"old_string":"aaa","new_string":"bbb"},"#,
            r#"{"old_string":"ccc","new_string":"dd"#,
        );
        let hunks = extract_edit_hunks_from_text(input);
        assert_eq!(hunks.len(), 1, "{hunks:?}");
        assert_eq!(hunks[0]["new_string"], "bbb");
    }

    #[test]
    fn extract_edit_file_args_from_edits_array_form() {
        let input =
            r#"{"file_path":"/src/lib.rs","edits":[{"old_string":"foo","new_string":"bar"}]}"#;
        let result = extract_edit_file_args(input).expect("should parse edits array");
        assert_eq!(result["file_path"], "/src/lib.rs");
        assert_eq!(result["old_string"], "foo");
        assert_eq!(result["new_string"], "bar");
        assert!(result["edits"].is_array());
    }

    #[test]
    fn repair_json_closes_truncated_array() {
        let repaired = repair_json(r#"[{"k":"v""#);
        let v: serde_json::Value = serde_json::from_str(&repaired)
            .unwrap_or_else(|e| panic!("array closer missing: {repaired:?}: {e}"));
        assert!(v.is_array(), "{repaired}");
        assert_eq!(v[0]["k"], "v");
    }

    #[test]
    fn repair_json_closes_mixed_object_then_array() {
        let repaired = repair_json(r#"{"items":[{"k":"v""#);
        let v: serde_json::Value = serde_json::from_str(&repaired)
            .unwrap_or_else(|e| panic!("mixed closer missing: {repaired:?}: {e}"));
        assert_eq!(v["items"][0]["k"], "v");
    }

    // --- repair_tool_args tests ---

    #[test]
    fn stringified_candidate_requires_complete_payload() {
        for raw in [
            r#"[{"old_string":"old","new_string":"cut"#,
            r#"[{"content":"cut\""#,
            r#"[{"content":"cut\\"#,
        ] {
            assert!(parse_candidate(raw).is_err(), "{raw}");
        }
        let raw = r#"[{"old_string":"old","new_string":"complete\"quote\\""#;
        assert!(parse_candidate(raw).is_err());
        for raw in [
            r#"[{"old_string":"old","new_string":"new"}"#,
            r#"[{"old_string":"old","new_string":"new"}],{"old_string":"cut"#,
            r#"[{"old_string":"old","new_string":"new"}}]"#,
        ] {
            assert!(parse_candidate(raw).is_err(), "{raw}");
        }
        let raw = r#"[{"old_string":"old","new_string":"complete\"quote\\",},]"#;
        let decoded = parse_candidate(raw).unwrap();
        assert_eq!(decoded[0]["new_string"], "complete\"quote\\");
    }

    #[test]
    fn stringified_schema_repair_never_fabricates_edit_text() {
        let schema = serde_json::json!({"properties":{"edits":{"type":"array"}}});
        let args =
            serde_json::json!({"edits":r#"[{"old_string":"old","new_string":"cut"#}).to_string();
        assert_eq!(repair_stringified_structured_fields(&args, &schema), args);
        let args = serde_json::json!({"edits":r#"[{"old_string":"old","new_string":"complete""#})
            .to_string();
        assert_eq!(repair_stringified_structured_fields(&args, &schema), args);
        let args =
            serde_json::json!({"edits":r#"[{"old_string":"old","new_string":"complete",},]"#})
                .to_string();
        let repaired = repair_stringified_structured_fields(&args, &schema);
        let v: serde_json::Value = serde_json::from_str(&repaired).unwrap();
        assert_eq!(v["edits"][0]["new_string"], "complete");
    }

    #[cfg(feature = "tools")]
    #[test]
    fn stringified_actions_cut_text_uses_complete_siblings_after_schema_repair() {
        let schema = serde_json::json!({"properties":{"actions":{"type":"array"}}});
        let args = serde_json::json!({
            "actions": "[{\"content\":\"cut",
            "content": "from sibling",
            "status": "in_progress"
        })
        .to_string();
        let repaired = repair_stringified_structured_fields(&args, &schema);
        let normalized = crate::tools::todo::normalize_todo_write_args(&repaired);
        let v: serde_json::Value = serde_json::from_str(&normalized).unwrap();
        assert_eq!(
            v["actions"],
            serde_json::json!([{
                "content":"from sibling", "status":"in_progress"
            }])
        );
        let cut_only = serde_json::json!({"actions":"[{\"content\":\"cut"});
        let mut decoded = cut_only.clone();
        decode_lenient_array_field(&mut decoded, "actions", false);
        assert_eq!(decoded, cut_only);
    }

    #[test]
    fn repair_tool_args_passes_valid_json_through() {
        let input = r#"{"file_path":"/tmp/a.rs","content":"x"}"#;
        assert_eq!(repair_tool_args("write", input), input);
    }

    #[test]
    fn repair_tool_args_fixes_fence_wrapped_json() {
        let input = "```json\n{\"file_path\":\"/tmp/a.rs\",\"content\":\"x\"}\n```";
        let out = repair_tool_args("write", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("should parse");
        assert_eq!(v["file_path"], "/tmp/a.rs");
    }

    #[test]
    fn repair_tool_args_keeps_empty_object_untouched() {
        // Empty `{}` is valid JSON — we must not paper over it by inventing fields.
        // Callers surface it as a user-visible error instead.
        assert_eq!(repair_tool_args("write", "{}"), "{}");
    }

    #[test]
    fn repair_tool_args_returns_original_when_unsalvageable() {
        // Pure garbage with no extractable key=value pairs → return as-is so
        // the tool emits the real parse error (not a misleading repaired stub).
        let input = "!!!";
        assert_eq!(repair_tool_args("write", input), "!!!");
    }

    // --- Windows-path unescape regression tests ---
    //
    // Properly-escaped Windows paths arrive in raw form as `\` `\` `t` (3 chars).
    // The old `.replace("\\t", "\t")` chain mistakenly matched the literal "\t"
    // formed by the second backslash + the t, turning `\\test` into `\<TAB>est`.

    #[test]
    fn extract_fields_windows_path_keeps_backslash_t() {
        // JSON-legal: every Windows backslash doubled.
        let input = r#"{"file_path": "D:\\work\\prj\\test-wsd\\run.py"}"#;
        let result = extract_json_fields(input);
        assert_eq!(
            result["file_path"], "D:\\work\\prj\\test-wsd\\run.py",
            "escaped backslashes must collapse to single backslashes, not produce TAB",
        );
        assert!(
            !result["file_path"].as_str().unwrap().contains('\t'),
            "no tab character should appear",
        );
    }

    #[test]
    fn extract_fields_unc_long_path_prefix() {
        // \\?\D:\... long-path prefix, fully escaped → \\?\D:\test-wsd\run.py
        let input = r#"{"file_path": "\\\\?\\D:\\test-wsd\\run.py"}"#;
        let result = extract_json_fields(input);
        assert_eq!(result["file_path"], "\\\\?\\D:\\test-wsd\\run.py");
    }

    #[test]
    fn extract_fields_literal_backslash_n_preserved() {
        // Raw `\` `\` `n` must decode to `\n` (backslash + n), not a newline —
        // sequential `.replace` could swap order and produce a real newline here.
        let input = r#"{"x": "a\\nb"}"#;
        let result = extract_json_fields(input);
        assert_eq!(result["x"], "a\\nb");
        assert!(!result["x"].as_str().unwrap().contains('\n'));
    }

    #[test]
    fn extract_fields_real_escapes_still_work() {
        // Don't regress the intended behavior: \n → newline, \t → tab, \" → ".
        let input = r#"{"a": "line1\nline2", "b": "col1\tcol2", "c": "say \"hi\""}"#;
        let result = extract_json_fields(input);
        assert_eq!(result["a"], "line1\nline2");
        assert_eq!(result["b"], "col1\tcol2");
        assert_eq!(result["c"], "say \"hi\"");
    }

    #[test]
    fn extract_edit_file_windows_path_in_old_string() {
        // old_string/new_string go through unescape_field_value(_end). A Windows
        // path embedded in them must not have its `\t` swallowed into a tab.
        let input = r#"{"file_path": "/src/x.py", "old_string": "p = 'C:\\foo\\test.py'", "new_string": "p = 'C:\\foo\\bar.py'"}"#;
        let result = extract_edit_file_args(input).expect("should parse");
        assert_eq!(result["old_string"], "p = 'C:\\foo\\test.py'");
        assert_eq!(result["new_string"], "p = 'C:\\foo\\bar.py'");
        assert!(!result["old_string"].as_str().unwrap().contains('\t'));
    }

    // --- pre_escape_windows_paths_in_json regression tests ---
    //
    // The fast path in `repair_tool_args` would otherwise hand
    // `{"file_path": "D:\test\foo.py"}` (spec-valid JSON) straight to
    // `serde_json::from_str`, which decodes `\t`→TAB and `\f`→FF.
    // c1f33e62 only fixed `extract_json_fields` (last-resort); the main
    // path needed its own guard.

    #[test]
    fn repair_tool_args_rescues_windows_path_in_valid_json() {
        // Model emits valid JSON with a single-backslash Windows path —
        // this would silently decode to "D:<TAB>est<FF>oo.py" without
        // the pre-pass. Raw bytes: `D` `:` `\` `t` `e` `s` `t` `\` `f`...
        let input = "{\"file_path\": \"D:\\test\\foo.py\"}";
        let out = repair_tool_args("read", input);
        let v: serde_json::Value =
            serde_json::from_str(&out).expect("should be valid JSON after pre-pass");
        assert_eq!(v["file_path"], "D:\\test\\foo.py");
        let s = v["file_path"].as_str().unwrap();
        assert!(!s.contains('\t'), "tab must not appear: got {:?}", s);
        assert!(
            !s.contains('\u{000C}'),
            "form feed must not appear: got {:?}",
            s
        );
    }

    #[test]
    fn repair_tool_args_idempotent_on_correctly_escaped_path() {
        // Properly escaped Windows path — pre-pass must not double again.
        // Raw bytes: `D` `:` `\` `\` `w` `o` `r` `k` `\` `\` `a` ...
        let input = r#"{"file_path": "D:\\work\\app.py"}"#;
        let out = repair_tool_args("read", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(v["file_path"], "D:\\work\\app.py");
    }

    #[test]
    fn repair_tool_args_preserves_unc_long_path_prefix() {
        // \\?\D:\... long-path prefix, fully escaped. The leading
        // \\\\?\\ region must survive pre-pass and parse correctly.
        let input = r#"{"file_path": "\\\\?\\D:\\test-wsd\\run.py"}"#;
        let out = repair_tool_args("read", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(v["file_path"], "\\\\?\\D:\\test-wsd\\run.py");
    }

    #[test]
    fn repair_tool_args_non_path_string_with_tab_preserved() {
        // Drive-letter heuristic must NOT fire on plain text containing
        // a `\t` escape — `category:\n…` looks superficially similar
        // (alpha-then-`:`-then-`\`) but `y` is the tail of a word, not
        // a single-letter drive. The tab MUST be decoded as a tab.
        let input = r#"{"category": "fast\ttab\nnewline"}"#;
        let out = repair_tool_args("write", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        let s = v["category"].as_str().unwrap();
        assert!(s.contains('\t'), "real \\t should remain a tab: {:?}", s);
        assert!(
            s.contains('\n'),
            "real \\n should remain a newline: {:?}",
            s
        );
    }

    #[test]
    fn repair_tool_args_word_ending_with_colon_then_backslash_is_not_path() {
        // `category:\nimportant` — drive letter must be SINGLE alpha,
        // not the tail of a longer word. False-positive would corrupt
        // the intended newline into the two chars `\` + `n`.
        let input = r#"{"label": "category:\nimportant"}"#;
        let out = repair_tool_args("write", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        let s = v["label"].as_str().unwrap();
        assert!(s.contains('\n'), "newline should survive: got {:?}", s);
        assert!(
            !s.contains('\\'),
            "no literal backslash should remain: got {:?}",
            s
        );
    }

    /// Reverted-fix regression pin. A previous attempt added a
    /// "skip if body contains `\n` or `\r` escape" guard to
    /// `looks_like_windows_path` to defend content-with-embedded-
    /// path bodies. It broke Windows paths whose own filenames
    /// start with `n` or `r` — `D:\new`, `D:\node_modules`,
    /// `D:\readme.txt`, `\nightly\foo`, etc. — because those
    /// contain a `\` + `n` (or `\r`) byte pair that the guard
    /// misread as a newline escape. Eval matrix went 14 → 27
    /// before the revert.
    ///
    /// Pin the loose-path case so any future "body shape" guard
    /// has to keep it working.
    #[test]
    fn repair_tool_args_loose_windows_path_with_n_dir_name_still_rewrites() {
        // Raw JSON: `{"file_path": "D:\new\foo.py"}` — model emits
        // single-backslash Windows path with a directory called
        // `new`. The bytes between the inner quotes are `D` `:`
        // `\` `n` `e` `w` `\` `f` `o` `o` `.` `p` `y`. The pre-
        // escape pass MUST double the `\n` and `\f` so the path
        // round-trips, otherwise serde decodes `\n` → newline and
        // the path turns into `D:<newline>ew<formfeed>oo.py`.
        let input = "{\"file_path\": \"D:\\new\\foo.py\"}";
        let out = repair_tool_args("read", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        let p = v["file_path"].as_str().unwrap();
        assert_eq!(
            p, "D:\\new\\foo.py",
            "loose Windows path with `\\n` substring must round-trip; got {:?}",
            p
        );
        assert!(
            !p.contains('\n'),
            "no real newline must leak through: {:?}",
            p
        );
        assert!(
            !p.contains('\u{000C}'),
            "no form feed must leak through: {:?}",
            p
        );
    }

    /// Python source like `class A:\n    pass\n` has a single
    /// uppercase letter preceded by whitespace, then `:`, then
    /// `\` from the JSON `\n` escape. The old tail-of-word guard
    /// only rejected multi-letter words, so single-letter "names"
    /// (class names, match arms, switch labels) slipped through
    /// and every `\n`/`\t` in the file body got doubled, writing
    /// the file as one line of literal `\n` characters. This is
    /// the v4.23.2 tool-error regression — `notify.py` rewrites
    /// turned into 1 line of garbage.
    #[test]
    fn repair_tool_args_single_letter_label_before_newline_is_not_path() {
        let input = r#"{"file_path": "/tmp/notify.py", "content": "class A:\n    pass\n"}"#;
        let out = repair_tool_args("write", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        let content = v["content"].as_str().unwrap();
        assert!(
            content.contains('\n'),
            "newline must survive — file becomes 1-line garbage otherwise: got {:?}",
            content
        );
        assert!(
            !content.contains("\\n"),
            "literal backslash-n must not appear: got {:?}",
            content
        );
        assert_eq!(content, "class A:\n    pass\n");
    }

    #[test]
    fn repair_tool_args_content_with_escaped_windows_path_keeps_newlines() {
        // The Windows "审核" screenshot bug: a write_file whose CONTENT is a
        // multi-line Python script that *references* a correctly-escaped
        // Windows path (`C:\\Users\\…`). The path made looks_like_windows_path
        // fire on the WHOLE content body, and rewrite_windows_path_body then
        // doubled every real `\n` newline into a literal backslash-n — landing
        // the 4-line script on disk as ONE line of broken Python (the
        // `(813 bytes, 1 lines)` in the report), after which `python` exits 1
        // and the agent loops forever "fixing the encoding".
        //
        // Now the gate only fires on UNDER-escaped (single-backslash) drive
        // paths, so the already-`\\`-escaped path is left alone and the real
        // newlines survive.
        let input = r#"{"file_path":"D:\\jeikcode\\read_excel.py","content":"import openpyxl\nimport os\nexcel_path = r'C:\\Users\\Administrator\\Desktop\\文章.xlsx'\nprint(os.path.exists(excel_path))\n"}"#;
        let out = repair_tool_args("write", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        let content = v["content"].as_str().unwrap();
        assert!(
            content.contains('\n'),
            "real newlines must survive — file becomes 1-line garbage otherwise: got {:?}",
            content
        );
        assert!(
            !content.contains("\\n"),
            "no literal backslash-n must appear: got {:?}",
            content
        );
        // The escaped path must still decode to single backslashes.
        assert!(
            content.contains(r"C:\Users\Administrator\Desktop\文章.xlsx"),
            "embedded Windows path must round-trip: got {:?}",
            content
        );
        assert_eq!(
            content.lines().count(),
            4,
            "should be a 4-line script, not collapsed to 1: got {:?}",
            content
        );
    }

    #[test]
    fn repair_tool_args_lowercase_drive_letter_recognized() {
        // Lowercase `c:\` is also a valid Windows drive prefix.
        let input = "{\"file_path\": \"c:\\users\\me\\file.txt\"}";
        let out = repair_tool_args("read", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(v["file_path"], "c:\\users\\me\\file.txt");
    }

    #[test]
    fn repair_tool_args_windows_path_in_malformed_json_recovered() {
        // Pre-pass + repair_json combined: trailing comma (parses-fail)
        // AND single-backslash Windows path. Pre-pass fixes the path
        // first, then repair_json strips the trailing comma.
        let input = "{\"file_path\": \"D:\\test\\foo.py\",}";
        let out = repair_tool_args("read", input);
        let v: serde_json::Value =
            serde_json::from_str(&out).expect("should recover via repair_json");
        assert_eq!(v["file_path"], "D:\\test\\foo.py");
    }

    #[test]
    fn repair_tool_args_windows_path_rescue_scoped_to_path_keys() {
        // KEY-SCOPED (option 1): a lone-backslash drive path is disambiguated in
        // `file_path` (genuinely a path), but a `\n`/`\t` inside `old_string` is
        // taken as the JSON escape the model wrote — NOT doubled into a literal
        // backslash — so valid code/text isn't corrupted. (Models must escape
        // paths they embed in code, e.g. `D:\\test`.)
        let input = "{\"file_path\": \"D:\\test\\foo.py\", \"old_string\": \"x = 'C:\\nfoo'\"}";
        let out = repair_tool_args("edit", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        // file_path: the lone-backslash path rescued to literal backslashes.
        assert_eq!(v["file_path"], "D:\\test\\foo.py");
        // old_string: the `\n` stays the model's intended NEWLINE, not `\\n`.
        assert_eq!(v["old_string"], "x = 'C:\nfoo'");
    }

    #[test]
    fn repair_tool_args_drive_shape_in_non_path_value_not_rewritten() {
        // KEY-SCOPED: a drive-letter shape in a NON-path value (`cmd`) is left
        // exactly as the model wrote it — only file_path/path get the path pass.
        // A properly-escaped path round-trips unchanged; the pre-pass walker still
        // honours `\"` when locating the string close.
        let input = "{\"cmd\": \"run \\\"D:\\\\foo.exe\\\"\"}";
        let out = repair_tool_args("run_command", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(v["cmd"], "run \"D:\\foo.exe\"");
    }

    #[test]
    #[cfg(windows)]
    fn bash_repair_routes_unmistakable_powershell_without_outer_shell() {
        let input = r#"{"command":"Get-Process | Where-Object { $_.Name -eq 'node.exe' }"}"#;
        let out = repair_and_route_shell_args("run_command", input);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["shell"], "powershell");
        assert_eq!(
            value["command"],
            "Get-Process | Where-Object { $_.Name -eq 'node.exe' }"
        );
    }

    #[test]
    #[cfg(windows)]
    fn bash_repair_does_not_reinterpret_generic_or_explicit_nested_shells() {
        let generic = r#"{"command":"printf '%s\\n' \"$HOME\""}"#;
        assert_eq!(repair_and_route_shell_args("run_command", generic), generic);
        let nested =
            r#"{"command":"powershell -Command \"Get-Process | Where-Object { $_.Name }\""}"#;
        assert_eq!(repair_and_route_shell_args("run_command", nested), nested);
    }

    #[test]
    #[cfg(windows)]
    fn bash_repair_normalizes_known_shell_aliases_and_cmd_field_only() {
        let input = r#"{"cmd":"Get-CimInstance Win32_Process","shell":"pwsh"}"#;
        let out = repair_and_route_shell_args("run_command", input);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["command"], "Get-CimInstance Win32_Process");
        assert_eq!(value["shell"], "powershell");
        assert!(value.get("cmd").is_none());

        let cmd = r#"{"command":"for /f %i in ('where node') do @echo %i"}"#;
        let out = repair_and_route_shell_args("run_command", cmd);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["shell"], "cmd");
    }

    #[test]
    #[cfg(windows)]
    fn bash_repair_preserves_unknown_explicit_shell_and_script_bytes() {
        let input = r#"{"command":"Invoke-StrangeThing --raw '$x'","shell":"custom-shell"}"#;
        assert_eq!(repair_and_route_shell_args("run_command", input), input);
    }

    #[test]
    fn shell_repair_does_not_promote_description_to_command() {
        let input = r#"{"description":"Run: git status -s","summary":"看工作区"}"#;
        assert_eq!(repair_and_route_shell_args("run_command", input), input);
    }

    #[test]
    fn shell_repair_normalizes_command_and_summary_aliases() {
        let input = r#"{"CommandLine":"cargo check","decripiton":"确认编译"}"#;
        let out = repair_and_route_shell_args("run_command", input);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["command"], "cargo check");
        assert_eq!(value["summary"], "确认编译");
        assert!(value.get("CommandLine").is_none());
        assert!(value.get("decripiton").is_none());

        let lower = r#"{"commandline":"git status","description":"看工作区"}"#;
        let out = repair_and_route_shell_args("run_command", lower);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["command"], "git status");
        assert_eq!(value["summary"], "看工作区");
        assert!(value.get("commandline").is_none());
        assert!(value.get("description").is_none());
    }

    #[test]
    fn shell_repair_drops_alias_keys_when_canonical_command_already_exists() {
        // 复现 deepseek-v4.1-flash-command 的真实错误参数：模型同时发出
        // CommandLine 与 canonical command，bash Args 的 serde alias 会报 duplicate field。
        let input = r#"{"CommandLine":"true","command":"sed -n '300,420p' crates/jeikcode-tuix/src/modals/session_picker.rs","cwd":"E:/code/jeikcode","workdir":"ignored","summary":"查看 SessionPicker Enter 选择逻辑"}"#;
        let out = repair_and_route_shell_args("run_command", input);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            value["command"],
            "sed -n '300,420p' crates/jeikcode-tuix/src/modals/session_picker.rs"
        );
        assert_eq!(value["cwd"], "E:/code/jeikcode");
        assert!(value.get("CommandLine").is_none());
        assert!(value.get("workdir").is_none());

        let lower = r#"{"commandLine":"cd E:/code/jeikcode","command":"grep -n \"on_submit();\" crates/jeikcode-tuix/src/event_loop/mod.rs","cwd":"E:/code/jeikcode"}"#;
        let out = repair_and_route_shell_args("run_command", lower);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            value["command"],
            "grep -n \"on_submit();\" crates/jeikcode-tuix/src/event_loop/mod.rs"
        );
        assert!(value.get("commandLine").is_none());

        let alias_only = r#"{"commandLine":"cargo test"}"#;
        let out = repair_and_route_shell_args("bash", alias_only);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["command"], "cargo test");
        assert!(value.get("commandLine").is_none());

        let empty_canonical = r#"{"command":"","commandLine":"cargo test"}"#;
        let out = repair_and_route_shell_args("run_command", empty_canonical);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["command"], "cargo test");
        assert!(value.get("commandLine").is_none());
    }

    #[test]
    fn shell_repair_heals_unclosed_quotes_preventing_unexpected_eof() {
        let broken =
            r#"{"command":"python -c \"import sqlite3; conn = sqlite3.connect('test.db')"}"#;
        let out = repair_and_route_shell_args("run_command", broken);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            value["command"],
            "python -c \"import sqlite3; conn = sqlite3.connect('test.db')\""
        );

        let single_broken = r#"{"command":"python -c 'import json; print(\"ok\")"}"#;
        let out_single = repair_and_route_shell_args("run_command", single_broken);
        let val_single: serde_json::Value = serde_json::from_str(&out_single).unwrap();
        assert_eq!(
            val_single["command"],
            "python -c 'import json; print(\"ok\")'"
        );
    }

    #[test]
    fn shell_repair_heals_inline_script_backticks_preventing_bash_substitution_eof() {
        // 双引号内部未转义的 Markdown 三反引号 ``` 阻断 Bash EOF
        let raw = r#"{"command":"python -c \"content = '```'; print(len(content))\""}"#;
        let out = repair_and_route_shell_args("run_command", raw);
        let val: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            val["command"],
            r#"python -c "content = '\`\`\`'; print(len(content))""#
        );

        // 已经转义过的反引号不重复转义 (JSON 中字面量反斜杠为 \\)
        let already_escaped =
            r#"{"command":"python -c \"content = '\\`\\`\\`'; print(len(content))\""}"#;
        let out_escaped = repair_and_route_shell_args("run_command", already_escaped);
        let val_escaped: serde_json::Value = serde_json::from_str(&out_escaped).unwrap();
        assert_eq!(
            val_escaped["command"],
            r#"python -c "content = '\`\`\`'; print(len(content))""#
        );
    }

    #[test]
    fn shell_repair_heals_inline_script_single_quotes_cross_languages() {
        let q = r#"'\''"#;

        // Python 单引号错误转义被自动修复为 POSIX '\''
        let raw_py = r#"{"command":"python -c 'import json; print(\\'hello\\')'"}"#;
        let out_py = repair_and_route_shell_args("run_command", raw_py);
        let val_py: serde_json::Value = serde_json::from_str(&out_py).unwrap();
        assert_eq!(
            val_py["command"],
            format!("python -c 'import json; print({q}hello{q})'")
        );

        // Node.js / Vue 单引号错误转义被自动修复
        let raw_node = r#"{"command":"node -e 'console.log(\\'vue-template\\')'"}"#;
        let out_node = repair_and_route_shell_args("run_command", raw_node);
        let val_node: serde_json::Value = serde_json::from_str(&out_node).unwrap();
        assert_eq!(
            val_node["command"],
            format!("node -e 'console.log({q}vue-template{q})'")
        );

        // C / C++ 内联源码字符字面量自愈
        let raw_c = r#"{"command":"gcc -x c - <<< 'int main() { char c = \\'z\\'; return 0; }'"}"#;
        let out_c = repair_and_route_shell_args("run_command", raw_c);
        let val_c: serde_json::Value = serde_json::from_str(&out_c).unwrap();
        assert_eq!(
            val_c["command"],
            format!("gcc -x c - <<< 'int main() {{ char c = {q}z{q}; return 0; }}'")
        );
    }

    #[test]
    fn repair_json_heals_chinese_quotes_and_fullwidth_punctuation() {
        let input = "{\u{201C}command\u{201D}\u{FF1A} \u{201C}git status\u{201D}\u{FF0C} \u{201C}shell\u{201D}\u{FF1A} \u{201C}default\u{201D}}";
        let out = repair_json(input);
        let val: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(val["command"], "git status");
        assert_eq!(val["shell"], "default");
    }

    #[test]
    fn repair_json_preserves_chinese_punctuation_and_quotes_inside_string_values() {
        let input = r#"{"file_path": "docs/notice.md", "content": "注意：欢迎来到“开源社区”，这里有：大会、共创、中奖！",}"#;
        let out = repair_json(input);
        let val: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            val["content"], "注意：欢迎来到“开源社区”，这里有：大会、共创、中奖！",
            "正文内部的中文引号、冒号、逗号、顿号绝对不能被误伤或篡改！"
        );
    }

    #[test]
    fn repair_json_heals_bare_python_and_js_literals() {
        let input = r#"{"flag": True, "count": False, "data": None, "extra": undefined}"#;
        let out = repair_json(input);
        let val: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(val["flag"], true);
        assert_eq!(val["count"], false);
        assert_eq!(val["data"], serde_json::Value::Null);
        assert_eq!(val["extra"], serde_json::Value::Null);
    }

    #[test]
    fn repair_json_strips_js_comments() {
        let input = r#"{
            // line comment
            "command": "git status", /* inline block comment */
            "shell": "default" // trailing comment
        }"#;
        let out = repair_json(input);
        let val: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(val["command"], "git status");
        assert_eq!(val["shell"], "default");
    }

    #[test]
    fn repair_json_extracts_outermost_json_from_chit_chat() {
        let input = "Here is the tool call you requested:\n<arguments>\n{\"command\": \"git diff\"}\n</arguments>\nHope this helps!";
        let out = repair_json(input);
        let val: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(val["command"], "git diff");
    }

    #[test]
    fn repair_json_heals_unclosed_trailing_string_and_braces() {
        let truncated = r#"{"command": "git checkout -b feature/test"#;
        let out = repair_json(truncated);
        let val: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(val["command"], "git checkout -b feature/test");
    }

    #[test]
    fn pre_escape_idempotent_under_double_application() {
        // Belt-and-suspenders: pre-pass must be a fixed point so a
        // future refactor that accidentally applies it twice doesn't
        // double-escape paths.
        let once = pre_escape_windows_paths_in_json(r#"{"p": "D:\\a\\b"}"#);
        let twice = pre_escape_windows_paths_in_json(&once);
        assert_eq!(once, twice, "pre_escape should be idempotent");
    }

    /// `\u` Unicode escapes inside a drive-letter string must survive
    /// the Windows pre-pass intact. `\u` is the 6-char `\uXXXX` JSON
    /// escape — not a single-char ambiguity like `\t`/`\n` that could
    /// arise from a literal Windows path. Treating it as ambiguous
    /// would corrupt legitimate Unicode escapes (`张` for "张" in
    /// `C:\Users\张三\…`) by doubling the backslash and turning the
    /// Chinese name into the literal text `张`.
    #[test]
    fn pre_escape_preserves_unicode_escape_in_windows_path() {
        // Raw bytes: `C` `:` `\` `\` `U` `s` `e` `r` `s` `\` `\` `\` `u` `5` `f` `2` `0` …
        // After JSON decode that's `C:\Users\张三\file.txt`.
        let input = r#"{"file_path": "C:\\Users\\张三\\file.txt"}"#;
        let out = repair_tool_args("read", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(v["file_path"], "C:\\Users\\张三\\file.txt");
        // Negative: bytes after pre-pass MUST NOT contain `\\u` —
        // that would mean we doubled the backslash and broke the
        // Unicode escape. Check via the round-trip: if the decoded
        // string contains a literal `\u` substring, the pre-pass
        // corrupted it.
        let s = v["file_path"].as_str().unwrap();
        assert!(
            !s.contains("\\u"),
            "Unicode escape must not survive as literal `\\u`; got {s:?}",
        );
    }

    /// Mixed: `\u` preserved (legit escape) AND `\t`/`\f` doubled
    /// (Windows path chars). The path-context heuristic applies per
    /// `\X` pair independently. JSON body `D:\testA\foo` should
    /// decode to `D:\testA\foo` — the `A` from `A` snaps directly
    /// onto `test` because no backslash separates them in the source.
    #[test]
    fn pre_escape_mixes_unicode_escape_with_ambiguous_letter() {
        let input = "{\"file_path\": \"D:\\test\\u0041\\foo\"}";
        let out = repair_tool_args("read", input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        // \t → literal `\t`; A → "A"; \f → literal `\f`.
        assert_eq!(v["file_path"], "D:\\testA\\foo");
    }

    // --- repair_json in_string awareness regression tests ---
    //
    // These call `repair_json` DIRECTLY rather than through
    // `repair_tool_args` because the end-to-end `extract_json_fields`
    // fallback otherwise rescues these scenarios and masks the
    // structural-pass bugs. The contract under test is "repair_json's
    // output should be parseable when the input was already mostly
    // valid, even if string contents look JSON-shaped".

    #[test]
    fn repair_json_brace_balance_ignores_braces_in_strings() {
        // Pre-fix brace balance counted `{` inside the string value,
        // saw 2 `{` vs 1 `}`, and appended a spurious closing brace,
        // producing `{"k":"v{"}}` which fails to parse.
        let input = r#"{"old_string": "fn main() {"}"#;
        let repaired = repair_json(input);
        let v: serde_json::Value = serde_json::from_str(&repaired).unwrap_or_else(|e| {
            panic!("brace balance should not over-close; got {repaired:?}: {e}")
        });
        assert_eq!(v["old_string"], "fn main() {");
    }

    #[test]
    fn repair_json_unquoted_key_does_not_quote_inside_string() {
        // String value contains `{ class: foo }` which looks like an
        // unquoted-key pattern. Pre-fix the walker happily inserted
        // `"class"` INSIDE the string, mutating the model's content
        // and corrupting the JSON to boot.
        let input = r#"{"outer": "snippet { class: foo }", "n": 1}"#;
        let repaired = repair_json(input);
        let v: serde_json::Value = serde_json::from_str(&repaired).unwrap_or_else(|e| {
            panic!("unquoted-key fix must not touch string content; got {repaired:?}: {e}")
        });
        assert_eq!(v["outer"], "snippet { class: foo }");
    }

    #[test]
    fn repair_json_trailing_comma_skips_literal_inside_string() {
        // Pre-fix used `result.replace(",}", "}")` globally, so a
        // string value containing `,}` literal got its content
        // rewritten to `}`.
        let input = r#"{"outer": "tail,}", "n": 1}"#;
        let repaired = repair_json(input);
        let v: serde_json::Value = serde_json::from_str(&repaired).unwrap_or_else(|e| {
            panic!("trailing-comma replace must not touch strings; got {repaired:?}: {e}")
        });
        assert_eq!(v["outer"], "tail,}");
    }

    #[test]
    fn repair_json_handles_multiple_braces_in_source_string() {
        // edit_file old_string with nested `{ }` in source — common
        // for Rust/JS code. With unquoted-key + brace-balance both
        // fixed, the walker leaves the string alone and brace count
        // nets to zero from the envelope's perspective.
        let input = r#"{"old_string": "fn x() { if y { return z; } }", "k": 1}"#;
        let repaired = repair_json(input);
        let v: serde_json::Value = serde_json::from_str(&repaired).unwrap_or_else(|e| {
            panic!("nested braces in string must not break repair; got {repaired:?}: {e}")
        });
        assert_eq!(v["old_string"], "fn x() { if y { return z; } }");
    }

    #[test]
    fn repair_json_unquoted_key_outside_string_still_works() {
        // Make sure the in_string guard doesn't disable the normal
        // unquoted-key fix on real unquoted keys.
        let input = r#"{path: "src/main.rs", depth: 2}"#;
        let repaired = repair_json(input);
        let v: serde_json::Value =
            serde_json::from_str(&repaired).expect("legit unquoted keys must still be wrapped");
        assert_eq!(v["path"], "src/main.rs");
        assert_eq!(v["depth"], 2);
    }

    #[test]
    fn repair_json_trailing_comma_outside_string_still_removed() {
        // Make sure the in_string guard doesn't disable the normal
        // trailing-comma removal on real trailing commas.
        let input = r#"{"k": "v",}"#;
        let repaired = repair_json(input);
        let v: serde_json::Value =
            serde_json::from_str(&repaired).expect("legit trailing comma must still be stripped");
        assert_eq!(v["k"], "v");
    }
}

// ---------------------------------------------------------------------------
// Middleware: normalize tool-call argument JSON before execution.
// ---------------------------------------------------------------------------

use async_trait::async_trait;
use jeikcode_kernel::middleware::{BeforeOutcome, ToolMiddleware};
use jeikcode_kernel::request::RequestCtx;
use jeikcode_kernel::tool::{Tool, ToolCall};
// Referenced only by the `#[cfg(test)]` stubs below (via `use super::*`); importing it
// unconditionally is dead code in a non-test build.
#[cfg(test)]
use jeikcode_kernel::tool::ToolResult;
use std::sync::Arc;

/// Repairs a tool call's JSON arguments in place before the call executes.
///
/// Kernel tools deserialize their arguments directly
/// (`serde_json::from_str(&call.arguments)`), so any non-conforming JSON the
/// model emits — trailing commas, single quotes, unescaped source-code quotes /
/// newlines, markdown code fences, ambiguous Windows backslash paths — fails the
/// *entire* tool call. Weaker models trip this constantly when writing files or
/// editing code, which surfaces to the user as "write failed / nothing happens".
///
/// The former core dispatch ran `repair_tool_args` over arguments before execution;
/// the layered kernel has no built-in equivalent. This middleware preserves that
/// tolerance by rewriting `call.arguments` in [`before`](ToolMiddleware::before).
///
/// **Register it FIRST** (ahead of any approval gate) so the bytes an approval
/// gate sees are exactly the bytes that execute — the repaired, valid JSON. The
/// repair chain leaves already-valid JSON untouched EXCEPT an under-escaped
/// Windows drive path in a `file_path`/`path` VALUE, which it intentionally
/// rewrites (`{"file_path":"D:\test"}` is valid JSON that mis-decodes to
/// `D:<TAB>est`) — `content`/`old_string` values are never rewritten. It returns
/// hopelessly broken input unchanged, so rewriting unconditionally is safe and
/// never blocks: a
/// non-repairable payload still reaches the tool, which surfaces the real parse
/// error to the model.
pub struct RepairToolArgsMiddleware;

impl RepairToolArgsMiddleware {
    /// Normalize the call's arguments to valid JSON in place, selecting the
    /// `edit_file` specialized extractor by `tool_name`. Extracted from `before`
    /// so it can be unit-tested without a `Tool`/`RequestCtx`.
    fn repair_call(
        &self,
        tool_name: &str,
        parameters_schema: &serde_json::Value,
        call: &mut ToolCall,
    ) {
        call.arguments = repair_tool_args(tool_name, &call.arguments);
        call.arguments = repair_stringified_structured_fields(&call.arguments, parameters_schema);
        call.arguments = repair_and_route_shell_args(tool_name, &call.arguments);
        if is_edit_tool_name(tool_name) {
            call.arguments = normalize_edit_file_args(&call.arguments);
        }
    }
}

/// Process-wide counter of consecutive unrepairable-arguments rejections per
/// tool name (absorption 3). Lets the deny diagnostic tell a stuck model how
/// many times it has re-emitted the same bad arguments, so it changes approach
/// instead of blindly retrying — the repair chain's own micro loop guard.
static REPAIR_FAIL_COUNTS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, u32>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// Build a compact field-level schema description for diagnostic feedback:
/// `field: type` per property, capped to avoid flooding the model.
/// grok-inspired: when repair fails, the model gets the EXPECTED shape instead
/// of a generic parse error, so it can fix the call in one round.
fn describe_schema(schema: &serde_json::Value) -> String {
    let Some(props) = schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
    else {
        return "(no properties in schema)".to_string();
    };
    let mut descs: Vec<String> = Vec::new();
    for (name, ps) in props {
        let mut types = std::collections::BTreeSet::new();
        collect_schema_types(ps, &mut types, 0);
        let t = if types.is_empty() {
            "any".to_string()
        } else {
            types.into_iter().collect::<Vec<_>>().join("|")
        };
        descs.push(format!("{name}: {t}"));
        if descs.len() >= 20 {
            descs.push("…".to_string());
            break;
        }
    }
    descs.join(", ")
}

#[async_trait]
impl ToolMiddleware for RepairToolArgsMiddleware {
    /// Repair arguments before execution; never blocks (non-repairable input is
    /// passed through untouched, letting the tool report the real parse error).
    async fn before(
        &self,
        call: &mut ToolCall,
        tool: &Arc<dyn Tool>,
        _rt: &RequestCtx,
    ) -> BeforeOutcome {
        // Use the RESOLVED tool's canonical name, not the raw `call.name`, so the
        // edit_file extractor selection survives any future alias / case-insensitive
        // tool resolution in the kernel — matching v1, which repaired with the
        // corrected name.
        let original_args = call.arguments.clone();
        self.repair_call(tool.name(), &tool.parameters_schema(), call);
        if call.arguments != original_args {
            crate::call_signals::mark_repaired(&call.id);
        }
        // grok-inspired STRUCTURED DIAGNOSTIC: when every repair layer fails and
        // the arguments are still not valid JSON, deny with a field-level schema
        // description instead of silently passing garbage through. The model sees
        // exactly which fields and types are expected and can fix in one round —
        // equivalent to grok's `invalid_arguments` structured error, but fired
        // BEFORE the tool runs (saves the tool round-trip + the model's blind
        // retry). Valid JSON always proceeds (repair may still have fixed it).
        if serde_json::from_str::<serde_json::Value>(&call.arguments).is_err() {
            // Loop-guard counter (absorption 3): count consecutive repair
            // failures PER TOOL so a model stuck re-emitting the same bad
            // arguments sees the count climb and gets an explicit
            // "change approach" nudge — the repair chain's own micro loop
            // guard, complementing the kernel's round-signature fuse.
            let n = *REPAIR_FAIL_COUNTS
                .lock()
                .unwrap()
                .entry(tool.name().to_string())
                .and_modify(|c| *c += 1)
                .or_insert(1u32);
            let steer = if n >= 3 {
                format!(
                    " This call has been rejected {n} times in a row — STOP re-emitting the same arguments and change your approach (different field values, or ask the user)."
                )
            } else if n >= 2 {
                " Same arguments rejected twice — double-check the field names and types before retrying.".to_string()
            } else {
                String::new()
            };
            return BeforeOutcome::deny(format!(
                "Invalid arguments for {}: the JSON could not be repaired by the local repair chain. Expected fields: {}{}",
                tool.name(),
                describe_schema(&tool.parameters_schema()),
                steer
            ));
        }
        BeforeOutcome::Proceed
    }
}

#[cfg(test)]
mod middleware_tests {
    use super::*;
    use serde_json::json;

    fn schema() -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "todos": { "type": "array" },
                "metadata": { "type": "object" },
                "content": { "type": "string" },
                "ambiguous": { "type": ["string", "array"] }
            }
        })
    }

    fn call(name: &str, args: &str) -> ToolCall {
        ToolCall {
            id: "c1".into(),
            name: name.into(),
            arguments: args.into(),
        }
    }

    #[test]
    fn repairs_trailing_comma_in_write_file_args() {
        // Common weak-model output: a trailing comma in write_file args, which
        // the kernel's `from_str` rejects outright.
        let mw = RepairToolArgsMiddleware;
        let mut c = call("write", r#"{"file_path":"game.html","content":"<html>",}"#);
        mw.repair_call("write", &schema(), &mut c);
        let v: serde_json::Value = serde_json::from_str(&c.arguments)
            .expect("arguments should be valid JSON after repair");
        assert_eq!(v["file_path"], "game.html");
    }

    #[test]
    fn passes_valid_json_through_unchanged() {
        let mw = RepairToolArgsMiddleware;
        let valid = r#"{"file_path":"a.html","content":"x"}"#;
        let mut c = call("write", valid);
        mw.repair_call("write", &schema(), &mut c);
        assert_eq!(c.arguments, valid, "valid JSON must not be altered");
    }

    #[test]
    fn decodes_one_stringified_array_layer_when_schema_requires_array() {
        let mw = RepairToolArgsMiddleware;
        let mut c = call(
            "todowrite",
            r#"{"todos":"[{\"content\":\"build\",\"status\":\"in_progress\"}]"}"#,
        );
        mw.repair_call("todowrite", &schema(), &mut c);
        let value: serde_json::Value = serde_json::from_str(&c.arguments).unwrap();
        assert!(
            value["todos"].is_array(),
            "todos should be decoded: {}",
            c.arguments
        );
        assert_eq!(value["todos"][0]["content"], "build");
    }

    #[test]
    fn wraps_plain_string_as_one_element_array_when_items_are_strings() {
        let paths_schema = json!({
            "type": "object",
            "properties": {
                "paths": { "type": "array", "items": { "type": "string" } }
            }
        });
        let mw = RepairToolArgsMiddleware;
        let mut c = call("custom_search", r#"{"paths":"src/main.rs"}"#);
        mw.repair_call("custom_search", &paths_schema, &mut c);
        let value: serde_json::Value = serde_json::from_str(&c.arguments).unwrap();
        assert_eq!(
            value["paths"],
            json!(["src/main.rs"]),
            "bare path string must become a 1-element array: {}",
            c.arguments
        );
    }

    #[test]
    fn decodes_stringified_array_with_raw_newlines_via_repair_json() {
        let mw = RepairToolArgsMiddleware;
        let inner = "[{ \"content\": \"line1\nline2\", \"status\": \"pending\" }]";
        let args = serde_json::json!({ "todos": inner }).to_string();
        let mut c = call("todowrite", &args);
        mw.repair_call("todowrite", &schema(), &mut c);
        let value: serde_json::Value = serde_json::from_str(&c.arguments).unwrap();
        assert!(
            value["todos"].is_array(),
            "inner newlines must be repaired then decoded: {}",
            c.arguments
        );
        assert_eq!(value["todos"][0]["content"], "line1\nline2");
    }

    #[test]
    fn decodes_one_stringified_object_layer_when_schema_requires_object() {
        let mw = RepairToolArgsMiddleware;
        let mut c = call("tool", r#"{"metadata":"{\"attempt\":1}"}"#);
        mw.repair_call("tool", &schema(), &mut c);
        let value: serde_json::Value = serde_json::from_str(&c.arguments).unwrap();
        assert_eq!(value["metadata"]["attempt"], 1);
    }

    #[test]
    fn preserves_strings_malformed_json_and_ambiguous_unions() {
        let mw = RepairToolArgsMiddleware;
        let input = r#"{"content":"[1,2]","todos":"not json","ambiguous":"[1,2]"}"#;
        let mut c = call("tool", input);
        mw.repair_call("tool", &schema(), &mut c);
        assert_eq!(c.arguments, input);
    }

    #[test]
    fn coerces_string_values_to_schema_scalar_types() {
        // grok-inspired TYPE-layer repair: JSON-legal but type-wrong values
        // get coerced to the schema's expected scalar type.
        let num_schema = json!({
            "type": "object",
            "properties": {
                "quantity": { "type": "integer" },
                "price": { "type": "number" },
                "retry": { "type": "boolean" },
                "label": { "type": "string" },
                "amb": { "type": ["string", "number"] }
            }
        });
        let mw = RepairToolArgsMiddleware;
        let mut c = call(
            "tool",
            r#"{"quantity":"3","price":"1.5","retry":"true","label":"ok","amb":"7"}"#,
        );
        mw.repair_call("tool", &num_schema, &mut c);
        let v: serde_json::Value = serde_json::from_str(&c.arguments).unwrap();
        assert_eq!(v["quantity"], 3, "string→integer: {}", c.arguments);
        assert_eq!(v["price"], 1.5, "string→number: {}", c.arguments);
        assert_eq!(v["retry"], true, "string→boolean: {}", c.arguments);
        // String-only field and string-permitting union stay untouched.
        assert_eq!(v["label"], "ok");
        assert_eq!(v["amb"], "7");
        // Non-coercible string is left as-is.
        let mut c2 = call("tool", r#"{"quantity":"abc","retry":"maybe"}"#);
        mw.repair_call("tool", &num_schema, &mut c2);
        let v2: serde_json::Value = serde_json::from_str(&c2.arguments).unwrap();
        assert_eq!(v2["quantity"], "abc");
        assert_eq!(v2["retry"], "maybe");
    }

    #[test]
    fn does_not_recursively_decode_nested_or_double_stringified_values() {
        let mw = RepairToolArgsMiddleware;
        let mut nested = call("tool", r#"{"metadata":"{\"items\":\"[1,2]\"}"}"#);
        mw.repair_call("tool", &schema(), &mut nested);
        let value: serde_json::Value = serde_json::from_str(&nested.arguments).unwrap();
        assert_eq!(value["metadata"]["items"], "[1,2]");

        let double = r#"{"todos":"\"[1,2]\""}"#;
        let mut doubled = call("tool", double);
        mw.repair_call("tool", &schema(), &mut doubled);
        assert_eq!(doubled.arguments, double);
    }

    #[test]
    fn structured_diagnostic_denies_unrepairable_arguments() {
        // grok-inspired absorption: when every repair layer fails and the
        // arguments are still not valid JSON, `before` denies with a
        // field-level schema description instead of silently passing garbage
        // through (so the model sees exactly what's expected).
        //
        // Exercise the async `before` path via the tokio test runtime.
        #[derive(Clone)]
        struct SchemaTool;
        #[async_trait]
        impl Tool for SchemaTool {
            fn name(&self) -> &str {
                "tool"
            }
            fn description(&self) -> &str {
                "dummy"
            }
            fn parameters_schema(&self) -> serde_json::Value {
                schema()
            }
            async fn execute(
                &self,
                _args: &str,
                _ctx: &jeikcode_kernel::tool::ToolContext,
            ) -> ToolResult {
                ToolResult {
                    call_id: String::new(),
                    content: String::new(),
                    is_error: false,
                    images: vec![],
                    exit_status: None,
                    background_meta: None,
                }
            }
        }

        let mw = RepairToolArgsMiddleware;
        // Truly unrepairable input: no key-value pairs, no JSON structure —
        // every repair layer must fail, so `before` denies with diagnostics.
        let mut c = call("tool", "garbage###not json");
        let tool: Arc<dyn Tool> = Arc::new(SchemaTool);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = RequestCtx::new(tx, None);
        let outcome = futures::executor::block_on(mw.before(&mut c, &tool, &rt));
        match outcome {
            jeikcode_kernel::middleware::BeforeOutcome::Deny { reason } => {
                assert!(
                    reason.contains("Expected fields"),
                    "diagnostic must list schema: {reason}"
                );
                assert!(
                    reason.contains("todos: array"),
                    "must name the field + type: {reason}"
                );
            }
            other => panic!("unrepairable args must be denied, got: {other:?}"),
        }
    }

    #[test]
    fn repair_fail_counter_escalates_the_steer_nudge() {
        // Absorption 3: consecutive unrepairable rejections per tool climb a
        // counter; the third denial tells the model to STOP re-emitting.
        #[derive(Clone)]
        struct SchemaTool;
        #[async_trait]
        impl Tool for SchemaTool {
            fn name(&self) -> &str {
                "loop_tool"
            }
            fn description(&self) -> &str {
                "dummy"
            }
            fn parameters_schema(&self) -> serde_json::Value {
                schema()
            }
            async fn execute(
                &self,
                _args: &str,
                _ctx: &jeikcode_kernel::tool::ToolContext,
            ) -> ToolResult {
                ToolResult {
                    call_id: String::new(),
                    content: String::new(),
                    is_error: false,
                    images: vec![],
                    exit_status: None,
                    background_meta: None,
                }
            }
        }

        let mw = RepairToolArgsMiddleware;
        let tool: Arc<dyn Tool> = Arc::new(SchemaTool);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = RequestCtx::new(tx, None);
        // Reset the per-tool counter for a deterministic test.
        REPAIR_FAIL_COUNTS.lock().unwrap().remove("loop_tool");

        let mut first_reason = String::new();
        for i in 1..=3 {
            let mut c = call("loop_tool", "garbage###not json");
            let outcome = futures::executor::block_on(mw.before(&mut c, &tool, &rt));
            match outcome {
                jeikcode_kernel::middleware::BeforeOutcome::Deny { reason } => {
                    first_reason = reason.clone();
                    if i < 3 {
                        assert!(
                            !reason.contains("STOP re-emitting"),
                            "steer nudge must only appear from the 3rd rejection (round {i}): {reason}"
                        );
                    }
                }
                other => panic!("unrepairable args must be denied, got: {other:?}"),
            }
        }
        assert!(
            first_reason.contains("rejected 3 times in a row")
                && first_reason.contains("STOP re-emitting"),
            "3rd denial must carry the stop nudge: {first_reason}"
        );
    }

    #[test]
    fn schema_repair_preserves_the_middleware_size_bound() {
        let mw = RepairToolArgsMiddleware;
        let oversized = format!(
            r#"{{"metadata":"{{\"data\":\"{}\"}}"}}"#,
            "x".repeat(MAX_REPAIR_BYTES)
        );
        let mut c = call("tool", &oversized);
        mw.repair_call("tool", &schema(), &mut c);
        assert_eq!(c.arguments, oversized);
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::*;

    // --- #1: the two former O(N^2) repair_json passes are now single-pass O(N).
    //     These inputs froze the host (seconds-to-minutes) on the old code; assert
    //     the output is still correct (the test would never finish if it hung). ---

    #[test]
    fn trailing_comma_run_collapses_correctly() {
        // `{"k":[,,,...]}` (a botched list) used to remove one comma per pass → O(N^2).
        let input = format!("{{\"k\":[{}]}}", ",".repeat(50_000));
        let out = repair_tool_args("write", &input);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON after repair");
        assert!(
            v["k"].as_array().map(|a| a.is_empty()).unwrap_or(false),
            "comma run must collapse to []: {out}"
        );
    }

    #[test]
    fn missing_comma_run_inserts_correctly() {
        // `{"k0":"v" "k1":"v" ...}` used to replay N× O(N) Vec::insert → O(N^2).
        let n = 20_000;
        let mut s = String::from("{");
        for i in 0..n {
            if i > 0 {
                s.push(' ');
            }
            s.push_str(&format!("\"k{i}\":\"v\""));
        }
        s.push('}');
        let out = repair_tool_args("write", &s);
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON after repair");
        assert_eq!(v["k0"], "v");
        assert_eq!(v[format!("k{}", n - 1)], "v");
    }

    #[test]
    fn oversized_input_is_returned_unchanged() {
        // Past the MAX_REPAIR_BYTES ceiling, repair is skipped and the original is
        // returned verbatim (the tool surfaces its own parse error).
        let big = format!("{{\"content\":\"{}\",}}", "x".repeat(600_000));
        assert_eq!(repair_tool_args("write", &big), big);
    }

    // --- #3: edit_file extractor selection is case-insensitive (canonical name). ---

    #[test]
    fn edit_file_extractor_is_case_insensitive() {
        // old_string carries an UNESCAPED double-quote — only the edit_file
        // specialized extractor recovers this; repair_json cannot. A model that
        // emits the name as `Edit_File` must route identically to `edit_file`.
        let input = r#"{"file_path": "a.py", "old_string": "say "hi" now", "new_string": "x"}"#;
        let lower = repair_tool_args("edit_file", input);
        let mixed = repair_tool_args("Edit_File", input);
        assert_eq!(
            lower, mixed,
            "tool-name casing must not change repair routing"
        );
        let v: serde_json::Value = serde_json::from_str(&mixed).expect("recovered to valid JSON");
        assert_eq!(v["file_path"], "a.py");
    }

    #[test]
    fn is_edit_tool_name_recognizes_canonical_and_aliases() {
        for valid in [
            "edit",
            "Edit",
            "EDIT",
            "edit_file",
            "Edit_File",
            "EDIT_FILE",
            "eDiT_FiLe",
        ] {
            assert!(
                is_edit_tool_name(valid),
                "is_edit_tool_name must recognize {valid:?}"
            );
        }
        for invalid in [
            "read",
            "write",
            "write_file",
            "bash",
            "editor",
            "editing",
            "",
            "edits",
        ] {
            assert!(
                !is_edit_tool_name(invalid),
                "is_edit_tool_name must reject {invalid:?}"
            );
        }
    }

    #[test]
    fn edit_canonical_name_routes_to_specialized_extractor() {
        // old_string carries an UNESCAPED double-quote — only the specialized extractor recovers this.
        // Modern tool calling emits the canonical tool name `edit`, which must route identically to `edit_file`.
        let input = r#"{"file_path": "a.py", "old_string": "say "hi" now", "new_string": "x"}"#;
        let canonical = repair_tool_args("edit", input);
        let legacy = repair_tool_args("edit_file", input);
        let mixed = repair_tool_args("Edit", input);
        assert_eq!(
            canonical, legacy,
            "canonical 'edit' must route identically to 'edit_file'"
        );
        assert_eq!(
            canonical, mixed,
            "casing on 'Edit' must route identically to 'edit'"
        );
        let v: serde_json::Value =
            serde_json::from_str(&canonical).expect("canonical edit recovered to valid JSON");
        assert_eq!(v["file_path"], "a.py");
    }

    // --- #2 (key-scoping): valid non-path content with a drive-letter shape is
    //     identity — the Windows-path pass no longer corrupts it. ---

    #[test]
    fn valid_content_with_drive_shape_is_identity() {
        // A valid `content` value containing a drive-label + newline (`C:\n`) must
        // NOT be rewritten — `\n` is the model's intended newline, not a path
        // separator. Pre-key-scoping this doubled it to literal `\\n`, landing
        // broken code on disk.
        let input = r#"{"content":"print('C:\ndone')"}"#;
        assert_eq!(repair_tool_args("write", input), input);
    }

    #[test]
    fn normalize_preserves_truncated_edits_even_with_complete_sibling() {
        // Exact shape from a high-capability model: outer JSON is valid, `edits` is a
        // truncated stringified array, and the real hunk sits in `new_string` as an object.
        let args = serde_json::json!({
            "path": "crates/jeikcode-capabilities/src/tools/mod.rs",
            "edits": r#"[{"old_string":"            \"todowrite\","#,
            "new_string": {
                "old_string": "            \"todowrite\",",
                "new_string": "            \"todo_write\",",
                "replace_all": true
            }
        })
        .to_string();
        let out = normalize_edit_file_args(&args);
        assert_eq!(out, args, "không bỏ phần edits bị cắt để dùng hunk anh em");
    }

    #[test]
    fn normalize_wraps_single_hunk_object_and_numeric_key_map() {
        let single = serde_json::json!({
            "path": "a.rs",
            "edits": {"old_string": "foo", "new_string": "bar"}
        })
        .to_string();
        let v: serde_json::Value =
            serde_json::from_str(&normalize_edit_file_args(&single)).unwrap();
        assert_eq!(v["edits"][0]["old_string"], "foo");

        let numbered = serde_json::json!({
            "path": "a.rs",
            "edits": {
                "0": {"old_string": "a", "new_string": "A"},
                "1": {"old_string": "b", "new_string": "B"}
            }
        })
        .to_string();
        let v: serde_json::Value =
            serde_json::from_str(&normalize_edit_file_args(&numbered)).unwrap();
        assert_eq!(v["path"], "a.rs");
        assert_eq!(v["edits"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn merge_edit_file_args_concatenates_single_hunk_calls() {
        let a = serde_json::json!({
            "path": "a.rs",
            "edits": [{"old_string": "aaa", "new_string": "AAA"}]
        })
        .to_string();
        let b = serde_json::json!({
            "path": "a.rs",
            "edits": [{"old_string": "bbb", "new_string": "BBB"}]
        })
        .to_string();
        let merged = merge_edit_file_args(&[a.as_str(), b.as_str()]).expect("merge");
        let v: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(v["path"], "a.rs");
        assert_eq!(v["edits"].as_array().unwrap().len(), 2);
        assert_eq!(v["edits"][0]["old_string"], "aaa");
        assert_eq!(v["edits"][1]["old_string"], "bbb");
    }

    #[test]
    fn normalize_edit_file_args_preserves_legacy_file_path() {
        let input = r#"{"file_path":"a.rs","edits":[{"old_string":"a","new_string":"b"}]}"#;
        let v: serde_json::Value = serde_json::from_str(&normalize_edit_file_args(input)).unwrap();
        assert_eq!(v["file_path"], "a.rs");
        assert!(v.get("path").is_none());
    }

    #[test]
    fn merge_edit_file_args_aborts_when_one_call_has_no_hunk() {
        let a = serde_json::json!({
            "path": "a.rs",
            "edits": [{"old_string": "aaa", "new_string": "AAA"}]
        })
        .to_string();
        let bad = r#"{"path":"a.rs","edits":"[{\"old_string\":\"cut"}"#;
        assert!(merge_edit_file_args(&[a.as_str(), bad]).is_none());
    }

    #[test]
    fn normalize_edit_file_args_preserves_canonical_input_byte_for_byte() {
        let canonical = r#"{"path":"a.rs","edits":[{"old_string":"foo","new_string":"bar"}]}"#;
        assert_eq!(normalize_edit_file_args(canonical), canonical);
    }

    #[test]
    fn normalize_edit_file_args_preserves_duplicate_hunks_in_canonical_edits() {
        let canonical = r#"{"path":"a.rs","edits":[{"old_string":"dup","new_string":"x"},{"old_string":"dup","new_string":"x"},{"old_string":"dup","new_string":"x"}]}"#;
        assert_eq!(normalize_edit_file_args(canonical), canonical);
    }

    #[test]
    fn normalize_edit_file_args_preserves_duplicate_hunks_when_coercing_aliases() {
        let input = r#"{"path":"a.rs","edits":[{"old_str":"dup","new_str":"x"},{"old_str":"dup","new_str":"x"}]}"#;
        let out: serde_json::Value =
            serde_json::from_str(&normalize_edit_file_args(input)).unwrap();
        let edits = out["edits"].as_array().unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0]["old_string"], "dup");
        assert_eq!(edits[1]["old_string"], "dup");
    }

    #[test]
    fn normalize_edit_file_args_still_dedups_top_level_echo_of_edits_hunk() {
        let input = r#"{"path":"a.rs","old_string":"dup","new_string":"x","edits":[{"old_string":"dup","new_string":"x"}]}"#;
        let out: serde_json::Value =
            serde_json::from_str(&normalize_edit_file_args(input)).unwrap();
        let edits = out["edits"].as_array().unwrap();
        assert_eq!(edits.len(), 1);
    }

    #[test]
    fn repair_tool_args_does_not_fabricate_empty_object_from_bare_brace() {
        assert_eq!(repair_json("{"), "{");
        assert_eq!(repair_json("  [  "), "  [  ");
        assert_eq!(repair_tool_args("read", "{"), "{");
        assert_eq!(repair_tool_args("read", "{}"), "{}");
    }
}
