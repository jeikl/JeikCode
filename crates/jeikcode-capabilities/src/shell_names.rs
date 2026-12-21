// Shared shell tool names and aliases, independent of the tools feature.
/// Canonical name advertised to the model. `bash` remains an alias so old
/// transcripts and models trained to call `bash` still resolve.
pub const SHELL_TOOL_NAME: &str = "run_command";
pub const SHELL_TOOL_ALIASES: &[&str] = &["bash"];

pub fn is_shell_tool_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(SHELL_TOOL_NAME)
        || SHELL_TOOL_ALIASES
            .iter()
            .any(|alias| name.eq_ignore_ascii_case(alias))
}

// --- Shell command argument key + extractor -------------------------------
// Single source of truth for "where is the command in a shell call's args".
// Argument repair normalizes every alias to `command`; the workspace gate and
// the turn execution policy read through `extract_shell_command`, so the alias
// set is defined in exactly ONE place and can never drift between consumers.

/// Canonical command-argument key (matches the shell tool's JSON schema).
pub const SHELL_COMMAND_KEY: &str = "command";
/// Accepted aliases for the command key, in priority order. Kept here (not in
/// each consumer) so adding an alias updates repair + every gate at once.
pub const SHELL_COMMAND_ALIASES: &[&str] = &["cmd", "commandline"];
/// Canonical summary-argument key (optional display annotation).
pub const SHELL_SUMMARY_KEY: &str = "summary";
/// Accepted aliases for the summary key (including the common typo
/// `decripiton` used by weaker models); kept out of the advertised schema.
pub const SHELL_SUMMARY_ALIASES: &[&str] = &["decripiton", "description"];
/// Canonical working-directory argument key + accepted aliases.
pub const SHELL_CWD_KEY: &str = "cwd";
pub const SHELL_CWD_ALIASES: &[&str] = &["workdir", "working_dir", "workingdirectory"];

/// Find a string value under a JSON object key matching `lowercase` exactly or
/// case-insensitively (e.g. `CommandLine` / `commandline` / `Command`).
fn json_string_alias(value: &serde_json::Value, candidates: &[&str]) -> Option<String> {
    let object = value.as_object()?;
    for candidate in candidates {
        if let Some(text) = object.get(*candidate).and_then(serde_json::Value::as_str) {
            if !text.is_empty() {
                return Some(text.to_owned());
            }
        }
        if let Some((_, entry)) = object
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(candidate))
        {
            if let Some(text) = entry.as_str() {
                if !text.is_empty() {
                    return Some(text.to_owned());
                }
            }
        }
    }
    None
}

/// Extract the shell command string from parsed args, honoring the canonical
/// key, every alias, and case variants (`Command`, `CommandLine`, ...).
pub fn extract_shell_command_value(value: &serde_json::Value) -> Option<String> {
    let mut candidates: Vec<&str> = Vec::with_capacity(1 + SHELL_COMMAND_ALIASES.len());
    candidates.push(SHELL_COMMAND_KEY);
    candidates.extend(SHELL_COMMAND_ALIASES.iter().copied());
    json_string_alias(value, &candidates)
}

/// Extract the optional shell summary/description annotation from parsed args,
/// honoring `summary` plus its compatibility aliases (`decripiton`, ...).
pub fn extract_shell_summary_value(value: &serde_json::Value) -> Option<String> {
    let mut candidates: Vec<&str> = Vec::with_capacity(1 + SHELL_SUMMARY_ALIASES.len());
    candidates.push(SHELL_SUMMARY_KEY);
    candidates.extend(SHELL_SUMMARY_ALIASES.iter().copied());
    json_string_alias(value, &candidates)
}

/// Extract the optional shell working-directory argument from parsed args.
pub fn extract_shell_cwd_value(value: &serde_json::Value) -> Option<String> {
    let mut candidates: Vec<&str> = Vec::with_capacity(1 + SHELL_CWD_ALIASES.len());
    candidates.push(SHELL_CWD_KEY);
    candidates.extend(SHELL_CWD_ALIASES.iter().copied());
    json_string_alias(value, &candidates)
}

/// Collapse one logical field's canonical key and compatibility aliases into a
/// single canonical key. Some models emit BOTH the canonical key and an alias
/// (e.g. `{"CommandLine":"true","command":"..."}`); because the tool's serde
/// struct aliases both names to one field, leaving both makes serde reject the
/// call as a duplicate field. Canonical wins when present; otherwise the first
/// string-valued alias is promoted.
pub(crate) fn collapse_alias_field_keys(
    object: &mut serde_json::Map<String, serde_json::Value>,
    canonical: &str,
    aliases: &[&str],
) -> bool {
    let candidates: Vec<&str> = std::iter::once(canonical)
        .chain(aliases.iter().copied())
        .collect();
    let keys: Vec<String> = object.keys().cloned().collect();
    let alias_keys: Vec<String> = keys
        .iter()
        .filter(|key| {
            key.as_str() != canonical
                && candidates
                    .iter()
                    .any(|candidate| key.eq_ignore_ascii_case(candidate))
        })
        .cloned()
        .collect();

    // 非空 canonical 字符串优先；删除所有别名，避免 serde alias 重复字段。
    let canonical_is_usable = object
        .get(canonical)
        .and_then(serde_json::Value::as_str)
        .is_some_and(|text| !text.is_empty());
    if canonical_is_usable {
        let mut changed = false;
        for key in alias_keys {
            object.remove(&key);
            changed = true;
        }
        return changed;
    }

    // canonical 缺失或为空时，按优先级提升首个非空字符串别名。
    for candidate in &candidates {
        let chosen = keys
            .iter()
            .find(|key| {
                key.as_str() != canonical
                    && key.eq_ignore_ascii_case(candidate)
                    && object
                        .get(key.as_str())
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|text| !text.is_empty())
            })
            .cloned();
        if let Some(chosen) = chosen {
            let value = object.remove(&chosen);
            for key in alias_keys {
                if key != chosen {
                    object.remove(&key);
                }
            }
            if let Some(value) = value {
                object.insert(canonical.to_string(), value);
            }
            return true;
        }
    }

    // 没有可用别名值时，只要 canonical 存在就清掉冲突别名，仍保留原本的类型错误或空值提示。
    if object.contains_key(canonical) {
        let mut changed = false;
        for key in alias_keys {
            object.remove(&key);
            changed = true;
        }
        return changed;
    }
    false
}

/// Extract the shell command string from a tool call's raw args, honoring the
/// canonical key plus every [`SHELL_COMMAND_ALIASES`] entry. Returns `None` only
/// on a JSON parse failure or when no key holds a string value.
pub fn extract_shell_command(args: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(args).ok()?;
    extract_shell_command_value(&value)
}

#[cfg(test)]
mod tests {
    use super::extract_shell_command;

    #[test]
    fn extracts_canonical_key_and_alias() {
        assert_eq!(
            extract_shell_command(r#"{"command":"cargo test"}"#).as_deref(),
            Some("cargo test")
        );
        assert_eq!(
            extract_shell_command(r#"{"cmd":"cargo test"}"#).as_deref(),
            Some("cargo test")
        );
        for raw in [
            r#"{"CommandLine":"cargo check"}"#,
            r#"{"commandline":"cargo check"}"#,
            r#"{"Command":"cargo check"}"#,
        ] {
            assert_eq!(extract_shell_command(raw).as_deref(), Some("cargo check"));
        }
        // The canonical key wins when both are present.
        assert_eq!(
            extract_shell_command(r#"{"command":"a","cmd":"b"}"#).as_deref(),
            Some("a")
        );
    }

    #[test]
    fn extracts_summary_and_typo_aliases() {
        let summary = |raw: &str| {
            let value: serde_json::Value = serde_json::from_str(raw).unwrap();
            super::extract_shell_summary_value(&value)
        };
        assert_eq!(
            summary(r#"{"summary":"看工作区"}"#).as_deref(),
            Some("看工作区")
        );
        assert_eq!(
            summary(r#"{"decripiton":"看工作区"}"#).as_deref(),
            Some("看工作区")
        );
        assert_eq!(
            summary(r#"{"description":"看工作区"}"#).as_deref(),
            Some("看工作区")
        );
        assert_eq!(
            summary(r#"{"summary":"a","decripiton":"b"}"#).as_deref(),
            Some("a")
        );
    }

    #[test]
    fn returns_none_without_a_string_command() {
        assert_eq!(extract_shell_command(r#"{"cwd":"/tmp"}"#), None);
        assert_eq!(extract_shell_command("not json"), None);
        assert_eq!(extract_shell_command(r#"{"cmd":123}"#), None);
    }

    #[test]
    fn collapses_duplicate_alias_keys_into_canonical_field() {
        let mut value = serde_json::json!({
            "CommandLine": "true",
            "command": "cargo check",
            "cmd": "ignored",
            "cwd": "E:/code/jeikcode",
            "workingDirectory": "ignored"
        });
        let object = value.as_object_mut().unwrap();
        assert!(super::collapse_alias_field_keys(
            object,
            super::SHELL_COMMAND_KEY,
            super::SHELL_COMMAND_ALIASES
        ));
        assert!(super::collapse_alias_field_keys(
            object,
            super::SHELL_CWD_KEY,
            super::SHELL_CWD_ALIASES
        ));
        assert_eq!(value["command"], "cargo check");
        assert_eq!(value["cwd"], "E:/code/jeikcode");
        assert!(value.get("CommandLine").is_none());
        assert!(value.get("cmd").is_none());
        assert!(value.get("workingDirectory").is_none());
        assert_eq!(value.as_object().unwrap().len(), 2);
    }

    #[test]
    fn promotes_alias_when_canonical_field_is_absent() {
        let mut value = serde_json::json!({
            "CommandLine": "cargo check",
            "workdir": "E:/code/jeikcode"
        });
        let object = value.as_object_mut().unwrap();
        assert!(super::collapse_alias_field_keys(
            object,
            super::SHELL_COMMAND_KEY,
            super::SHELL_COMMAND_ALIASES
        ));
        assert!(super::collapse_alias_field_keys(
            object,
            super::SHELL_CWD_KEY,
            super::SHELL_CWD_ALIASES
        ));
        assert_eq!(value["command"], "cargo check");
        assert_eq!(value["cwd"], "E:/code/jeikcode");
        assert!(value.get("CommandLine").is_none());
        assert!(value.get("workdir").is_none());

        // canonical 存在但为空字符串时，也要提升别名里的真实命令。
        let mut empty_canonical = serde_json::json!({
            "command": "",
            "commandLine": "cargo test",
            "cwd": "",
            "workdir": "E:/code/jeikcode"
        });
        let object = empty_canonical.as_object_mut().unwrap();
        assert!(super::collapse_alias_field_keys(
            object,
            super::SHELL_COMMAND_KEY,
            super::SHELL_COMMAND_ALIASES
        ));
        assert!(super::collapse_alias_field_keys(
            object,
            super::SHELL_CWD_KEY,
            super::SHELL_CWD_ALIASES
        ));
        assert_eq!(empty_canonical["command"], "cargo test");
        assert_eq!(empty_canonical["cwd"], "E:/code/jeikcode");
        assert!(empty_canonical.get("commandLine").is_none());
        assert!(empty_canonical.get("workdir").is_none());
    }
}
