//! Stdio MCP (Model Context Protocol) server exposing JeikCode's native
//! semantic code graph (`code_explore`, `codegraph_init`).
//!
//! Wired up by `jeikcode mcp serve [--dir <DIR>]`. Allows external MCP-capable
//! coding agents (e.g. Antigravity, Claude Code, Cursor, Codex) to query and
//! incrementally refresh the exact same `.jeikcode/codegraph/index.v1.db`
//! SQLite index that JeikCode uses natively.
//!
//! Stdout is strictly reserved for JSON-RPC 2.0 frames; all diagnostics must
//! stay off stdout.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use jeikcode_capabilities::codeintel::{
    init_workspace_index, prewarm_code_index, shared_code_index, CodeExploreTool, DISK_CACHE_REL_DB,
};
use jeikcode_capabilities::pathnorm;
use jeikcode_kernel::tool::{ProgressSink, Tool, ToolContext};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";
const SERVER_NAME: &str = "jeikcode-codegraph";

/// Wire framing detected on incoming requests so we reply in the exact
/// framing expected by the connected MCP client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    /// Standard MCP stdio transport: one JSON object per line (NDJSON).
    Ndjson,
    /// Legacy LSP-style `Content-Length: N\r\n\r\n<body>` framing.
    ContentLength,
}

/// Run the stdio MCP server loop on stdin/stdout until EOF.
pub async fn run_stdio_server(default_workspace: PathBuf) -> io::Result<()> {
    prewarm_code_index(&default_workspace);

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();

    serve_streams(&mut reader, &mut writer, default_workspace).await
}

/// Core JSON-RPC 2.0 server loop over arbitrary `BufRead`/`Write` streams.
/// Exposed for deterministic in-memory unit tests.
pub async fn serve_streams<R, W>(
    reader: &mut R,
    writer: &mut W,
    default_workspace: PathBuf,
) -> io::Result<()>
where
    R: BufRead + Read,
    W: Write,
{
    let explore_tool = CodeExploreTool::new(shared_code_index());

    loop {
        let (request, framing) = match read_frame(reader) {
            Ok(frame) => frame,
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(err) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32700,
                        "message": format!("Parse error: {err}")
                    }
                });
                write_frame(writer, &err_resp, Framing::Ndjson)?;
                continue;
            }
        };

        let Some(response) =
            handle_jsonrpc_message(&request, &explore_tool, &default_workspace).await
        else {
            continue;
        };

        write_frame(writer, &response, framing)?;
    }
}

async fn handle_jsonrpc_message(
    request: &Value,
    explore_tool: &CodeExploreTool,
    default_workspace: &Path,
) -> Option<Value> {
    let method = request.get("method").and_then(Value::as_str);
    let id = request.get("id").cloned();

    let Some(method) = method else {
        // Ignore responses or malformed frames without a method unless an id was supplied.
        return id.map(|id| jsonrpc_error(id, -32600, "Invalid Request: missing `method`"));
    };

    // Notifications (no `id`) never receive a JSON-RPC response.
    let id = id?;

    match method {
        "initialize" => {
            let client_version = request
                .get("params")
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);

            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": client_version,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": SERVER_NAME,
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }))
        }
        "ping" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        })),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": mcp_tool_definitions(explore_tool)
            }
        })),
        "tools/call" => Some(handle_tools_call(id, request, explore_tool, default_workspace).await),
        _ => Some(jsonrpc_error(
            id,
            -32601,
            &format!("Method not found: {method}"),
        )),
    }
}

fn mcp_tool_definitions(explore_tool: &CodeExploreTool) -> Value {
    let mut explore_schema = explore_tool.parameters_schema();
    if let Some(props) = explore_schema
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    {
        props.insert(
            "workspace_root".to_string(),
            json!({
                "type": "string",
                "description": "Optional absolute path to the project root containing `.jeikcode/codegraph`. Omit when the server was started in the project root or when `path` is already an absolute path inside the project."
            }),
        );
    }

    let explore_description = format!(
        "{} Uses JeikCode's shared `.jeikcode/codegraph/index.v1.db` index. Pass `workspace_root` when querying a project other than the server's default directory.",
        explore_tool.description()
    );

    json!([
        {
            "name": explore_tool.name(),
            "description": explore_description,
            "inputSchema": explore_schema,
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        },
        {
            "name": "codegraph_init",
            "description": "Build or incrementally refresh the JeikCode semantic code graph index (`.jeikcode/codegraph/index.v1.db`) for a workspace directory so `code_explore` queries are fast and up to date.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_root": {
                        "type": "string",
                        "description": "Optional path to the workspace root directory to index (defaults to the server's working directory)."
                    },
                    "force": {
                        "type": "boolean",
                        "default": false,
                        "description": "Force a full re-parse instead of an incremental update."
                    }
                }
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }
    ])
}

async fn handle_tools_call(
    id: Value,
    request: &Value,
    explore_tool: &CodeExploreTool,
    default_workspace: &Path,
) -> Value {
    let Some(params) = request.get("params").and_then(Value::as_object) else {
        return jsonrpc_error(id, -32602, "Invalid params: expected object");
    };
    let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
        return jsonrpc_error(id, -32602, "Invalid params: missing tool `name`");
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    match tool_name {
        "code_explore" => call_code_explore(id, arguments, explore_tool, default_workspace).await,
        "codegraph_init" => call_codegraph_init(id, arguments, default_workspace).await,
        other => jsonrpc_error(id, -32602, &format!("Unknown tool: {other}")),
    }
}

async fn call_code_explore(
    id: Value,
    arguments: Value,
    explore_tool: &CodeExploreTool,
    default_workspace: &Path,
) -> Value {
    let Some(mut obj) = arguments.as_object().cloned() else {
        return jsonrpc_error(id, -32602, "Invalid `arguments`: expected object");
    };

    let explicit_root = obj
        .remove("workspace_root")
        .and_then(|v| v.as_str().map(str::trim).map(str::to_string))
        .filter(|s| !s.is_empty());

    let raw_path = obj
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or(".");

    let (working_dir, normalized_path) =
        resolve_explore_target(default_workspace, explicit_root.as_deref(), raw_path);

    if !working_dir.is_dir() {
        return mcp_tool_result(
            id,
            format!(
                "Workspace directory does not exist: {}",
                working_dir.display()
            ),
            true,
        );
    }

    obj.insert("path".to_string(), Value::String(normalized_path));
    let args_str = match serde_json::to_string(&obj) {
        Ok(s) => s,
        Err(e) => return mcp_tool_result(id, format!("Failed to serialize arguments: {e}"), true),
    };

    let ctx = ToolContext {
        working_dir,
        cancel: CancellationToken::new(),
        progress: ProgressSink::noop(),
        requester: None,
    };

    let res = explore_tool.execute(&args_str, &ctx).await;
    mcp_tool_result(id, res.content, res.is_error)
}

async fn call_codegraph_init(id: Value, arguments: Value, default_workspace: &Path) -> Value {
    let explicit_root = arguments
        .get("workspace_root")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let force = arguments
        .get("force")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let root = match explicit_root {
        Some(p) => normalize_dir_path(Path::new(p)),
        None => default_workspace.to_path_buf(),
    };

    if !root.is_dir() {
        return mcp_tool_result(
            id,
            format!("Workspace directory does not exist: {}", root.display()),
            true,
        );
    }

    let join =
        tokio::task::spawn_blocking(move || init_workspace_index(&root, force, &|_| {})).await;

    match join {
        Ok(Ok(report)) => {
            let text = format!(
                "Code graph ready.\nRoot: {}\nCache: {}\nFiles: {}\nSymbols: {}\nUnits: reparsed={} removed={} kept={}\nCache hit: {}\nElapsed: {:.2}s",
                pretty_path(&report.root),
                pretty_path(&report.cache_path),
                report.files,
                report.symbols,
                report.reparsed,
                report.removed,
                report.kept,
                report.cache_hit,
                report.elapsed.as_secs_f64(),
            );
            mcp_tool_result(id, text, false)
        }
        Ok(Err(e)) => mcp_tool_result(id, format!("codegraph_init failed: {e}"), true),
        Err(e) => mcp_tool_result(id, format!("codegraph_init worker failed: {e}"), true),
    }
}

/// Resolve `(workspace_root, relative_scope_path)` for `code_explore`.
///
/// Precedence:
/// 1. Explicit `workspace_root` parameter (rewriting an absolute `path` inside it to relative).
/// 2. Absolute `path` parameter: walk up ancestors for `.jeikcode/codegraph/index.v1.db`,
///    then `.git`, falling back to the directory itself.
/// 3. Server's `default_workspace` with `path` unchanged.
fn resolve_explore_target(
    default_workspace: &Path,
    explicit_root: Option<&str>,
    raw_path: &str,
) -> (PathBuf, String) {
    if let Some(root_str) = explicit_root {
        let root = normalize_dir_path(Path::new(root_str));
        let scope = make_scope_relative(&root, raw_path);
        return (root, scope);
    }

    let path_obj = Path::new(raw_path);
    if path_obj.is_absolute() {
        let abs = normalize_dir_path(path_obj);
        let start_dir = if abs.is_file() {
            abs.parent().unwrap_or(&abs)
        } else {
            abs.as_path()
        };

        // Prefer the nearest ancestor that already has a JeikCode codegraph index,
        // then fall back to the nearest git root.
        let detected = find_ancestor(start_dir, |dir| dir.join(DISK_CACHE_REL_DB).is_file())
            .or_else(|| find_ancestor(start_dir, |dir| dir.join(".git").exists()))
            .unwrap_or_else(|| start_dir.to_path_buf());

        let scope = make_scope_relative(&detected, &abs.to_string_lossy());
        return (detected, scope);
    }

    (
        default_workspace.to_path_buf(),
        if raw_path.is_empty() {
            ".".to_string()
        } else {
            raw_path.to_string()
        },
    )
}

fn find_ancestor<F>(start: &Path, predicate: F) -> Option<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if predicate(dir) {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

fn make_scope_relative(root: &Path, raw_path: &str) -> String {
    if raw_path.is_empty() || raw_path == "." {
        return ".".to_string();
    }
    let p = Path::new(raw_path);
    if !p.is_absolute() {
        return raw_path.to_string();
    }
    let abs = normalize_dir_path(p);
    let norm_root = normalize_dir_path(root);
    match abs.strip_prefix(&norm_root) {
        Ok(rel) => {
            let s = rel.to_string_lossy().replace('\\', "/");
            if s.is_empty() {
                ".".to_string()
            } else {
                s
            }
        }
        Err(_) => raw_path.to_string(),
    }
}

fn normalize_dir_path(path: &Path) -> PathBuf {
    pathnorm::canonicalize(path).unwrap_or_else(|_| pathnorm::strip_verbatim_path(path))
}

fn pretty_path(path: &Path) -> String {
    let s = path.display().to_string();
    s.strip_prefix(r"\\?\")
        .or_else(|| s.strip_prefix("//?/"))
        .unwrap_or(&s)
        .to_string()
}

fn mcp_tool_result(id: Value, text: String, is_error: bool) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [
                {
                    "type": "text",
                    "text": text
                }
            ],
            "isError": is_error
        }
    })
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn write_frame<W: Write>(writer: &mut W, payload: &Value, framing: Framing) -> io::Result<()> {
    let body = serde_json::to_string(payload).map_err(io::Error::other)?;
    match framing {
        Framing::Ndjson => {
            writeln!(writer, "{body}")?;
        }
        Framing::ContentLength => {
            write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
        }
    }
    writer.flush()
}

fn read_frame<R: BufRead + Read>(reader: &mut R) -> io::Result<(Value, Framing)> {
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "stdin closed"));
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            let value = serde_json::from_str(trimmed).map_err(io::Error::other)?;
            return Ok((value, Framing::Ndjson));
        }
        if strip_prefix_ci(trimmed, "content-length:").is_some() {
            let value = read_content_length_body(reader, &line)?;
            return Ok((value, Framing::ContentLength));
        }
        return Err(io::Error::other(format!(
            "expected NDJSON or Content-Length header, got: {}",
            trimmed.chars().take(80).collect::<String>()
        )));
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefix_lower: &'static str) -> Option<&'a str> {
    let b = s.as_bytes();
    let p = prefix_lower.as_bytes();
    if b.len() < p.len() || !b[..p.len()].eq_ignore_ascii_case(p) {
        return None;
    }
    Some(&s[p.len()..])
}

fn read_content_length_body<R: BufRead + Read>(reader: &mut R, first: &str) -> io::Result<Value> {
    let mut line = first.to_string();
    let mut content_length: Option<usize> = None;
    loop {
        let trimmed = line.trim_end_matches(['\r', '\n']).trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(rest) = strip_prefix_ci(trimmed, "content-length:") {
            content_length = Some(rest.trim().parse().map_err(io::Error::other)?);
        }
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "EOF while reading Content-Length headers",
            ));
        }
    }
    let len = content_length.ok_or_else(|| io::Error::other("missing Content-Length header"))?;
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn temp_workspace(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "jeikcode-mcp-server-test-{}-{}",
            name,
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn initialize_ping_and_tools_list_roundtrip() {
        let ws = temp_workspace("handshake");
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-05\"}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/list\"}\n"
        );
        let mut reader = Cursor::new(input.as_bytes());
        let mut output = Vec::new();

        serve_streams(&mut reader, &mut output, ws.clone())
            .await
            .unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3, "notifications must not emit responses");

        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-11-05");
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], SERVER_NAME);

        assert_eq!(lines[1]["id"], 2);
        assert_eq!(lines[1]["result"], json!({}));

        assert_eq!(lines[2]["id"], 3);
        let tools = lines[2]["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"code_explore"));
        assert!(names.contains(&"codegraph_init"));
        assert!(tools[0]["inputSchema"]["properties"]["workspace_root"].is_object());

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn codegraph_init_and_code_explore_end_to_end() {
        let ws = temp_workspace("e2e");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(
            ws.join("src/auth.rs"),
            "pub fn verify_session_token(token: &str) -> bool {\n    !token.is_empty()\n}\n",
        )
        .unwrap();

        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "codegraph_init",
                "arguments": {
                    "workspace_root": ws.to_string_lossy(),
                    "force": true
                }
            }
        });
        let explore_req = json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "code_explore",
                "arguments": {
                    "workspace_root": ws.to_string_lossy(),
                    "path": ".",
                    "query": "verify_session_token"
                }
            }
        });
        let input = format!("{init_req}\n{explore_req}\n");
        let mut reader = Cursor::new(input.as_bytes());
        let mut output = Vec::new();

        serve_streams(&mut reader, &mut output, std::env::temp_dir())
            .await
            .unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);

        assert_eq!(lines[0]["result"]["isError"], false);
        let init_text = lines[0]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(init_text.contains("Code graph ready."), "got: {init_text}");
        assert!(ws.join(DISK_CACHE_REL_DB).is_file());

        assert_eq!(lines[1]["result"]["isError"], false);
        let explore_text = lines[1]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            explore_text.contains("verify_session_token"),
            "expected symbol in explore output, got:\n{explore_text}"
        );

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn resolve_explore_target_detects_codegraph_ancestor_from_absolute_path() {
        let ws = temp_workspace("ancestor");
        let db_path = ws.join(DISK_CACHE_REL_DB);
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        std::fs::write(&db_path, b"placeholder").unwrap();
        let sub = ws.join("src").join("nested");
        std::fs::create_dir_all(&sub).unwrap();

        let (root, scope) = resolve_explore_target(Path::new("."), None, &sub.to_string_lossy());
        assert_eq!(root, normalize_dir_path(&ws));
        assert_eq!(scope, "src/nested");

        let _ = std::fs::remove_dir_all(&ws);
    }
}
