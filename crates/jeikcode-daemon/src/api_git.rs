//! Git repository inspection and branch management API for WebUI.
//!
//! Provides endpoints to:
//! - List local and remote branches + detect active branch (`GET /git/branches`)
//! - Query commit history graph with DAG parents and ref badges (`GET /git/graph`)
//! - Switch / checkout branches safely (`POST /git/checkout`)

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::{json_error, normalize_dir_arg, AppState};

#[derive(Clone)]
struct ReposCacheEntry {
    repos: Vec<GitRepoInfo>,
    timestamp: Instant,
}

#[derive(Clone)]
struct GraphCacheEntry {
    head_commit: String,
    fetch_head_commit: Option<String>,
    current_branch: Option<String>,
    branch_param: Option<String>,
    limit: usize,
    response: GitGraphResponse,
}

#[derive(Clone)]
struct RepoMetaCacheEntry {
    repo_root: Option<String>,
    remote_url: Option<String>,
    timestamp: Instant,
}

#[derive(Clone)]
struct CachedBranchesEntry {
    response: GitBranchesResponse,
    timestamp: Instant,
}

#[derive(Clone)]
struct CachedStatusEntry {
    response: GitStatusResponse,
    timestamp: Instant,
}

const GIT_CACHE_MAX_ENTRIES: usize = 16;
const GIT_SHORT_TTL: Duration = Duration::from_millis(2500);

static REPOS_CACHE: OnceLock<Mutex<std::collections::HashMap<PathBuf, ReposCacheEntry>>> =
    OnceLock::new();
static GRAPH_CACHE: OnceLock<Mutex<std::collections::HashMap<PathBuf, GraphCacheEntry>>> =
    OnceLock::new();
static REPO_META_CACHE: OnceLock<Mutex<std::collections::HashMap<PathBuf, RepoMetaCacheEntry>>> =
    OnceLock::new();
static BRANCHES_CACHE: OnceLock<Mutex<std::collections::HashMap<PathBuf, CachedBranchesEntry>>> =
    OnceLock::new();
static STATUS_CACHE: OnceLock<Mutex<std::collections::HashMap<PathBuf, CachedStatusEntry>>> =
    OnceLock::new();

fn get_repos_cache() -> &'static Mutex<std::collections::HashMap<PathBuf, ReposCacheEntry>> {
    REPOS_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn get_graph_cache() -> &'static Mutex<std::collections::HashMap<PathBuf, GraphCacheEntry>> {
    GRAPH_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn get_repo_meta_cache() -> &'static Mutex<std::collections::HashMap<PathBuf, RepoMetaCacheEntry>> {
    REPO_META_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn get_branches_cache() -> &'static Mutex<std::collections::HashMap<PathBuf, CachedBranchesEntry>> {
    BRANCHES_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn get_status_cache() -> &'static Mutex<std::collections::HashMap<PathBuf, CachedStatusEntry>> {
    STATUS_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn evict_if_over_cap<V>(map: &mut std::collections::HashMap<PathBuf, V>, cap: usize) {
    if map.len() >= cap {
        if let Some(k) = map.keys().next().cloned() {
            map.remove(&k);
        }
    }
}

/// Non-blocking summary of daemon Git caches (`repos`, `graph`, `repo_meta`, `branches`, `status`).
pub(crate) fn cache_stats_json() -> serde_json::Value {
    let repos_entries = get_repos_cache().try_lock().ok().map(|g| g.len());
    let (graph_entries, graph_commits_total) = match get_graph_cache().try_lock() {
        Ok(g) => (
            Some(g.len()),
            Some(g.values().map(|v| v.response.commits.len()).sum::<usize>()),
        ),
        Err(_) => (None, None),
    };
    let repo_meta_entries = get_repo_meta_cache().try_lock().ok().map(|g| g.len());
    let branches_entries = get_branches_cache().try_lock().ok().map(|g| g.len());
    let status_entries = get_status_cache().try_lock().ok().map(|g| g.len());
    serde_json::json!({
        "repos_cache_entries": repos_entries,
        "graph_cache_entries": graph_entries,
        "graph_commits_total": graph_commits_total,
        "repo_meta_cache_entries": repo_meta_entries,
        "branches_cache_entries": branches_entries,
        "status_cache_entries": status_entries,
    })
}

pub fn invalidate_git_cache(dir: &Path) {
    if let Ok(mut g) = get_graph_cache().lock() {
        g.remove(dir);
    }
    if let Ok(mut r) = get_repos_cache().lock() {
        r.remove(dir);
    }
    if let Ok(mut m) = get_repo_meta_cache().lock() {
        m.remove(dir);
    }
    if let Ok(mut b) = get_branches_cache().lock() {
        b.remove(dir);
    }
    if let Ok(mut s) = get_status_cache().lock() {
        s.remove(dir);
    }
}

/// Query parameters for Git endpoints.
#[derive(Debug, Deserialize)]
pub struct GitQuery {
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize, Clone)]
pub struct GitRepoInfo {
    pub root: String,
    pub name: String,
    pub relative_path: String,
    pub current_branch: Option<String>,
    pub is_root: bool,
}

#[derive(Debug, Serialize)]
pub struct GitReposResponse {
    pub repos: Vec<GitRepoInfo>,
}

#[derive(Debug, Serialize, Clone)]
pub struct GitBranchesResponse {
    pub is_repo: bool,
    pub repo_root: Option<String>,
    pub remote_url: Option<String>,
    pub current: Option<String>,
    pub local: Vec<String>,
    pub remote: Vec<String>,
}

#[derive(Debug, Serialize, Clone)]
pub struct GitCommitItem {
    pub hash: String,
    pub short_hash: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub timestamp: i64,
    pub message: String,
    pub refs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_files: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_additions: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_deletions: Option<usize>,
}

#[derive(Debug, Serialize, Clone)]
pub struct GitGraphResponse {
    pub is_repo: bool,
    pub current_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_url: Option<String>,
    pub commits: Vec<GitCommitItem>,
}

#[derive(Debug, Deserialize)]
pub struct GitActionReq {
    pub action: String, // "create_branch", "create_tag", "checkout", "cherry_pick", "revert"
    pub target: String,
    pub name: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct GitActionResp {
    pub success: bool,
    pub message: String,
}

/// 将同步 Git 子进程与文件系统探测统一切入 Tokio blocking 线程池，避免饿死 async worker。
async fn run_blocking_git<F>(op: F) -> axum::response::Response
where
    F: FnOnce() -> axum::response::Response + Send + 'static,
{
    tokio::task::spawn_blocking(op).await.unwrap_or_else(|e| {
        json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Git worker task failed: {e}"),
        )
        .into_response()
    })
}

/// POST /git/action
pub async fn git_action(
    State(_state): State<AppState>,
    Json(req): Json<GitActionReq>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let dir = resolve_target_dir(req.cwd.as_deref());
        if !is_git_repo(&dir) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Target directory is not a Git repository",
            )
            .into_response();
        }

        let target = req.target.trim();
        if target.is_empty() || target.starts_with('-') || target.contains(' ') {
            return json_error(StatusCode::BAD_REQUEST, "Invalid target").into_response();
        }

        let output = match req.action.as_str() {
            "checkout" => git_cmd(&dir).args(["checkout", target]).output(),
            "create_branch" => {
                let name = req.name.as_deref().unwrap_or("").trim();
                if name.is_empty() || name.starts_with('-') || name.contains(' ') {
                    return json_error(StatusCode::BAD_REQUEST, "Invalid branch name")
                        .into_response();
                }
                git_cmd(&dir).args(["branch", name, target]).output()
            }
            "create_tag" => {
                let name = req.name.as_deref().unwrap_or("").trim();
                if name.is_empty() || name.starts_with('-') || name.contains(' ') {
                    return json_error(StatusCode::BAD_REQUEST, "Invalid tag name").into_response();
                }
                git_cmd(&dir).args(["tag", name, target]).output()
            }
            "cherry_pick" => git_cmd(&dir).args(["cherry-pick", target]).output(),
            "revert" => git_cmd(&dir).args(["revert", "--no-edit", target]).output(),
            "delete_branch" => {
                let head_out = git_cmd(&dir)
                    .args(["rev-parse", "--abbrev-ref", "HEAD"])
                    .output();
                if let Ok(ref ho) = head_out {
                    if String::from_utf8_lossy(&ho.stdout).trim() == target {
                        return json_error(
                            StatusCode::BAD_REQUEST,
                            "Cannot delete the currently active branch",
                        )
                        .into_response();
                    }
                }
                git_cmd(&dir).args(["branch", "-D", target]).output()
            }
            "delete_remote_branch" => {
                let branch_name = target.strip_prefix("origin/").unwrap_or(target);
                git_cmd(&dir)
                    .args(["push", "origin", "--delete", branch_name])
                    .output()
            }
            "rename_branch" => {
                let name = req.name.as_deref().unwrap_or("").trim();
                if name.is_empty() || name.starts_with('-') || name.contains(' ') {
                    return json_error(StatusCode::BAD_REQUEST, "Invalid new branch name")
                        .into_response();
                }
                git_cmd(&dir).args(["branch", "-m", target, name]).output()
            }
            "merge_branch" => git_cmd(&dir).args(["merge", target]).output(),
            "push_branch" => git_cmd(&dir)
                .args(["push", "-u", "origin", target])
                .output(),
            _ => return json_error(StatusCode::BAD_REQUEST, "Unknown action").into_response(),
        };

        match output {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                let combined = if stdout.is_empty() { stderr } else { stdout };
                if out.status.success() {
                    invalidate_git_cache(&dir);
                    crate::publish_global(crate::GlobalWireEvent::GitUpdated {
                        cwd: dir.to_string_lossy().to_string(),
                        fetch: false,
                    });
                    Json(GitActionResp {
                        success: true,
                        message: combined.trim().to_string(),
                    })
                    .into_response()
                } else {
                    json_error(StatusCode::BAD_REQUEST, combined.trim().to_string()).into_response()
                }
            }
            Err(e) => json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to execute action: {e}"),
            )
            .into_response(),
        }
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct GitCheckoutReq {
    pub branch: String,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct GitCheckoutResp {
    pub success: bool,
    pub branch: String,
    pub message: String,
}

/// Helper to create a git Command with creation flags to avoid console popup on Windows.
fn git_cmd(working_dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(working_dir);
    cmd.args(["-c", "core.quotepath=false"]);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    cmd.env("GIT_PAGER", "cat");
    cmd.env("LANG", "C.UTF-8");
    cmd.env("LC_ALL", "C.UTF-8");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Decode Git quoted / octal-escaped paths into a normal UTF-8 string.
/// For example: `"\346\226\260\345\273\272 \346\226\207\346\234\254\346\226\207\346\241\243.txt"` -> `"新建 文本文档.txt"`
fn unquote_git_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut bytes = Vec::with_capacity(inner.len());
        let mut chars = inner.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(&next) = chars.peek() {
                    if ('0'..='7').contains(&next) {
                        let mut octal_val = 0u8;
                        let mut count = 0;
                        while count < 3 {
                            if let Some(&digit) = chars.peek() {
                                if ('0'..='7').contains(&digit) {
                                    octal_val = (octal_val << 3) + (digit as u8 - b'0');
                                    chars.next();
                                    count += 1;
                                    continue;
                                }
                            }
                            break;
                        }
                        bytes.push(octal_val);
                        continue;
                    } else if next == '\\' {
                        chars.next();
                        bytes.push(b'\\');
                        continue;
                    } else if next == '"' {
                        chars.next();
                        bytes.push(b'"');
                        continue;
                    } else if next == 't' {
                        chars.next();
                        bytes.push(b'\t');
                        continue;
                    } else if next == 'n' {
                        chars.next();
                        bytes.push(b'\n');
                        continue;
                    } else if next == 'r' {
                        chars.next();
                        bytes.push(b'\r');
                        continue;
                    }
                }
            }
            let mut buf = [0u8; 4];
            let encoded = c.encode_utf8(&mut buf);
            bytes.extend_from_slice(encoded.as_bytes());
        }
        String::from_utf8(bytes).unwrap_or_else(|_| inner.to_string())
    } else {
        trimmed.to_string()
    }
}

/// Git still interprets pathspec magic after `--`. Destructive single-path API calls
/// must opt into literal pathspecs so a client spelling like `*` or `:(glob)**` cannot
/// broaden one requested file into a repository-wide operation.
fn git_cmd_literal_paths(working_dir: &Path) -> Command {
    let mut cmd = git_cmd(working_dir);
    cmd.env("GIT_LITERAL_PATHSPECS", "1");
    cmd
}

/// Resolve the target directory from the optional cwd parameter.
fn resolve_target_dir(cwd: Option<&str>) -> PathBuf {
    let dir = match cwd {
        Some(path_str) if !path_str.trim().is_empty() => {
            let expanded = normalize_dir_arg(path_str);
            expanded.canonicalize().unwrap_or(expanded)
        }
        _ => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    jeikcode_capabilities::pathnorm::strip_verbatim_path(&dir)
}

fn scan_for_git_repos(
    current_dir: &Path,
    root_base: &Path,
    depth: usize,
    max_depth: usize,
    found: &mut Vec<GitRepoInfo>,
    visited_roots: &mut std::collections::HashSet<PathBuf>,
) {
    if depth > max_depth {
        return;
    }

    let read_res = match std::fs::read_dir(current_dir) {
        Ok(r) => r,
        Err(_) => return,
    };

    for entry in read_res.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();

        if name_str.starts_with('.')
            || name_str == "node_modules"
            || name_str == "target"
            || name_str == "dist"
            || name_str == "build"
            || name_str == "vendor"
            || name_str == ".cargo"
        {
            continue;
        }

        let git_marker = path.join(".git");
        if git_marker.exists() {
            let canon = path.canonicalize().unwrap_or_else(|_| path.clone());
            let canon = jeikcode_capabilities::pathnorm::strip_verbatim_path(&canon);
            if visited_roots.insert(canon.clone()) {
                let current_branch = git_cmd(&path)
                    .args(["rev-parse", "--abbrev-ref", "HEAD"])
                    .output()
                    .ok()
                    .and_then(|o| {
                        if o.status.success() {
                            Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
                        } else {
                            None
                        }
                    });

                let rel = path
                    .strip_prefix(root_base)
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| name_str.to_string());

                found.push(GitRepoInfo {
                    root: canon.to_string_lossy().to_string(),
                    name: name_str.to_string(),
                    relative_path: rel,
                    current_branch,
                    is_root: false,
                });
            }
        } else {
            scan_for_git_repos(&path, root_base, depth + 1, max_depth, found, visited_roots);
        }
    }
}

/// GET /git/repos
pub async fn get_git_repos(
    State(_state): State<AppState>,
    Query(q): Query<GitQuery>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let base_dir = resolve_target_dir(q.cwd.as_deref());

        // 内存缓存加速：5分钟内不重复全盘扫描磁盘
        if let Ok(cache) = get_repos_cache().lock() {
            if let Some(entry) = cache.get(&base_dir) {
                if entry.timestamp.elapsed() < Duration::from_secs(300) {
                    return Json(GitReposResponse {
                        repos: entry.repos.clone(),
                    })
                    .into_response();
                }
            }
        }

        let mut repos = Vec::new();
        let mut visited_roots = std::collections::HashSet::new();

        // 1. Check if base_dir is inside a git repo
        let root_out = git_cmd(&base_dir)
            .args(["rev-parse", "--show-toplevel"])
            .output();

        let root_repo_path = if let Ok(ref out) = root_out {
            if out.status.success() {
                let p_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let p = PathBuf::from(p_str);
                let canon = p.canonicalize().unwrap_or(p);
                let canon = jeikcode_capabilities::pathnorm::strip_verbatim_path(&canon);
                Some(canon)
            } else {
                None
            }
        } else {
            None
        };

        if let Some(ref root_p) = root_repo_path {
            visited_roots.insert(root_p.clone());
            let current_branch = git_cmd(root_p)
                .args(["rev-parse", "--abbrev-ref", "HEAD"])
                .output()
                .ok()
                .and_then(|o| {
                    if o.status.success() {
                        Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
                    } else {
                        None
                    }
                });

            let name = root_p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "root".to_string());

            repos.push(GitRepoInfo {
                root: root_p.to_string_lossy().to_string(),
                name,
                relative_path: ".".to_string(),
                current_branch,
                is_root: true,
            });

            // 2. Check .gitmodules in root repo
            let gitmodules_file = root_p.join(".gitmodules");
            if gitmodules_file.exists() {
                if let Ok(content) = std::fs::read_to_string(&gitmodules_file) {
                    for line in content.lines() {
                        let trimmed = line.trim();
                        if let Some(sub_path_str) = trimmed.strip_prefix("path = ") {
                            let sub_path_clean = sub_path_str.trim();
                            let sub_full = root_p.join(sub_path_clean);
                            let sub_canon = sub_full.canonicalize().unwrap_or(sub_full);
                            let sub_canon =
                                jeikcode_capabilities::pathnorm::strip_verbatim_path(&sub_canon);
                            if visited_roots.insert(sub_canon.clone()) {
                                let current_branch = git_cmd(&sub_canon)
                                    .args(["rev-parse", "--abbrev-ref", "HEAD"])
                                    .output()
                                    .ok()
                                    .and_then(|o| {
                                        if o.status.success() {
                                            Some(
                                                String::from_utf8_lossy(&o.stdout)
                                                    .trim()
                                                    .to_string(),
                                            )
                                        } else {
                                            None
                                        }
                                    });

                                let name = sub_canon
                                    .file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_else(|| sub_path_clean.to_string());

                                repos.push(GitRepoInfo {
                                    root: sub_canon.to_string_lossy().to_string(),
                                    name,
                                    relative_path: sub_path_clean.to_string(),
                                    current_branch,
                                    is_root: false,
                                });
                            }
                        }
                    }
                }
            }

            // 3. Scan subdirectories up to depth 3 for nested git repos
            scan_for_git_repos(root_p, root_p, 1, 3, &mut repos, &mut visited_roots);
        } else {
            // Base directory is not a git repo itself, but may contain nested git repos (e.g. monorepo / multi-root workspace)
            scan_for_git_repos(&base_dir, &base_dir, 1, 3, &mut repos, &mut visited_roots);
        }

        if let Ok(mut cache) = get_repos_cache().lock() {
            evict_if_over_cap(&mut cache, GIT_CACHE_MAX_ENTRIES);
            cache.insert(
                base_dir.clone(),
                ReposCacheEntry {
                    repos: repos.clone(),
                    timestamp: Instant::now(),
                },
            );
        }

        Json(GitReposResponse { repos }).into_response()
    })
    .await
}

/// Check if the target directory is inside a Git working tree.
fn is_git_repo(dir: &Path) -> bool {
    let output = git_cmd(dir)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output();
    match output {
        Ok(out) => out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "true",
        Err(_) => false,
    }
}

/// GET /git/branches
pub async fn get_git_branches(
    State(_state): State<AppState>,
    Query(q): Query<GitQuery>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let trace_start =
            jeikcode_capabilities::session::perf_trace::perf_trace_enabled().then(Instant::now);
        let dir = resolve_target_dir(q.cwd.as_deref());
        if let Ok(cache) = get_branches_cache().lock() {
            if let Some(entry) = cache.get(&dir) {
                if entry.timestamp.elapsed() < GIT_SHORT_TTL {
                    if let Some(st) = trace_start {
                        jeikcode_capabilities::session::perf_trace::record_op(
                            "git:branches:hit",
                            None,
                            0,
                            st.elapsed().as_secs_f64() * 1000.0,
                        );
                    }
                    return Json(entry.response.clone()).into_response();
                }
            }
        }
        if !is_git_repo(&dir) {
            return Json(GitBranchesResponse {
                is_repo: false,
                repo_root: None,
                remote_url: None,
                current: None,
                local: Vec::new(),
                remote: Vec::new(),
            })
            .into_response();
        }

        // Get repo root
        let repo_root = git_cmd(&dir)
            .args(["rev-parse", "--show-toplevel"])
            .output()
            .ok()
            .and_then(|o| {
                if o.status.success() {
                    Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
                } else {
                    None
                }
            });

        // Get remote origin url
        let remote_url = git_cmd(&dir)
            .args(["config", "--get", "remote.origin.url"])
            .output()
            .ok()
            .and_then(|o| {
                if o.status.success() {
                    let url = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    if !url.is_empty() {
                        Some(url)
                    } else {
                        None
                    }
                } else {
                    None
                }
            });

        // List branches
        let branch_output = git_cmd(&dir)
            .args([
                "branch",
                "-a",
                "--format=%(HEAD)|%(refname)|%(refname:short)",
            ])
            .output();

        let mut current_branch = None;
        let mut local_branches = Vec::new();
        let mut remote_branches = Vec::new();

        if let Ok(out) = branch_output {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let parts: Vec<&str> = trimmed.split('|').collect();
                    if parts.len() < 3 {
                        continue;
                    }
                    let is_head = parts[0].trim() == "*";
                    let full_ref = parts[1].trim();
                    let short_ref = parts[2].trim();

                    // Skip symbolic HEADs like origin/HEAD
                    if full_ref.ends_with("/HEAD") || short_ref.ends_with("/HEAD") {
                        continue;
                    }

                    if full_ref.starts_with("refs/heads/") {
                        let name = short_ref.to_string();
                        if is_head {
                            current_branch = Some(name.clone());
                        }
                        if !local_branches.contains(&name) {
                            local_branches.push(name);
                        }
                    } else if full_ref.starts_with("refs/remotes/") {
                        let name = short_ref.to_string();
                        if !remote_branches.contains(&name) {
                            remote_branches.push(name);
                        }
                    }
                }
            }
        }

        if current_branch.is_none() {
            current_branch = git_cmd(&dir)
                .args(["rev-parse", "--abbrev-ref", "HEAD"])
                .output()
                .ok()
                .and_then(|o| {
                    if o.status.success() {
                        let name = String::from_utf8_lossy(&o.stdout).trim().to_string();
                        if !name.is_empty() {
                            if name == "HEAD" {
                                git_cmd(&dir)
                                    .args(["rev-parse", "--short", "HEAD"])
                                    .output()
                                    .ok()
                                    .map(|ho| {
                                        String::from_utf8_lossy(&ho.stdout).trim().to_string()
                                    })
                            } else {
                                Some(name)
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                });
        }

        // If detached HEAD, get short sha
        if current_branch.is_none() {
            if let Ok(out) = git_cmd(&dir)
                .args(["rev-parse", "--short", "HEAD"])
                .output()
            {
                if out.status.success() {
                    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !sha.is_empty() {
                        current_branch = Some(format!("(HEAD detached at {sha})"));
                    }
                }
            }
        }

        let response = GitBranchesResponse {
            is_repo: true,
            repo_root,
            remote_url,
            current: current_branch,
            local: local_branches,
            remote: remote_branches,
        };
        if let Ok(mut cache) = get_branches_cache().lock() {
            evict_if_over_cap(&mut cache, GIT_CACHE_MAX_ENTRIES);
            cache.insert(
                dir.clone(),
                CachedBranchesEntry {
                    response: response.clone(),
                    timestamp: Instant::now(),
                },
            );
        }
        if let Some(st) = trace_start {
            jeikcode_capabilities::session::perf_trace::record_op(
                "git:branches",
                None,
                (response.local.len() + response.remote.len()) as u64,
                st.elapsed().as_secs_f64() * 1000.0,
            );
        }
        Json(response).into_response()
    })
    .await
}

/// Helper to parse git shortstat output: " 5 files changed, 201 insertions(+), 163 deletions(-)"
fn parse_shortstat(text: &str) -> (Option<usize>, Option<usize>, Option<usize>) {
    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.contains("changed") {
            continue;
        }
        let mut files = None;
        let mut additions = None;
        let mut deletions = None;
        for part in trimmed.split(',') {
            let p = part.trim();
            if p.contains("file") {
                if let Some(num_str) = p.split_whitespace().next() {
                    files = num_str.parse::<usize>().ok();
                }
            } else if p.contains("insertion") {
                if let Some(num_str) = p.split_whitespace().next() {
                    additions = num_str.parse::<usize>().ok();
                }
            } else if p.contains("deletion") {
                if let Some(num_str) = p.split_whitespace().next() {
                    deletions = num_str.parse::<usize>().ok();
                }
            }
        }
        if files.is_some() {
            return (files, additions.or(Some(0)), deletions.or(Some(0)));
        }
    }
    (None, None, None)
}

/// GET /git/graph
pub async fn get_git_graph(
    State(_state): State<AppState>,
    Query(q): Query<GitQuery>,
) -> impl IntoResponse {
    run_blocking_git(move || {
    let dir = resolve_target_dir(q.cwd.as_deref());
    if !is_git_repo(&dir) {
        return Json(GitGraphResponse {
            is_repo: false,
            current_branch: None,
            remote_url: None,
            commits: Vec::new(),
        })
        .into_response();
    }

    let limit = q.limit.unwrap_or(60).clamp(1, 300);

    // Get current branch
    let current_branch = git_cmd(&dir)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                let name = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if name == "HEAD" {
                    None
                } else {
                    Some(name)
                }
            } else {
                None
            }
        });

    // 极速 HEAD 与 FETCH_HEAD 联合验证：若本地 commit、远端 FETCH_HEAD 与当前分支均未改变，直接 0ms 返回内存缓存
    let head_commit = git_cmd(&dir)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
            } else {
                None
            }
        });

    let fetch_head_commit = git_cmd(&dir)
        .args(["rev-parse", "-q", "--verify", "FETCH_HEAD"])
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if s.is_empty() {
                    None
                } else {
                    Some(s)
                }
            } else {
                None
            }
        });

    if let Some(ref head) = head_commit {
        if let Ok(cache) = get_graph_cache().lock() {
            if let Some(entry) = cache.get(&dir) {
                if entry.head_commit == *head
                    && entry.fetch_head_commit == fetch_head_commit
                    && entry.current_branch == current_branch
                    && entry.branch_param == q.branch
                    && entry.limit == limit
                {
                    return Json(entry.response.clone()).into_response();
                }
            }
        }
    }

    let remote_url = git_cmd(&dir)
        .args(["config", "--get", "remote.origin.url"])
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                let u = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if u.is_empty() {
                    None
                } else {
                    Some(u)
                }
            } else {
                None
            }
        });

    let limit = q.limit.unwrap_or(60).clamp(1, 300);
    let mut args = vec![
        "-n".to_string(),
        limit.to_string(),
        "--date=iso-strict".to_string(),
        "--shortstat".to_string(),
        "--pretty=format:__COMMIT_START__\x1f%H\x1f%h\x1f%P\x1f%an\x1f%ae\x1f%at\x1f%D\x1f%B\x1f__COMMIT_BODY_END__".to_string(),
    ];

    if let Some(ref branch) = q.branch {
        let trimmed = branch.trim();
        if trimmed == "all" || trimmed.is_empty() {
            args.insert(0, "--all".to_string());
        } else {
            args.insert(0, trimmed.to_string());
        }
    } else {
        // Default to all branches to show complete DAG graph
        args.insert(0, "--all".to_string());
    }

    let output = git_cmd(&dir).arg("log").args(&args).output();

    let mut commits = Vec::new();

    if let Ok(out) = output {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let chunks = stdout.split("__COMMIT_START__\x1f");
            for chunk in chunks {
                if chunk.trim().is_empty() {
                    continue;
                }
                let (meta_part, stat_part) = match chunk.split_once("__COMMIT_BODY_END__") {
                    Some((m, s)) => (m, s),
                    None => (chunk, ""),
                };
                let fields: Vec<&str> = meta_part.split('\x1f').collect();
                if fields.len() < 7 {
                    continue;
                }
                let hash = fields[0].trim().to_string();
                let short_hash = fields[1].trim().to_string();
                let parents: Vec<String> = fields[2]
                    .split_whitespace()
                    .map(|s| s.to_string())
                    .collect();
                let author_name = fields[3].trim().to_string();
                let author_email = fields[4].trim().to_string();
                let timestamp = fields[5].trim().parse::<i64>().unwrap_or(0);
                let refs: Vec<String> = if !fields[6].trim().is_empty() {
                    fields[6]
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                } else {
                    Vec::new()
                };

                // fields[7] contains raw %B message (complete subject, body, trailers)
                let message = if fields.len() >= 8 {
                    fields[7]
                        .trim_matches(|c| c == '\r' || c == '\n')
                        .to_string()
                } else {
                    String::new()
                };

                let (total_files, total_additions, total_deletions) = parse_shortstat(stat_part);

                commits.push(GitCommitItem {
                    hash,
                    short_hash,
                    parents,
                    author_name,
                    author_email,
                    timestamp,
                    message,
                    refs,
                    total_files,
                    total_additions,
                    total_deletions,
                });
            }
        }
    }

    let response = GitGraphResponse {
        is_repo: true,
        current_branch: current_branch.clone(),
        remote_url,
        commits,
    };

    if let Some(head) = head_commit {
        if let Ok(mut cache) = get_graph_cache().lock() {
            evict_if_over_cap(&mut cache, GIT_CACHE_MAX_ENTRIES);
            cache.insert(
                dir.clone(),
                GraphCacheEntry {
                    head_commit: head,
                    fetch_head_commit,
                    current_branch: current_branch.clone(),
                    branch_param: q.branch,
                    limit,
                    response: response.clone(),
                },
            );
        }
    }

    Json(response).into_response()
    })
    .await
}

/// POST /git/checkout
pub async fn git_checkout(
    State(_state): State<AppState>,
    Json(req): Json<GitCheckoutReq>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let branch = req.branch.trim();
        if branch.is_empty() {
            return json_error(StatusCode::BAD_REQUEST, "Branch name cannot be empty")
                .into_response();
        }

        // Safety checks against branch names with shell injections or flags
        if branch.starts_with('-')
            || branch.contains(' ')
            || branch.contains(';')
            || branch.contains('&')
            || branch.contains('|')
        {
            return json_error(StatusCode::BAD_REQUEST, "Invalid branch name").into_response();
        }

        let dir = resolve_target_dir(req.cwd.as_deref());
        if !is_git_repo(&dir) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Target directory is not a Git repository",
            )
            .into_response();
        }

        // If branch is remote like origin/feature-a, strip remote prefix if checking out new local branch or let git track
        let mut target_branch = branch.to_string();
        if let Some(stripped) = branch.strip_prefix("origin/") {
            target_branch = stripped.to_string();
        }

        let output = git_cmd(&dir).args(["checkout", &target_branch]).output();

        match output {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                let combined = if stdout.is_empty() { stderr } else { stdout };

                if out.status.success() {
                    invalidate_git_cache(&dir);
                    crate::publish_global(crate::GlobalWireEvent::GitUpdated {
                        cwd: dir.to_string_lossy().to_string(),
                        fetch: false,
                    });
                    Json(GitCheckoutResp {
                        success: true,
                        branch: target_branch,
                        message: combined.trim().to_string(),
                    })
                    .into_response()
                } else {
                    json_error(StatusCode::BAD_REQUEST, combined.trim().to_string()).into_response()
                }
            }
            Err(e) => json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to execute git checkout: {e}"),
            )
            .into_response(),
        }
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct GitCommitDetailQuery {
    pub hash: String,
    pub cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GitFileDiffQuery {
    pub hash: String,
    pub path: String,
    pub cwd: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
pub struct GitCommitFile {
    pub path: String,
    pub status: String,
    pub additions: usize,
    pub deletions: usize,
}

#[derive(Debug, Serialize)]
pub struct GitCommitDetailResp {
    pub hash: String,
    pub files: Vec<GitCommitFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_files: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_additions: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_deletions: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct GitFileDiffResp {
    pub hash: String,
    pub path: String,
    pub diff: String,
}

// 两个接口统一比较根提交或第一父提交，并使用相同的重命名检测
fn commit_diff_output(
    dir: &Path,
    hash: &str,
    mode: &str,
    paths: &[&str],
) -> Result<Vec<u8>, String> {
    let resolved = git_cmd(dir)
        .args([
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{hash}^{{commit}}"),
        ])
        .output()
        .map_err(|e| format!("Failed to execute git: {e}"))?;
    if !resolved.status.success() {
        return Err(String::from_utf8_lossy(&resolved.stderr).trim().to_string());
    }
    let commit = String::from_utf8_lossy(&resolved.stdout).trim().to_string();
    let mut cmd = git_cmd_literal_paths(dir);
    cmd.args([
        "diff-tree",
        "--root",
        "--first-parent",
        "-m",
        "--no-commit-id",
        "-r",
        "-M",
        mode,
    ]);
    if mode != "-p" {
        cmd.arg("-z");
    }
    cmd.arg(commit);
    if !paths.is_empty() {
        cmd.arg("--").args(paths);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("Failed to execute git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out.stdout)
}

fn commit_files(dir: &Path, hash: &str) -> Result<Vec<(GitCommitFile, Option<String>)>, String> {
    let statuses = commit_diff_output(dir, hash, "--name-status", &[])?;
    let stats = commit_diff_output(dir, hash, "--numstat", &[])?;
    let mut counts = std::collections::HashMap::new();
    let mut tokens = stats.split(|b| *b == 0);
    while let Some(record) = tokens.next().filter(|r| !r.is_empty()) {
        let mut fields = record.splitn(3, |b| *b == 9);
        let adds = fields.next().unwrap_or_default();
        let dels = fields.next().unwrap_or_default();
        let path = fields.next().ok_or("Invalid git numstat output")?;
        let path = if path.is_empty() {
            tokens.next().ok_or("Invalid git rename output")?;
            tokens.next().ok_or("Invalid git rename output")?
        } else {
            path
        };
        let number = |b: &[u8]| {
            std::str::from_utf8(b)
                .unwrap_or("")
                .parse::<usize>()
                .unwrap_or(0)
        };
        counts.insert(path.to_vec(), (number(adds), number(dels)));
    }
    let mut files = Vec::new();
    let mut tokens = statuses.split(|b| *b == 0);
    while let Some(status) = tokens.next().filter(|r| !r.is_empty()) {
        let code = *status.first().ok_or("Invalid git status output")?;
        let first = tokens.next().ok_or("Invalid git status output")?;
        let (path, old) = if code == b'R' || code == b'C' {
            (
                tokens.next().ok_or("Invalid git rename output")?,
                Some(String::from_utf8_lossy(first).into_owned()),
            )
        } else {
            (first, None)
        };
        let (additions, deletions) = counts.get(path).copied().unwrap_or((0, 0));
        files.push((
            GitCommitFile {
                path: String::from_utf8_lossy(path).into_owned(),
                status: (code as char).to_string(),
                additions,
                deletions,
            },
            old,
        ));
    }
    Ok(files)
}

/// GET /git/commit-detail
pub async fn get_git_commit_detail(
    State(_state): State<AppState>,
    Query(q): Query<GitCommitDetailQuery>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let hash = q.hash.trim();
        if hash.is_empty() || hash.starts_with('-') || hash.contains(char::is_whitespace) {
            return json_error(StatusCode::BAD_REQUEST, "Invalid commit hash").into_response();
        }
        let dir = resolve_target_dir(q.cwd.as_deref());
        if !is_git_repo(&dir) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Target directory is not a Git repository",
            )
            .into_response();
        }
        let files: Vec<_> = match commit_files(&dir, hash) {
            Ok(files) => files.into_iter().map(|(file, _)| file).collect(),
            Err(e) => return json_error(StatusCode::BAD_REQUEST, e).into_response(),
        };
        let total_files = files.len();
        let total_additions = files.iter().map(|f| f.additions).sum();
        let total_deletions = files.iter().map(|f| f.deletions).sum();
        Json(GitCommitDetailResp {
            hash: hash.to_string(),
            files,
            total_files: Some(total_files),
            total_additions: Some(total_additions),
            total_deletions: Some(total_deletions),
        })
        .into_response()
    })
    .await
}

/// GET /git/file-diff
pub async fn get_git_file_diff(
    State(_state): State<AppState>,
    Query(q): Query<GitFileDiffQuery>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let hash = q.hash.trim();
        let path = q.path.as_str();
        if hash.is_empty() || hash.starts_with('-') || hash.contains(char::is_whitespace) {
            return json_error(StatusCode::BAD_REQUEST, "Invalid commit hash").into_response();
        }
        if path.is_empty() || path.contains('\0') {
            return json_error(StatusCode::BAD_REQUEST, "Invalid file path").into_response();
        }
        let dir = resolve_target_dir(q.cwd.as_deref());
        if !is_git_repo(&dir) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Target directory is not a Git repository",
            )
            .into_response();
        }
        let files = match commit_files(&dir, hash) {
            Ok(files) => files,
            Err(e) => return json_error(StatusCode::BAD_REQUEST, e).into_response(),
        };
        let old = files
            .iter()
            .find(|(file, _)| file.path == path)
            .and_then(|(_, old)| old.as_deref());
        let mut paths = vec![path];
        if let Some(old) = old {
            paths.push(old);
        }
        match commit_diff_output(&dir, hash, "-p", &paths) {
            Ok(diff) => Json(GitFileDiffResp {
                hash: hash.to_string(),
                path: path.to_string(),
                diff: String::from_utf8_lossy(&diff).into_owned(),
            })
            .into_response(),
            Err(e) => json_error(StatusCode::BAD_REQUEST, e).into_response(),
        }
    })
    .await
}

// ============================================================================
// Source Control: Status, Stage, Commit, Push, Pull, Discard
// ============================================================================

#[derive(Debug, Serialize, Clone)]
pub struct GitStatusItem {
    pub path: String,
    pub status: String,
    pub staged: bool,
}

#[derive(Debug, Serialize, Clone)]
pub struct GitStatusResponse {
    pub is_repo: bool,
    pub current_branch: Option<String>,
    pub tracking_branch: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub staged: Vec<GitStatusItem>,
    pub unstaged: Vec<GitStatusItem>,
    pub untracked: Vec<GitStatusItem>,
}

#[derive(Debug, Deserialize)]
pub struct GitStageReq {
    pub path: Option<String>,
    #[serde(default)]
    pub all: bool,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GitUnstageReq {
    pub path: Option<String>,
    #[serde(default)]
    pub all: bool,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GitDiscardReq {
    pub path: String,
    #[serde(default)]
    pub is_untracked: bool,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GitCommitReq {
    pub message: String,
    #[serde(default)]
    pub amend: bool,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GitPushReq {
    pub branch: Option<String>,
    pub remote: Option<String>,
    #[serde(default)]
    pub set_upstream: bool,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GitPullReq {
    pub remote: Option<String>,
    pub branch: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GitFetchReq {
    pub remote: Option<String>,
    #[serde(default)]
    pub prune: Option<bool>,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GitWorkingDiffQuery {
    pub path: String,
    pub staged: Option<bool>,
    pub cwd: Option<String>,
}

/// GET /git/status
pub async fn get_git_status(
    State(_state): State<AppState>,
    Query(q): Query<GitQuery>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let trace_start =
            jeikcode_capabilities::session::perf_trace::perf_trace_enabled().then(Instant::now);
        let dir = resolve_target_dir(q.cwd.as_deref());
        if let Ok(cache) = get_status_cache().lock() {
            if let Some(entry) = cache.get(&dir) {
                if entry.timestamp.elapsed() < GIT_SHORT_TTL {
                    if let Some(st) = trace_start {
                        jeikcode_capabilities::session::perf_trace::record_op(
                            "git:status:hit",
                            None,
                            0,
                            st.elapsed().as_secs_f64() * 1000.0,
                        );
                    }
                    return Json(entry.response.clone()).into_response();
                }
            }
        }
        if !is_git_repo(&dir) {
            return Json(GitStatusResponse {
                is_repo: false,
                current_branch: None,
                tracking_branch: None,
                ahead: 0,
                behind: 0,
                staged: Vec::new(),
                unstaged: Vec::new(),
                untracked: Vec::new(),
            })
            .into_response();
        }

        let output = git_cmd(&dir)
            .args(["status", "--porcelain=v1", "-u", "--branch"])
            .output();

        let mut current_branch = None;
        let mut tracking_branch = None;
        let mut ahead = 0;
        let mut behind = 0;
        let mut staged = Vec::new();
        let mut unstaged = Vec::new();
        let mut untracked = Vec::new();

        if let Ok(out) = output {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    let trimmed = line.trim_end_matches('\r');
                    if trimmed.starts_with("##") {
                        // Branch info line: ## main...origin/main [ahead 1, behind 2]
                        let header = trimmed.trim_start_matches('#').trim();
                        let (branch_part, track_info) = if let Some(bracket_idx) = header.find('[')
                        {
                            (header[..bracket_idx].trim(), Some(&header[bracket_idx..]))
                        } else {
                            (header, None)
                        };

                        if let Some(dots_idx) = branch_part.find("...") {
                            current_branch = Some(branch_part[..dots_idx].trim().to_string());
                            tracking_branch = Some(branch_part[dots_idx + 3..].trim().to_string());
                        } else {
                            current_branch = Some(branch_part.to_string());
                        }

                        if let Some(info) = track_info {
                            if let Some(idx) = info.find("ahead ") {
                                let rest = &info[idx + 6..];
                                let num: String =
                                    rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                                ahead = num.parse().unwrap_or(0);
                            }
                            if let Some(idx) = info.find("behind ") {
                                let rest = &info[idx + 7..];
                                let num: String =
                                    rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                                behind = num.parse().unwrap_or(0);
                            }
                        }
                        continue;
                    }

                    if trimmed.len() < 4 {
                        continue;
                    }

                    let x = trimmed.as_bytes()[0] as char;
                    let y = trimmed.as_bytes()[1] as char;
                    let file_path = unquote_git_path(trimmed[3..].trim());

                    if x == '?' && y == '?' {
                        untracked.push(GitStatusItem {
                            path: file_path,
                            status: "?".to_string(),
                            staged: false,
                        });
                    } else {
                        if x != ' ' {
                            staged.push(GitStatusItem {
                                path: file_path.clone(),
                                status: x.to_string(),
                                staged: true,
                            });
                        }
                        if y != ' ' {
                            unstaged.push(GitStatusItem {
                                path: file_path,
                                status: y.to_string(),
                                staged: false,
                            });
                        }
                    }
                }
            }
        }

        let response = GitStatusResponse {
            is_repo: true,
            current_branch,
            tracking_branch,
            ahead,
            behind,
            staged,
            unstaged,
            untracked,
        };
        if let Ok(mut cache) = get_status_cache().lock() {
            evict_if_over_cap(&mut cache, GIT_CACHE_MAX_ENTRIES);
            cache.insert(
                dir.clone(),
                CachedStatusEntry {
                    response: response.clone(),
                    timestamp: Instant::now(),
                },
            );
        }
        if let Some(st) = trace_start {
            jeikcode_capabilities::session::perf_trace::record_op(
                "git:status",
                None,
                (response.staged.len() + response.unstaged.len() + response.untracked.len()) as u64,
                st.elapsed().as_secs_f64() * 1000.0,
            );
        }
        Json(response).into_response()
    })
    .await
}

/// POST /git/stage
pub async fn git_stage(
    State(_state): State<AppState>,
    Json(req): Json<GitStageReq>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let dir = resolve_target_dir(req.cwd.as_deref());
        if !is_git_repo(&dir) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Target directory is not a Git repository",
            )
            .into_response();
        }

        let output = if req.all {
            git_cmd(&dir).args(["add", "-A"]).output()
        } else if let Some(ref path) = req.path {
            git_cmd(&dir).args(["add", "--", path]).output()
        } else {
            return json_error(StatusCode::BAD_REQUEST, "Must specify path or all=true")
                .into_response();
        };

        match output {
            Ok(out) if out.status.success() => {
                invalidate_git_cache(&dir);
                crate::publish_global(crate::GlobalWireEvent::GitUpdated {
                    cwd: dir.to_string_lossy().to_string(),
                    fetch: false,
                });
                Json(serde_json::json!({ "success": true })).into_response()
            }
            Ok(out) => json_error(
                StatusCode::BAD_REQUEST,
                String::from_utf8_lossy(&out.stderr).to_string(),
            )
            .into_response(),
            Err(e) => json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to stage: {e}"),
            )
            .into_response(),
        }
    })
    .await
}

/// POST /git/unstage
pub async fn git_unstage(
    State(_state): State<AppState>,
    Json(req): Json<GitUnstageReq>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let dir = resolve_target_dir(req.cwd.as_deref());
        if !is_git_repo(&dir) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Target directory is not a Git repository",
            )
            .into_response();
        }

        let output = if req.all {
            git_cmd(&dir).args(["restore", "--staged", "."]).output()
        } else if let Some(ref path) = req.path {
            git_cmd(&dir)
                .args(["restore", "--staged", "--", path])
                .output()
        } else {
            return json_error(StatusCode::BAD_REQUEST, "Must specify path or all=true")
                .into_response();
        };

        match output {
            Ok(out) if out.status.success() => {
                invalidate_git_cache(&dir);
                crate::publish_global(crate::GlobalWireEvent::GitUpdated {
                    cwd: dir.to_string_lossy().to_string(),
                    fetch: false,
                });
                Json(serde_json::json!({ "success": true })).into_response()
            }
            Ok(out) => json_error(
                StatusCode::BAD_REQUEST,
                String::from_utf8_lossy(&out.stderr).to_string(),
            )
            .into_response(),
            Err(e) => json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to unstage: {e}"),
            )
            .into_response(),
        }
    })
    .await
}

fn validated_repo_relative_path(raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with('-') {
        return Err("Invalid file path".to_string());
    }

    let path = Path::new(raw);
    if path.is_absolute() {
        return Err("File path must be relative to the Git repository".to_string());
    }

    let mut has_normal_component = false;
    for component in path.components() {
        match component {
            Component::Normal(_) => has_normal_component = true,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("File path must stay within the Git repository".to_string());
            }
        }
    }

    if !has_normal_component {
        return Err("Invalid file path".to_string());
    }

    Ok(path.to_path_buf())
}

fn discard_untracked_path(dir: &Path, file_path: &Path) -> Result<(), String> {
    // `git clean <dir>` is recursive over untracked descendants. If the requested
    // directory itself contains tracked entries, a forged `is_untracked=true` flag
    // must not turn that directory into authority to erase every scratch file below it.
    // Literal pathspec mode also prevents metacharacters from broadening this probe.
    let tracked = git_cmd_literal_paths(dir)
        .args(["ls-files", "--error-unmatch", "--"])
        .arg(file_path)
        .output()
        .map_err(|error| format!("Failed to inspect tracked path: {error}"))?;
    if tracked.status.success() {
        return Err("Path is tracked or contains tracked files".to_string());
    }
    if tracked.status.code() != Some(1) {
        return Err(String::from_utf8_lossy(&tracked.stderr).trim().to_string());
    }

    let preview = git_cmd_literal_paths(dir)
        .args(["clean", "-nd", "--"])
        .arg(file_path)
        .output()
        .map_err(|error| format!("Failed to inspect untracked path: {error}"))?;
    if !preview.status.success() {
        return Err(String::from_utf8_lossy(&preview.stderr).trim().to_string());
    }
    if preview.stdout.is_empty() {
        return Err("Path is not an untracked file or directory".to_string());
    }

    let clean = git_cmd_literal_paths(dir)
        .args(["clean", "-fd", "--"])
        .arg(file_path)
        .output()
        .map_err(|error| format!("Failed to discard untracked path: {error}"))?;
    if clean.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&clean.stderr).trim().to_string())
    }
}

/// POST /git/discard
pub async fn git_discard(
    State(_state): State<AppState>,
    Json(req): Json<GitDiscardReq>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let dir = resolve_target_dir(req.cwd.as_deref());
        if !is_git_repo(&dir) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Target directory is not a Git repository",
            )
            .into_response();
        }

        let file_path = match validated_repo_relative_path(&req.path) {
            Ok(path) => path,
            Err(error) => return json_error(StatusCode::BAD_REQUEST, error).into_response(),
        };

        let discard_result = if req.is_untracked {
            match discard_untracked_path(&dir, &file_path) {
                Ok(()) => Ok(()),
                Err(_) => {
                    // 如果 clean 失败，可能文件其实已被 index 跟踪，回退尝试 restore 回退到 HEAD
                    let output = git_cmd_literal_paths(&dir)
                        .args(["restore", "--staged", "--worktree", "--"])
                        .arg(&file_path)
                        .output();
                    match output {
                        Ok(out) if out.status.success() => Ok(()),
                        Ok(out) => Err(String::from_utf8_lossy(&out.stderr).to_string()),
                        Err(e) => Err(format!("Failed to discard changes: {e}")),
                    }
                }
            }
        } else {
            // 先尝试恢复暂存区和工作区（无论是否被 git add，彻底回滚到 HEAD）
            let output = git_cmd_literal_paths(&dir)
                .args(["restore", "--staged", "--worktree", "--"])
                .arg(&file_path)
                .output();
            match output {
                Ok(out) if out.status.success() => Ok(()),
                _ => {
                    // 如果 restore 失败（例如是未跟踪文件但客户端没标 untracked），回退尝试 clean
                    discard_untracked_path(&dir, &file_path)
                }
            }
        };

        match discard_result {
            Ok(()) => {
                invalidate_git_cache(&dir);
                crate::publish_global(crate::GlobalWireEvent::GitUpdated {
                    cwd: dir.to_string_lossy().to_string(),
                    fetch: false,
                });
                Json(serde_json::json!({ "success": true })).into_response()
            }
            Err(error) => json_error(StatusCode::BAD_REQUEST, error).into_response(),
        }
    })
    .await
}

#[derive(Debug, PartialEq, Eq)]
struct GitCommitSummary {
    message: String,
    files_changed: Option<usize>,
    insertions: Option<usize>,
    deletions: Option<usize>,
}

/// 解析 `git commit` 标准输出为单行摘要，剥离全量 `create/delete/rename mode` 文件列表，避免大型提交刷屏。
fn summarize_git_commit_output(stdout: &str) -> GitCommitSummary {
    let (files_changed, insertions, deletions) = parse_shortstat(stdout);
    let trimmed_lines: Vec<&str> = stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let header = trimmed_lines
        .iter()
        .find(|line| line.starts_with('['))
        .copied()
        .or_else(|| trimmed_lines.first().copied())
        .unwrap_or("Commit succeeded");

    let message = match files_changed {
        Some(files) => {
            let mut msg = format!("{header} ({files} files changed");
            if let Some(ins) = insertions.filter(|v| *v > 0) {
                msg.push_str(&format!(", +{ins}"));
            }
            if let Some(del) = deletions.filter(|v| *v > 0) {
                msg.push_str(&format!(", -{del}"));
            }
            msg.push(')');
            msg
        }
        None => header.to_string(),
    };

    GitCommitSummary {
        message,
        files_changed,
        insertions,
        deletions,
    }
}

/// POST /git/commit
pub async fn git_commit(
    State(_state): State<AppState>,
    Json(req): Json<GitCommitReq>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let dir = resolve_target_dir(req.cwd.as_deref());
        if !is_git_repo(&dir) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Target directory is not a Git repository",
            )
            .into_response();
        }

        let message = req.message.trim();
        if message.is_empty() {
            return json_error(StatusCode::BAD_REQUEST, "Commit message cannot be empty")
                .into_response();
        }

        let mut args = vec!["commit".to_string()];
        if req.amend {
            args.push("--amend".to_string());
        }
        args.push("-m".to_string());
        args.push(message.to_string());

        let output = git_cmd(&dir).args(&args).output();

        match output {
            Ok(out) if out.status.success() => {
                invalidate_git_cache(&dir);
                crate::publish_global(crate::GlobalWireEvent::GitUpdated {
                    cwd: dir.to_string_lossy().to_string(),
                    fetch: false,
                });
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                let mut summary = summarize_git_commit_output(&stdout);
                if summary.files_changed.is_none() {
                    // 兜底查询 `HEAD` 短统计，兼容首个提交、仅改权限模式或本地化 Git 输出
                    if let Ok(stat_out) = git_cmd(&dir)
                        .args([
                            "diff-tree",
                            "--root",
                            "--no-commit-id",
                            "--shortstat",
                            "HEAD",
                        ])
                        .output()
                    {
                        if stat_out.status.success() {
                            let stat_text = String::from_utf8_lossy(&stat_out.stdout);
                            let (files, ins, del) = parse_shortstat(&stat_text);
                            if files.is_some() {
                                summary.files_changed = files;
                                summary.insertions = ins;
                                summary.deletions = del;
                                if let Some(n) = files {
                                    summary.message =
                                        format!("{} ({n} files changed)", summary.message);
                                }
                            }
                        }
                    }
                }
                Json(serde_json::json!({
                    "success": true,
                    "message": summary.message,
                    "files_changed": summary.files_changed,
                    "insertions": summary.insertions,
                    "deletions": summary.deletions,
                }))
                .into_response()
            }
            Ok(out) => json_error(
                StatusCode::BAD_REQUEST,
                String::from_utf8_lossy(&out.stderr).to_string(),
            )
            .into_response(),
            Err(e) => json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to commit: {e}"),
            )
            .into_response(),
        }
    })
    .await
}

/// POST /git/push
pub async fn git_push(
    State(_state): State<AppState>,
    Json(req): Json<GitPushReq>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let dir = resolve_target_dir(req.cwd.as_deref());
        if !is_git_repo(&dir) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Target directory is not a Git repository",
            )
            .into_response();
        }

        let mut args = vec!["push".to_string()];
        if req.set_upstream {
            args.push("-u".to_string());
            args.push(req.remote.clone().unwrap_or_else(|| "origin".to_string()));
            args.push(req.branch.clone().unwrap_or_else(|| "HEAD".to_string()));
        } else {
            if let Some(r) = req.remote {
                args.push(r);
                if let Some(b) = req.branch {
                    args.push(b);
                }
            }
        }

        let output = git_cmd(&dir).args(&args).output();

        match output {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                let combined = if stdout.is_empty() { stderr } else { stdout };

                if out.status.success() {
                    invalidate_git_cache(&dir);
                    crate::publish_global(crate::GlobalWireEvent::GitUpdated {
                        cwd: dir.to_string_lossy().to_string(),
                        fetch: false,
                    });
                    Json(serde_json::json!({
                        "success": true,
                        "message": combined.trim().to_string(),
                    }))
                    .into_response()
                } else {
                    json_error(StatusCode::BAD_REQUEST, combined.trim().to_string()).into_response()
                }
            }
            Err(e) => json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to push: {e}"),
            )
            .into_response(),
        }
    })
    .await
}

/// POST /git/pull
pub async fn git_pull(
    State(_state): State<AppState>,
    Json(req): Json<GitPullReq>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let dir = resolve_target_dir(req.cwd.as_deref());
        if !is_git_repo(&dir) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Target directory is not a Git repository",
            )
            .into_response();
        }

        let mut args = vec!["pull".to_string()];
        if let Some(r) = req.remote {
            args.push(r);
            if let Some(b) = req.branch {
                args.push(b);
            }
        }

        let output = git_cmd(&dir).args(&args).output();

        match output {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout).to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).to_string();
                let combined = if stdout.is_empty() { stderr } else { stdout };

                if out.status.success() {
                    Json(serde_json::json!({
                        "success": true,
                        "message": combined.trim().to_string(),
                    }))
                    .into_response()
                } else {
                    json_error(StatusCode::BAD_REQUEST, combined.trim().to_string()).into_response()
                }
            }
            Err(e) => json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to pull: {e}"),
            )
            .into_response(),
        }
    })
    .await
}

/// POST /git/fetch
pub async fn git_fetch(
    State(_state): State<AppState>,
    Json(req): Json<GitFetchReq>,
) -> impl IntoResponse {
    // 前置检查同样在 blocking 线程池完成，避免同步子进程阻塞 Tokio async worker
    let prep = tokio::task::spawn_blocking(
        move || -> Result<(PathBuf, Vec<String>), axum::response::Response> {
            let dir = resolve_target_dir(req.cwd.as_deref());
            if !is_git_repo(&dir) {
                return Err(json_error(
                    StatusCode::BAD_REQUEST,
                    "Target directory is not a Git repository",
                )
                .into_response());
            }

            // 检查是否有配置 remote。若无 remote（如纯本地 repo），直接返回 success，避免报错
            let remote_check = git_cmd(&dir).args(["remote"]).output();
            let has_remote = match remote_check {
                Ok(ref out) => {
                    out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty()
                }
                Err(_) => false,
            };
            if !has_remote {
                return Err(Json(serde_json::json!({
                    "success": true,
                    "message": "No remotes configured",
                    "has_remote": false,
                }))
                .into_response());
            }

            let mut args = vec!["fetch".to_string()];
            if let Some(r) = req.remote {
                let trimmed = r.trim().to_string();
                if !trimmed.is_empty() {
                    args.push(trimmed);
                } else {
                    args.push("origin".to_string());
                }
            } else {
                // 优先检查当前分支绑定的 remote，若无则默认 origin，若无 origin 再回退 --all，杜绝陈旧失效 remote 拖垮
                let current_branch_name = git_cmd(&dir)
                    .args(["rev-parse", "--abbrev-ref", "HEAD"])
                    .output()
                    .ok()
                    .and_then(|o| {
                        if o.status.success() {
                            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                            if s.is_empty() || s == "HEAD" {
                                None
                            } else {
                                Some(s)
                            }
                        } else {
                            None
                        }
                    });

                let tracking_remote = current_branch_name.as_ref().and_then(|b| {
                    git_cmd(&dir)
                        .args(["config", "--get", &format!("branch.{b}.remote")])
                        .output()
                        .ok()
                        .and_then(|o| {
                            if o.status.success() {
                                let r = String::from_utf8_lossy(&o.stdout).trim().to_string();
                                if r.is_empty() {
                                    None
                                } else {
                                    Some(r)
                                }
                            } else {
                                None
                            }
                        })
                });

                if let Some(r) = tracking_remote {
                    args.push(r);
                } else {
                    let has_origin = git_cmd(&dir)
                        .args(["remote", "get-url", "origin"])
                        .output()
                        .map(|o| o.status.success())
                        .unwrap_or(false);
                    if has_origin {
                        args.push("origin".to_string());
                    } else {
                        args.push("--all".to_string());
                    }
                }
            }

            if req.prune.unwrap_or(true) {
                args.push("--prune".to_string());
            }
            args.push("--tags".to_string());
            Ok((dir, args))
        },
    )
    .await;

    let (dir, args) = match prep {
        Ok(Ok(pair)) => pair,
        Ok(Err(early_resp)) => return early_resp,
        Err(join_err) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Git worker task failed: {join_err}"),
            )
            .into_response();
        }
    };

    // 异步执行并加上 20 秒超时控制，避免弱网、鉴权卡死
    let dir_clone = dir.clone();
    let fetch_task = tokio::task::spawn_blocking(move || git_cmd(&dir_clone).args(&args).output());

    match tokio::time::timeout(Duration::from_secs(20), fetch_task).await {
        Ok(Ok(Ok(out))) => {
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            let combined = if stdout.is_empty() { stderr } else { stdout };

            if out.status.success() {
                // Fetch 成功后，主动失效后端的 Graph 缓存和 Meta 缓存，确保后续请求能拿到最新上游提交
                invalidate_git_cache(&dir);
                crate::publish_global(crate::GlobalWireEvent::GitUpdated {
                    cwd: dir.to_string_lossy().to_string(),
                    fetch: false,
                });
                Json(serde_json::json!({
                    "success": true,
                    "message": combined.trim().to_string(),
                    "has_remote": true,
                }))
                .into_response()
            } else {
                json_error(StatusCode::BAD_REQUEST, combined.trim().to_string()).into_response()
            }
        }
        Ok(Ok(Err(e))) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to execute fetch: {e}"),
        )
        .into_response(),
        Ok(Err(join_err)) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Fetch task failed: {join_err}"),
        )
        .into_response(),
        Err(_) => json_error(
            StatusCode::GATEWAY_TIMEOUT,
            "Git fetch timed out after 20 seconds",
        )
        .into_response(),
    }
}

/// GET /git/working-diff
pub async fn get_git_working_diff(
    State(_state): State<AppState>,
    Query(q): Query<GitWorkingDiffQuery>,
) -> impl IntoResponse {
    run_blocking_git(move || {
        let dir = resolve_target_dir(q.cwd.as_deref());
        if !is_git_repo(&dir) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "Target directory is not a Git repository",
            )
            .into_response();
        }

        let file_path = q.path.trim();
        if file_path.is_empty() || file_path.starts_with('-') {
            return json_error(StatusCode::BAD_REQUEST, "Invalid file path").into_response();
        }

        let output = if q.staged == Some(true) {
            git_cmd(&dir)
                .args(["diff", "--cached", "--", file_path])
                .output()
        } else {
            // Try git diff first
            let diff_out = git_cmd(&dir).args(["diff", "--", file_path]).output();

            if let Ok(ref out) = diff_out {
                if out.status.success() && !out.stdout.is_empty() {
                    diff_out
                } else {
                    // If diff is empty, file might be untracked! Try diff against /dev/null
                    git_cmd(&dir)
                        .args(["diff", "--no-index", "/dev/null", file_path])
                        .output()
                }
            } else {
                diff_out
            }
        };

        match output {
            Ok(out) => {
                let diff = String::from_utf8_lossy(&out.stdout).to_string();
                Json(GitFileDiffResp {
                    hash: "working-tree".to_string(),
                    path: file_path.to_string(),
                    diff,
                })
                .into_response()
            }
            Err(e) => json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to get working diff: {e}"),
            )
            .into_response(),
        }
    })
    .await
}

#[cfg(test)]
mod discard_tests {
    use super::*;
    use std::fs;

    fn temp_repo() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().expect("temp parent");
        let repo = temp.path().join("repo");
        fs::create_dir(&repo).expect("create repo dir");
        let status = git_cmd(&repo)
            .args(["init", "--quiet"])
            .status()
            .expect("git init");
        assert!(status.success(), "git init must succeed");
        (temp, repo)
    }

    #[test]
    fn commit_diff_handles_root_rename_merge_and_errors() {
        let (_temp, repo) = temp_repo();
        let git = |args: &[&str]| {
            let output = git_cmd(&repo)
                .args(args)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        fs::write(
            repo.join(" old name.txt"),
            "one
two
three
",
        )
        .unwrap();
        fs::write(
            repo.join("other.txt"),
            "other
",
        )
        .unwrap();
        git(&["add", "--all"]);
        git(&["commit", "-m", "root"]);
        let root = git(&["rev-parse", "HEAD"]);
        let files = commit_files(&repo, &root).unwrap();
        assert_eq!(files.len(), 2);
        assert!(files
            .iter()
            .any(|(f, _)| f.path == " old name.txt" && f.additions == 3));
        assert!(String::from_utf8_lossy(
            &commit_diff_output(&repo, &root, "-p", &[" old name.txt"]).unwrap()
        )
        .contains("+one"));
        git(&["mv", "--", " old name.txt", "new name.txt"]);
        git(&["commit", "-m", "rename"]);
        let renamed = git(&["rev-parse", "HEAD"]);
        let files = commit_files(&repo, &renamed).unwrap();
        assert_eq!(files[0].0.path, "new name.txt");
        assert_eq!(files[0].0.status, "R");
        assert_eq!(files[0].1.as_deref(), Some(" old name.txt"));
        let diff =
            commit_diff_output(&repo, &renamed, "-p", &["new name.txt", " old name.txt"]).unwrap();
        assert!(String::from_utf8_lossy(&diff).contains("rename from"));
        assert!(commit_diff_output(&repo, "not-a-commit", "-p", &[]).is_err());
        assert!(commit_diff_output(&repo, &root, "-p", &["*"])
            .unwrap()
            .is_empty());
        let tree = git(&["rev-parse", &format!("{renamed}^{{tree}}")]);
        let merge = git(&[
            "commit-tree",
            &tree,
            "-p",
            &root,
            "-p",
            &renamed,
            "-m",
            "merge",
        ]);
        let files = commit_files(&repo, &merge).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0.status, "R");
        assert!(String::from_utf8_lossy(
            &commit_diff_output(&repo, &merge, "-p", &["new name.txt", " old name.txt"]).unwrap()
        )
        .contains("rename from"));
    }

    #[test]
    fn discard_untracked_rejects_parent_traversal_and_preserves_sibling() {
        let (temp, repo) = temp_repo();
        let outside = temp.path().join("outside.txt");
        fs::write(&outside, "sentinel").unwrap();

        let result = validated_repo_relative_path("../outside.txt")
            .and_then(|path| discard_untracked_path(&repo, &path));
        assert!(result.is_err());
        assert!(outside.exists());
        assert!(repo.exists());
    }

    #[test]
    fn discard_untracked_rejects_absolute_path_and_preserves_target() {
        let (temp, repo) = temp_repo();
        let outside = temp.path().join("outside.txt");
        fs::write(&outside, "sentinel").unwrap();

        let result = validated_repo_relative_path(outside.to_string_lossy().as_ref())
            .and_then(|path| discard_untracked_path(&repo, &path));
        assert!(result.is_err());
        assert!(outside.exists());
    }

    #[test]
    fn discard_untracked_removes_nested_relative_file() {
        let (_temp, repo) = temp_repo();
        let nested = repo.join("nested");
        fs::create_dir(&nested).unwrap();
        let file = nested.join("note.txt");
        fs::write(&file, "untracked").unwrap();

        let path = validated_repo_relative_path("nested/note.txt").unwrap();
        discard_untracked_path(&repo, &path).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn discard_untracked_removes_untracked_directory() {
        let (_temp, repo) = temp_repo();
        let directory = repo.join("scratch");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("nested.txt"), "untracked").unwrap();

        let path = validated_repo_relative_path("scratch").unwrap();
        discard_untracked_path(&repo, &path).unwrap();
        assert!(!directory.exists());
    }

    #[test]
    fn discard_untracked_refuses_git_known_file_even_if_client_claims_untracked() {
        let (_temp, repo) = temp_repo();
        let file = repo.join("tracked.txt");
        fs::write(&file, "tracked").unwrap();
        let status = git_cmd(&repo)
            .args(["add", "--", "tracked.txt"])
            .status()
            .expect("git add");
        assert!(status.success());

        let path = validated_repo_relative_path("tracked.txt").unwrap();
        let error = discard_untracked_path(&repo, &path).unwrap_err();
        assert!(error.contains("tracked"), "{error}");
        assert!(file.exists());
    }

    #[test]
    fn discard_untracked_refuses_tracked_directory_with_untracked_descendants() {
        let (_temp, repo) = temp_repo();
        let src = repo.join("src");
        fs::create_dir(&src).unwrap();
        let tracked = src.join("tracked.rs");
        let scratch = src.join("scratch.tmp");
        fs::write(&tracked, "tracked").unwrap();
        fs::write(&scratch, "scratch").unwrap();
        assert!(git_cmd(&repo)
            .args(["add", "--", "src/tracked.rs"])
            .status()
            .unwrap()
            .success());

        let path = validated_repo_relative_path("src").unwrap();
        let error = discard_untracked_path(&repo, &path).unwrap_err();
        assert!(error.contains("tracked"), "{error}");
        assert!(tracked.exists());
        assert!(
            scratch.exists(),
            "tracked parent must not authorize cleaning descendants"
        );
    }

    #[test]
    fn discard_untracked_treats_git_pathspec_magic_as_a_literal_path() {
        let (_temp, repo) = temp_repo();
        let first = repo.join("first.txt");
        let second = repo.join("second.txt");
        fs::write(&first, "one").unwrap();
        fs::write(&second, "two").unwrap();

        let magic = validated_repo_relative_path(":(glob)**").unwrap();
        assert!(discard_untracked_path(&repo, &magic).is_err());
        assert!(first.exists(), "literal pathspec must not clean first.txt");
        assert!(
            second.exists(),
            "literal pathspec must not clean second.txt"
        );
    }

    #[test]
    fn tracked_restore_treats_wildcards_as_literal_paths() {
        let (_temp, repo) = temp_repo();
        fs::write(repo.join("first.txt"), "base-one").unwrap();
        fs::write(repo.join("second.txt"), "base-two").unwrap();
        assert!(git_cmd(&repo)
            .args(["add", "--", "first.txt", "second.txt"])
            .status()
            .unwrap()
            .success());
        fs::write(repo.join("first.txt"), "changed-one").unwrap();
        fs::write(repo.join("second.txt"), "changed-two").unwrap();

        let output = git_cmd_literal_paths(&repo)
            .args(["restore", "--"])
            .arg("*")
            .output()
            .unwrap();
        assert!(!output.status.success(), "no literal '*' path should match");
        assert_eq!(
            fs::read_to_string(repo.join("first.txt")).unwrap(),
            "changed-one"
        );
        assert_eq!(
            fs::read_to_string(repo.join("second.txt")).unwrap(),
            "changed-two"
        );
    }

    #[test]
    fn discard_path_validator_accepts_nested_paths_and_rejects_dot() {
        assert_eq!(
            validated_repo_relative_path("./nested/file.txt").unwrap(),
            PathBuf::from("./nested/file.txt")
        );
        assert!(validated_repo_relative_path(".").is_err());
    }

    #[test]
    fn unquote_git_path_decodes_chinese_octal_escapes() {
        let raw =
            r#""\346\226\260\345\273\272 \346\226\207\346\234\254\346\226\207\346\241\243.txt""#;
        assert_eq!(unquote_git_path(raw), "新建 文本文档.txt");
        assert_eq!(unquote_git_path("normal.txt"), "normal.txt");
        assert_eq!(
            unquote_git_path(r#""file with spaces.txt""#),
            "file with spaces.txt"
        );
    }

    #[test]
    fn summarize_git_commit_output_strips_bulk_mode_lines() {
        let raw = "\
[beta 69e85680d] 文档清除和最新重构方向新增治理
 99 files changed, 2147 insertions(+), 31682 deletions(-)
 delete mode 100644 docs/architecture.md
 delete mode 100644 docs/plans/2026-07-23-windows-qr-rendering.md
 create mode 100644 docs/sqlite-storage-concurrency-migration-report-2026-11-19.md
";
        let summary = summarize_git_commit_output(raw);
        assert_eq!(summary.files_changed, Some(99));
        assert_eq!(summary.insertions, Some(2147));
        assert_eq!(summary.deletions, Some(31682));
        assert!(!summary.message.contains("delete mode"));
        assert!(!summary.message.contains("create mode"));
        assert!(!summary.message.contains("docs/architecture.md"));
        assert!(summary.message.contains("99 files changed"));
    }
}
