//! Background Git Platform Polling Engine.
//!
//! Provides proactive monitoring and automated PR reviews for local and enterprise
//! environments behind firewalls/NAT where incoming Webhooks cannot reach the daemon.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{
    ensure_fresh_github_app_token, get_all_bindings, get_platform_adapter, GitSyncMode,
    NormalizedGitEvent,
};
use crate::api_git_webhook::execute_git_workflow;
use crate::AppState;

/// 最大并发自动审查任务数，防止海啸审查耗尽守护进程与模型资源
const MAX_CONCURRENT_REVIEWS: usize = 2;
const MAX_PR_HEAD_SHAS_PER_REPO: usize = 512;
const STALE_REPO_TTL_SECS: u64 = 90 * 24 * 3600;

static REVIEW_SEMAPHORE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();

fn get_review_semaphore() -> &'static Arc<tokio::sync::Semaphore> {
    REVIEW_SEMAPHORE.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_REVIEWS)))
}

/// 内存心跳时间戳缓存 (repo -> timestamp)，避免每轮心跳轮询高频写盘磨损 I/O
static LAST_POLLED_CACHE: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();

fn get_last_polled_cache() -> &'static Mutex<HashMap<String, u64>> {
    LAST_POLLED_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 单个仓库的轮询同步状态
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RepoPollState {
    /// 上次轮询时间戳 (Unix 时间戳，秒)
    #[serde(default)]
    pub last_polled_at: u64,
    /// 是否已完成初次基线快照初始化（未初始化时仅记录现有 PR，不触发审查，避免海啸审查）
    #[serde(default)]
    pub initialized: bool,
    /// HTTP ETag 缓存标识，用于携带 If-None-Match 触发 HTTP 304 零配额消耗
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "last_etag",
        alias = "lastEtag"
    )]
    pub etag: Option<String>,
    /// 已审查或已知 PR 及其最后处理的 Head Commit SHA 映射 (pr_number -> head_sha)
    #[serde(default)]
    pub pr_head_shas: HashMap<u64, String>,
}

/// 全局轮询状态存储模型 (`~/.jeikcode/git-poll-state.json`)
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GitPollStateStore {
    #[serde(default)]
    pub repos: HashMap<String, RepoPollState>,
}

fn poll_state_file_path() -> PathBuf {
    jeikcode_config::Config::config_dir().join("git-poll-state.json")
}

static POLL_STATE_CACHE: OnceLock<Mutex<GitPollStateStore>> = OnceLock::new();

fn get_state_cache() -> &'static Mutex<GitPollStateStore> {
    POLL_STATE_CACHE.get_or_init(|| {
        let store = load_poll_state_from_disk();
        Mutex::new(store)
    })
}

fn load_poll_state_from_disk() -> GitPollStateStore {
    let path = poll_state_file_path();
    let bytes = match path.parent().and_then(|home| {
        jeikcode_capabilities::session::sqlite_kv_get_for_home(home, "git_poll", "state")
    }) {
        Some(Ok(Some(raw))) => Some(raw.into_bytes()),
        Some(Err(err)) => {
            tracing::warn!("[git_poll] failed to read poll state from kv_state: {err}");
            return GitPollStateStore::default();
        }
        Some(Ok(None)) | None => std::fs::read(&path).ok(),
    };
    let Some(bytes) = bytes else {
        return GitPollStateStore::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn prune_poll_state(store: &mut GitPollStateStore, now_secs: u64) {
    store.repos.retain(|_, repo| {
        if repo.last_polled_at == 0 {
            return true;
        }
        now_secs.saturating_sub(repo.last_polled_at) < STALE_REPO_TTL_SECS
    });
    for repo in store.repos.values_mut() {
        if repo.pr_head_shas.len() > MAX_PR_HEAD_SHAS_PER_REPO {
            let mut keys: Vec<u64> = repo.pr_head_shas.keys().copied().collect();
            keys.sort_unstable();
            let drop_count = keys.len() - MAX_PR_HEAD_SHAS_PER_REPO;
            for key in keys.into_iter().take(drop_count) {
                repo.pr_head_shas.remove(&key);
            }
        }
    }
}

fn save_poll_state_to_disk(store: &GitPollStateStore) {
    let path = poll_state_file_path();
    let mut snapshot = store.clone();
    prune_poll_state(&mut snapshot, current_epoch_secs());
    if let Ok(bytes) = serde_json::to_vec_pretty(&snapshot) {
        if let (Some(home), Ok(text)) = (path.parent(), std::str::from_utf8(&bytes)) {
            if let Some(res) = jeikcode_capabilities::session::sqlite_kv_set_for_home(
                home, "git_poll", "state", text,
            ) {
                if let Err(err) = res {
                    tracing::warn!(%err, "failed to persist git poll state to kv_state");
                }
                return;
            }
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_file_name(format!(".git-poll-state.{}.tmp", std::process::id()));
        if std::fs::write(&tmp, bytes).is_ok() {
            #[cfg(windows)]
            if std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::remove_file(&path);
                if std::fs::rename(&tmp, &path).is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
            }
            #[cfg(not(windows))]
            if std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// 当前系统时间戳 (秒)
fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 判定仓库是否已完成基线初始化
pub fn is_repo_initialized(repo: &str) -> bool {
    let normalized_repo = repo.trim().to_lowercase();
    let lock = get_state_cache().lock().unwrap_or_else(|p| p.into_inner());
    lock.repos
        .get(&normalized_repo)
        .map(|r| r.initialized)
        .unwrap_or(false)
}

/// 获取指定仓库当前缓存的 ETag
pub fn get_repo_etag(repo: &str) -> Option<String> {
    let normalized_repo = repo.trim().to_lowercase();
    let lock = get_state_cache().lock().unwrap_or_else(|p| p.into_inner());
    lock.repos
        .get(&normalized_repo)
        .and_then(|r| r.etag.clone())
}

/// 更新仓库 ETag 缓存（仅在 ETag 实际发生变动时持久化落盘）
pub fn update_repo_etag(repo: &str, new_etag: Option<String>) -> bool {
    let normalized_repo = repo.trim().to_lowercase();
    let normalized_etag = new_etag
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let mut lock = get_state_cache().lock().unwrap_or_else(|p| p.into_inner());
    let repo_state = lock
        .repos
        .entry(normalized_repo)
        .or_insert_with(RepoPollState::default);

    if repo_state.etag == normalized_etag {
        return false;
    }

    repo_state.etag = normalized_etag;
    save_poll_state_to_disk(&lock);
    true
}

/// 初次同步时对现有存量 PR 进行基线录入（纯登记 head_sha，不设置 ETag，严禁触发审查与发送 ACK）
pub fn seed_repo_baseline(repo: &str, events: &[NormalizedGitEvent]) {
    seed_repo_baseline_with_etag(repo, events, None);
}

/// 初次同步时对现有存量 PR 及 ETag 进行基线录入（纯登记 head_sha 与 etag，严禁触发审查）
pub fn seed_repo_baseline_with_etag(
    repo: &str,
    events: &[NormalizedGitEvent],
    etag: Option<String>,
) {
    let normalized_repo = repo.trim().to_lowercase();
    let mut lock = get_state_cache().lock().unwrap_or_else(|p| p.into_inner());
    let repo_state = lock
        .repos
        .entry(normalized_repo)
        .or_insert_with(RepoPollState::default);

    for ev in events {
        if let (Some(num), Some(ref sha)) = (ev.issue_or_pr_number, &ev.head_sha) {
            let s = sha.trim();
            if !s.is_empty() {
                repo_state.pr_head_shas.insert(num, s.to_string());
            }
        }
    }
    let normalized_etag = etag.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    repo_state.etag = normalized_etag;
    repo_state.initialized = true;
    save_poll_state_to_disk(&lock);
}

/// 原子更新仓库中活跃 PR 的 Head SHA 及 ETag（单次加锁 + 单次写盘），返回需要触发审查的事件列表。
/// 若接收到无 ETag 的 200 响应，显式清除先前的 ETag 缓存，防止跨端点绑定残留。
pub fn record_poll_results_atomic(
    repo: &str,
    events: &[NormalizedGitEvent],
    new_etag: Option<String>,
    auto_review_new_pr: bool,
) -> Vec<NormalizedGitEvent> {
    let normalized_repo = repo.trim().to_lowercase();
    let normalized_etag = new_etag
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let mut lock = get_state_cache().lock().unwrap_or_else(|p| p.into_inner());

    let repo_state = lock
        .repos
        .entry(normalized_repo)
        .or_insert_with(RepoPollState::default);

    let mut state_changed = false;

    // 1. 同步更新 ETag（若 200 响应未提供 ETag，显式清空旧 ETag 缓存）
    if repo_state.etag != normalized_etag {
        repo_state.etag = normalized_etag;
        state_changed = true;
    }

    // 2. 遍历 events，检查全新 PR 或 SHA 变动
    let mut events_to_review = Vec::new();

    for event in events {
        let (Some(pr_number), Some(ref head_sha)) = (event.issue_or_pr_number, &event.head_sha)
        else {
            continue;
        };
        let head_sha = head_sha.trim();
        if head_sha.is_empty() {
            continue;
        }

        let is_new_or_updated = match repo_state.pr_head_shas.get(&pr_number) {
            Some(existing) => existing != head_sha,
            None => true,
        };

        if is_new_or_updated {
            repo_state
                .pr_head_shas
                .insert(pr_number, head_sha.to_string());
            state_changed = true;

            if auto_review_new_pr {
                events_to_review.push(event.clone());
            }
        }
    }

    if !repo_state.initialized {
        repo_state.initialized = true;
        state_changed = true;
    }

    // 3. 仅在状态确实发生改变时执行单次落盘
    if state_changed {
        save_poll_state_to_disk(&lock);
    }

    events_to_review
}

/// 判定并记录 PR 是否有新提交变更（若检测到新 PR 或 SHA 变更则返回 true，并原子更新缓存）
pub fn check_and_update_pr_sha(repo: &str, pr_number: u64, head_sha: &str) -> bool {
    let normalized_repo = repo.trim().to_lowercase();
    let head_sha = head_sha.trim();
    if head_sha.is_empty() {
        return false;
    }

    let mut lock = get_state_cache().lock().unwrap_or_else(|p| p.into_inner());

    let repo_state = lock
        .repos
        .entry(normalized_repo)
        .or_insert_with(RepoPollState::default);

    if let Some(existing_sha) = repo_state.pr_head_shas.get(&pr_number) {
        if existing_sha == head_sha {
            // SHA 未发生任何改变，去重跳过
            return false;
        }
    }

    // 发现全新 PR 或新提交 Push 到该 PR
    repo_state
        .pr_head_shas
        .insert(pr_number, head_sha.to_string());
    repo_state.initialized = true;
    save_poll_state_to_disk(&lock);
    true
}

/// 标记仓库轮询时间（保存在内存中，避免高频写盘）
pub fn mark_repo_polled(repo: &str) {
    let normalized_repo = repo.trim().to_lowercase();
    let mut lock = get_last_polled_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    lock.insert(normalized_repo, current_epoch_secs());
}

/// 获取指定仓库上次轮询时间
pub fn get_repo_last_polled(repo: &str) -> u64 {
    let normalized_repo = repo.trim().to_lowercase();
    let lock = get_last_polled_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some(&ts) = lock.get(&normalized_repo) {
        return ts;
    }
    let state_lock = get_state_cache().lock().unwrap_or_else(|p| p.into_inner());
    state_lock
        .repos
        .get(&normalized_repo)
        .map(|r| r.last_polled_at)
        .unwrap_or(0)
}

/// 仓库故障退避与限流状态（内存缓存，防止频繁向故障/限流服务端发起无效请求）
#[derive(Debug, Clone, Default)]
pub struct RepoBackoffState {
    pub consecutive_failures: u32,
    pub backoff_until: u64,
}

static BACKOFF_CACHE: OnceLock<Mutex<HashMap<String, RepoBackoffState>>> = OnceLock::new();

fn get_backoff_cache() -> &'static Mutex<HashMap<String, RepoBackoffState>> {
    BACKOFF_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 获取指定仓库退避截止时间 (Unix 秒)
pub fn get_repo_backoff_until(repo: &str) -> u64 {
    let normalized = repo.trim().to_lowercase();
    let lock = get_backoff_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some(state) = lock.get(&normalized) {
        return state.backoff_until;
    }
    0
}

/// 记录成功轮询，清除退避与连续失败计数
pub fn record_poll_success(repo: &str) {
    let normalized = repo.trim().to_lowercase();
    let mut lock = get_backoff_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some(state) = lock.get_mut(&normalized) {
        state.consecutive_failures = 0;
        state.backoff_until = 0;
    }
}

/// 精确匹配错误信息中的 HTTP 状态码 token（防止误判形如 `org/repo-500` 或 `5000` 的标识符）
fn contains_status_token(msg: &str, code_str: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = msg[start..].find(code_str) {
        let actual_pos = start + pos;
        let end_pos = actual_pos + code_str.len();

        let prev_ok = if actual_pos == 0 {
            true
        } else {
            let prev_char = msg[..actual_pos].chars().next_back().unwrap();
            !prev_char.is_ascii_alphanumeric() && prev_char != '-' && prev_char != '_'
        };
        let next_ok = if end_pos == msg.len() {
            true
        } else {
            let next_char = msg[end_pos..].chars().next().unwrap();
            !next_char.is_ascii_alphanumeric() && next_char != '-' && next_char != '_'
        };

        if prev_ok && next_ok {
            return true;
        }
        start = end_pos;
    }
    false
}

/// 计算针对不同故障类型的退避时间与抖动 (秒)
pub fn calculate_backoff_delay_secs(
    consecutive_failures: u32,
    error_msg: &str,
    repo: &str,
    now: u64,
) -> u64 {
    let err_lower = error_msg.to_lowercase();

    // 1. 优先提取 Retry-After / retry-after 标头建议的秒数
    if let Some(pos) = err_lower.find("retry-after") {
        let slice = &err_lower[pos..];
        let digits: String = slice
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(secs) = digits.parse::<u64>() {
            if secs > 0 {
                let jitter = compute_jitter(repo, now, 5);
                return (secs + jitter).clamp(5, 3600);
            }
        }
    }

    // 2. HTTP 429 Too Many Requests (限流)
    let is_rate_limit = contains_status_token(&err_lower, "429")
        || err_lower.contains("too many requests")
        || err_lower.contains("rate limit");
    if is_rate_limit {
        let exp_step = consecutive_failures.saturating_sub(1).min(4);
        let base = 60u64.saturating_mul(1 << exp_step).min(900);
        let jitter = compute_jitter(repo, now, 15);
        return base + jitter;
    }

    // 3. 5xx 服务端故障 (500, 502, 503, 504, Server Error)
    let is_server_error = contains_status_token(&err_lower, "500")
        || contains_status_token(&err_lower, "502")
        || contains_status_token(&err_lower, "503")
        || contains_status_token(&err_lower, "504")
        || err_lower.contains("server error")
        || err_lower.contains("bad gateway")
        || err_lower.contains("gateway timeout");
    if is_server_error {
        let exp_step = consecutive_failures.saturating_sub(1).min(4);
        let base = 30u64.saturating_mul(1 << exp_step).min(600);
        let jitter = compute_jitter(repo, now, 10);
        return base + jitter;
    }

    // 4. 常规网络抖动 / 超时
    let exp_step = consecutive_failures.saturating_sub(1).min(3);
    let base = 15u64.saturating_mul(1 << exp_step).min(180);
    let jitter = compute_jitter(repo, now, 5);
    base + jitter
}

/// 轻量级非加密散列抖动计算（避免引入 rand 外部依赖）
fn compute_jitter(repo: &str, now: u64, max_jitter: u64) -> u64 {
    if max_jitter == 0 {
        return 0;
    }
    let mut hash: u64 = 0x811c9dc5;
    for b in repo.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x01000193);
    }
    hash ^= now;
    hash = hash.wrapping_mul(0x01000193);
    hash % (max_jitter + 1)
}

/// 记录轮询失败，返回本次退避秒数
pub fn record_poll_failure(repo: &str, error_msg: &str) -> u64 {
    let normalized = repo.trim().to_lowercase();
    let now = current_epoch_secs();
    let mut lock = get_backoff_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let state = lock
        .entry(normalized.clone())
        .or_insert_with(RepoBackoffState::default);
    state.consecutive_failures = state.consecutive_failures.saturating_add(1);
    let delay =
        calculate_backoff_delay_secs(state.consecutive_failures, error_msg, &normalized, now);
    state.backoff_until = now.saturating_add(delay);
    delay
}

/// 单次轮询工作周期
pub async fn poll_cycle_tick(state: &AppState) {
    let bindings = get_all_bindings();
    let now = current_epoch_secs();

    for mut config in bindings {
        // 仅处理配置为主动轮询模式且已启用的绑定，且必须为合法的 GitHub App 模式
        if !config.enabled
            || config.sync_mode != GitSyncMode::Polling
            || !config.is_github_app_mode()
        {
            continue;
        }

        let repo = config.repo_identifier.trim();
        if repo.is_empty() {
            continue;
        }

        // 检查是否处于限流或故障退避冷却期 (Target 3: Backoff & Jitter Defense)
        let backoff_until = get_repo_backoff_until(repo);
        if now < backoff_until {
            tracing::debug!(
                "[git_polling] Repo `{repo}` is in rate-limit/backoff cooling until {backoff_until} (remaining: {}s); skipping tick",
                backoff_until.saturating_sub(now)
            );
            continue;
        }

        // 检查轮询间隔 (默认 60 秒，最小防抖 10 秒)
        let interval = (config.polling.interval_seconds as u64).max(10);
        let last_polled = get_repo_last_polled(repo);
        if now.saturating_sub(last_polled) < interval {
            continue;
        }

        // 确保 GitHub App 安装令牌新鲜有效：纯轮询（NAT / 无 Webhook 穿透）场景下安装令牌约 1 小时过期，
        // 若不主动换发，长跑守护进程会在过期后持续 401 直至重启。令牌仍在有效期时该调用为纯内存判断。
        // 移至 repo 空校验、限流退避判断与轮询间隔判定之后，确保冷却期内不发起无谓换签 HTTP 请求。
        config.access_token = ensure_fresh_github_app_token(&config).await;

        // 标记本次开始轮询时间
        mark_repo_polled(repo);

        let adapter = get_platform_adapter(&config.channel);
        let custom_api_base = if config.custom_api_base.trim().is_empty() {
            None
        } else {
            Some(config.custom_api_base.as_str())
        };

        let cached_etag = get_repo_etag(repo);

        tracing::debug!(
            "[git_polling] Polling open PRs for `{repo}` on platform `{}` (ETag: {:?})",
            adapter.platform_id(),
            cached_etag
        );

        match adapter
            .fetch_active_pull_requests_with_etag(
                &config.access_token,
                custom_api_base,
                repo,
                cached_etag.as_deref(),
            )
            .await
        {
            Ok(output) => {
                // 成功通信：重置退避状态
                record_poll_success(repo);

                if output.not_modified {
                    if !is_repo_initialized(repo) {
                        tracing::warn!(
                            "[git_polling] Uninitialized repository `{repo}` received unexpected 304 Not Modified; skipping baseline seed and clearing ETag."
                        );
                        update_repo_etag(repo, None);
                        continue;
                    }

                    // 若平台在 304 响应中提供了刷新/轮换的 ETag，确保同步更新持久化
                    if let Some(ref new_etag) = output.etag {
                        update_repo_etag(repo, Some(new_etag.clone()));
                    }
                    tracing::debug!(
                        "[git_polling] Repository `{repo}` returned HTTP 304 Not Modified. Zero quota deduction, preserving existing state."
                    );
                    continue;
                }

                let events = output.events;

                // 基线初始化检查：若该仓库首次接入轮询，仅对存量 PR 录入基线快照，严禁触发海啸审查
                if !is_repo_initialized(repo) {
                    let total = events.len();
                    seed_repo_baseline_with_etag(repo, &events, output.etag);
                    tracing::info!(
                        "[git_polling] Initialized baseline for `{repo}` with {total} existing open PR(s). No reviews triggered during initial sync."
                    );
                    continue;
                }

                // 仓库已初始化：原子更新 PR Head SHAs 与 ETag，单次加锁并持久化落盘
                let events_to_review = record_poll_results_atomic(
                    repo,
                    &events,
                    output.etag,
                    config.auto_review_new_pr,
                );

                for event in events_to_review {
                    let Some(pr_number) = event.issue_or_pr_number else {
                        continue;
                    };
                    let Some(ref head_sha) = event.head_sha else {
                        continue;
                    };

                    tracing::info!(
                        "[git_polling] Detected new/updated PR #{pr_number} in `{repo}` (SHA: {head_sha}). Dispatching review workflow."
                    );
                    let state_clone = state.clone();
                    let adapter_clone = adapter.clone();
                    let config_clone = config.clone();
                    let sem = get_review_semaphore().clone();
                    tokio::spawn(async move {
                        let _permit = sem.acquire_owned().await.expect("semaphore open");
                        if let Err(e) =
                            execute_git_workflow(state_clone, adapter_clone, config_clone, event)
                                .await
                        {
                            tracing::error!("[git_polling] Automated review execution failed: {e}");
                        }
                    });
                }
            }
            Err(e) => {
                let backoff_secs = record_poll_failure(repo, &e);
                tracing::warn!(
                    "[git_polling] Failed to fetch open PRs for `{repo}`: {e} (rate-limit backoff: {backoff_secs}s)"
                );
            }
        }
    }
}

/// 启动全局后台 Git 轮询引擎守护任务
pub fn start_git_polling_engine(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        tracing::info!(
            "[git_polling] Background Git PR Polling Engine started (interval tick: 15s)"
        );
        // 初始启动等待 5 秒，让 HTTP 监听就绪
        tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;

        loop {
            poll_cycle_tick(&state).await;
            tokio::time::sleep(tokio::time::Duration::from_secs(15)).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_adapter::{GitEventKind, GitUserMeta};

    #[test]
    #[serial_test::serial]
    fn test_poll_state_deduplication_logic() {
        let test_repo = "test-owner/test-repo-poll";
        let pr_num = 101;
        let sha1 = "1111111111111111111111111111111111111111";
        let sha2 = "2222222222222222222222222222222222222222";

        // 1. 首次发现 PR 101 -> 返回 true
        assert!(check_and_update_pr_sha(test_repo, pr_num, sha1));

        // 2. 相同 SHA 再次轮询 -> 返回 false (防重复审查去重)
        assert!(!check_and_update_pr_sha(test_repo, pr_num, sha1));

        // 3. 开发者 push 了新 commit (SHA 变动) -> 返回 true (触发增量审查)
        assert!(check_and_update_pr_sha(test_repo, pr_num, sha2));

        // 4. 新 SHA 再次轮询 -> 返回 false
        assert!(!check_and_update_pr_sha(test_repo, pr_num, sha2));

        // 5. 空 SHA 过滤 -> 返回 false
        assert!(!check_and_update_pr_sha(test_repo, pr_num, "   "));
    }

    #[test]
    #[serial_test::serial]
    fn test_baseline_seeding_prevents_thundering_herd() {
        let test_repo = "test-owner/test-baseline-repo";
        assert!(!is_repo_initialized(test_repo));

        // 构造存量已有的 2 个 open PR
        let events = vec![
            NormalizedGitEvent {
                platform: "github".to_string(),
                event_kind: GitEventKind::PullRequestOpened,
                repo_full_name: test_repo.to_string(),
                is_pull_request: true,
                issue_or_pr_number: Some(10),
                sender: GitUserMeta::default(),
                commit_author: None,
                title: Some("PR 10".into()),
                body_text: None,
                comment_id: None,
                head_sha: Some("sha-10-initial".into()),
                base_branch: None,
                head_branch: None,
                html_url: None,
                raw_payload: serde_json::Value::Null,
            },
            NormalizedGitEvent {
                platform: "github".to_string(),
                event_kind: GitEventKind::PullRequestOpened,
                repo_full_name: test_repo.to_string(),
                is_pull_request: true,
                issue_or_pr_number: Some(20),
                sender: GitUserMeta::default(),
                commit_author: None,
                title: Some("PR 20".into()),
                body_text: None,
                comment_id: None,
                head_sha: Some("sha-20-initial".into()),
                base_branch: None,
                head_branch: None,
                html_url: None,
                raw_payload: serde_json::Value::Null,
            },
        ];

        // 首次录入基线
        seed_repo_baseline(test_repo, &events);
        assert!(is_repo_initialized(test_repo));

        // 检查存量 PR 已记录，相同 SHA 轮询不会判定为 new/updated (避免海啸审查)
        assert!(!check_and_update_pr_sha(test_repo, 10, "sha-10-initial"));
        assert!(!check_and_update_pr_sha(test_repo, 20, "sha-20-initial"));

        // 后续周期中，存量 PR 产生新 commit -> 判定为更新
        assert!(check_and_update_pr_sha(test_repo, 10, "sha-10-updated"));

        // 全新 PR 30 -> 判定为新 PR
        assert!(check_and_update_pr_sha(test_repo, 30, "sha-30-new"));
    }

    #[test]
    #[serial_test::serial]
    fn test_in_memory_heartbeat_updates() {
        let test_repo = "test-owner/test-heartbeat-repo";
        mark_repo_polled(test_repo);
        let ts = get_repo_last_polled(test_repo);
        assert!(ts > 0);
    }

    #[test]
    #[serial_test::serial]
    fn test_repo_poll_state_etag_serialization_and_aliases() {
        let repo = "test-owner/test-etag-serialization";

        // 1. Deserialization with "etag"
        let json1 = r#"{"last_polled_at":12345,"initialized":true,"etag":"tag-v1"}"#;
        let state1: RepoPollState = serde_json::from_str(json1).unwrap();
        assert_eq!(state1.etag.as_deref(), Some("tag-v1"));

        // 2. Deserialization with alias "last_etag"
        let json2 = r#"{"last_polled_at":12345,"initialized":true,"last_etag":"tag-v2"}"#;
        let state2: RepoPollState = serde_json::from_str(json2).unwrap();
        assert_eq!(state2.etag.as_deref(), Some("tag-v2"));

        // 3. Deserialization with alias "lastEtag"
        let json3 = r#"{"last_polled_at":12345,"initialized":true,"lastEtag":"tag-v3"}"#;
        let state3: RepoPollState = serde_json::from_str(json3).unwrap();
        assert_eq!(state3.etag.as_deref(), Some("tag-v3"));

        // 4. Update and query helper
        assert_eq!(get_repo_etag(repo), None);
        assert!(update_repo_etag(repo, Some("tag-v1".to_string())));
        assert_eq!(get_repo_etag(repo).as_deref(), Some("tag-v1"));

        // Same ETag update should return false (no unnecessary disk write)
        assert!(!update_repo_etag(repo, Some("tag-v1".to_string())));

        // Changing ETag should return true
        assert!(update_repo_etag(repo, Some("tag-v2".to_string())));
        assert_eq!(get_repo_etag(repo).as_deref(), Some("tag-v2"));

        // Whitespace/empty ETag should normalize to None
        assert!(update_repo_etag(repo, Some("   ".to_string())));
        assert_eq!(get_repo_etag(repo), None);
        assert!(!update_repo_etag(repo, None));
    }

    #[test]
    #[serial_test::serial]
    fn test_baseline_seeding_stores_initial_etag() {
        let test_repo = "test-owner/test-baseline-etag-repo";
        assert!(!is_repo_initialized(test_repo));

        let events = vec![NormalizedGitEvent {
            platform: "github".to_string(),
            event_kind: GitEventKind::PullRequestOpened,
            repo_full_name: test_repo.to_string(),
            is_pull_request: true,
            issue_or_pr_number: Some(99),
            sender: GitUserMeta::default(),
            commit_author: None,
            title: Some("PR 99".into()),
            body_text: None,
            comment_id: None,
            head_sha: Some("sha-99-init".into()),
            base_branch: None,
            head_branch: None,
            html_url: None,
            raw_payload: serde_json::Value::Null,
        }];

        seed_repo_baseline_with_etag(test_repo, &events, Some("init-etag-99".to_string()));
        assert!(is_repo_initialized(test_repo));
        assert_eq!(get_repo_etag(test_repo).as_deref(), Some("init-etag-99"));
        assert!(!check_and_update_pr_sha(test_repo, 99, "sha-99-init"));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_poll_cycle_tick_304_cache_hit_preserves_state() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server");
        let addr = listener.local_addr().expect("mock addr");
        let api_base = format!("http://127.0.0.1:{}", addr.port());

        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();

        // Mock server returns:
        // Cycle 1: HTTP 304 on uninitialized repo -> should clear ETag and skip baseline seeding
        // Cycle 2: HTTP 304 with existing ETag -> preserves state
        // Cycle 3: HTTP 304 with rotated ETag -> updates cached ETag
        let server_task = tokio::spawn(async move {
            let mut cycle = 0;
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    res = listener.accept() => {
                        let Ok((mut stream, _)) = res else { break; };
                        let mut buf = [0u8; 4096];
                        let _ = stream.read(&mut buf).await;
                        cycle += 1;
                        let resp = if cycle == 1 {
                            "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\n\r\n".to_string()
                        } else if cycle == 2 {
                            "HTTP/1.1 304 Not Modified\r\nETag: W/\"304-tag\"\r\nContent-Length: 0\r\n\r\n".to_string()
                        } else {
                            "HTTP/1.1 304 Not Modified\r\nETag: W/\"rotated-etag-v2\"\r\nContent-Length: 0\r\n\r\n".to_string()
                        };
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                }
            }
        });

        let repo = "test-owner/test-304-repo";
        let project = "test-304-project";

        // Give uninitialized repo an unexpected lingering ETag
        update_repo_etag(repo, Some("unexpected-etag".to_string()));
        assert!(!is_repo_initialized(repo));

        let mut binding: crate::git_adapter::GitAdapterConfig =
            serde_json::from_str(r#"{"channel":"github","enabled":true,"syncMode":"polling"}"#)
                .unwrap();
        binding.project_hash = project.to_string();
        binding.repo_identifier = repo.to_string();
        binding.custom_api_base = api_base;
        binding.polling.interval_seconds = 10;
        // GitHub App mode parameters to satisfy is_github_app_mode()
        binding.github_app_id = Some("12345".to_string());
        binding.github_app_private_key = Some("test-key".to_string());
        crate::git_adapter::save_binding(binding);

        let home = crate::tests::ScopedChatHome::new();
        let state = crate::tests::chat_test_state(&home);

        // 1. First tick on uninitialized repo: receives 304 -> skips baseline seed and clears lingering ETag
        poll_cycle_tick(&state).await;
        assert!(!is_repo_initialized(repo));
        assert_eq!(get_repo_etag(repo), None);

        // 2. Clear last polled timestamp and pre-seed baseline
        {
            let mut lock = get_last_polled_cache()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            lock.remove(&repo.to_lowercase());
        }
        update_repo_etag(repo, Some("W/\"304-tag\"".to_string()));
        check_and_update_pr_sha(repo, 1, "sha-existing-1");
        assert!(is_repo_initialized(repo));

        // 3. Second tick: Returns 304 with same ETag -> Preserves state, no review triggered
        poll_cycle_tick(&state).await;
        assert_eq!(get_repo_etag(repo).as_deref(), Some("W/\"304-tag\""));
        assert!(!check_and_update_pr_sha(repo, 1, "sha-existing-1"));
        assert!(get_repo_last_polled(repo) > 0);

        // 4. Clear last polled timestamp to allow third tick immediately
        {
            let mut lock = get_last_polled_cache()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            lock.remove(&repo.to_lowercase());
        }

        // Third tick: Platform returns 304 with rotated ETag -> updates cached ETag
        poll_cycle_tick(&state).await;
        assert_eq!(
            get_repo_etag(repo).as_deref(),
            Some("W/\"rotated-etag-v2\"")
        );
        assert!(!check_and_update_pr_sha(repo, 1, "sha-existing-1"));

        crate::git_adapter::disable_binding_for_project(project);
        let _ = shutdown_tx.send(());
        let _ = server_task.await;
    }

    #[test]
    #[serial_test::serial]
    fn test_record_poll_results_atomic_persists_etag_and_shas_together() {
        let repo = "test-owner/test-atomic-persistence";
        assert_eq!(get_repo_etag(repo), None);

        let event1 = NormalizedGitEvent {
            platform: "github".to_string(),
            event_kind: GitEventKind::PullRequestOpened,
            repo_full_name: repo.to_string(),
            is_pull_request: true,
            issue_or_pr_number: Some(101),
            sender: GitUserMeta::default(),
            commit_author: None,
            title: Some("PR 101".into()),
            body_text: None,
            comment_id: None,
            head_sha: Some("sha-101-v1".into()),
            base_branch: None,
            head_branch: None,
            html_url: None,
            raw_payload: serde_json::Value::Null,
        };
        let event2 = NormalizedGitEvent {
            platform: "github".to_string(),
            event_kind: GitEventKind::PullRequestOpened,
            repo_full_name: repo.to_string(),
            is_pull_request: true,
            issue_or_pr_number: Some(102),
            sender: GitUserMeta::default(),
            commit_author: None,
            title: Some("PR 102".into()),
            body_text: None,
            comment_id: None,
            head_sha: Some("sha-102-v1".into()),
            base_branch: None,
            head_branch: None,
            html_url: None,
            raw_payload: serde_json::Value::Null,
        };

        // 1. Initial atomic recording with auto_review_new_pr = true
        let to_review = record_poll_results_atomic(
            repo,
            &[event1.clone(), event2.clone()],
            Some("etag-v1".to_string()),
            true,
        );
        assert_eq!(to_review.len(), 2);
        assert_eq!(get_repo_etag(repo).as_deref(), Some("etag-v1"));
        assert!(is_repo_initialized(repo));

        // SHA deduplication: both SHAs are now recorded
        assert!(!check_and_update_pr_sha(repo, 101, "sha-101-v1"));
        assert!(!check_and_update_pr_sha(repo, 102, "sha-102-v1"));

        // 2. Subsequent poll with no new PRs and same ETag returns 0 to_review
        let to_review_repeat = record_poll_results_atomic(
            repo,
            &[event1.clone(), event2.clone()],
            Some("etag-v1".to_string()),
            true,
        );
        assert_eq!(to_review_repeat.len(), 0);
        assert_eq!(get_repo_etag(repo).as_deref(), Some("etag-v1"));

        // 3. New commit on PR 101 with auto_review_new_pr = false
        let mut event1_updated = event1.clone();
        event1_updated.head_sha = Some("sha-101-v2".into());
        let to_review_disabled = record_poll_results_atomic(
            repo,
            &[event1_updated.clone()],
            Some("etag-v2".to_string()),
            false,
        );
        // Returns 0 events to review because review is disabled, but updates head_sha
        assert_eq!(to_review_disabled.len(), 0);
        assert_eq!(get_repo_etag(repo).as_deref(), Some("etag-v2"));
        assert!(!check_and_update_pr_sha(repo, 101, "sha-101-v2"));
    }

    #[test]
    #[serial_test::serial]
    fn test_record_poll_results_atomic_clears_etag_on_200_without_etag() {
        let repo = "test-owner/test-clear-etag-repo";

        // Seed with initial ETag
        update_repo_etag(repo, Some("lingering-etag".to_string()));
        assert_eq!(get_repo_etag(repo).as_deref(), Some("lingering-etag"));

        // 200 response with None ETag explicitly clears the cached ETag
        let _ = record_poll_results_atomic(repo, &[], None, true);
        assert_eq!(get_repo_etag(repo), None);

        // Also verify whitespace-only ETag clears it
        update_repo_etag(repo, Some("lingering-etag-2".to_string()));
        let _ = record_poll_results_atomic(repo, &[], Some("   ".to_string()), true);
        assert_eq!(get_repo_etag(repo), None);
    }

    #[test]
    fn test_backoff_utf8_char_boundary_safety() {
        let repo = "owner/repo";
        let now = 1_000_000;
        // \u{212A} is Kelvin sign 'K' (3 bytes: \xe2\x84\xaa), which lowercases to 1-byte 'k'.
        // If byte indexing is mismatched between lowercased string and raw string, this would panic.
        let msg = "\u{212A} error: retry-after: 45s (please wait)";
        let delay = calculate_backoff_delay_secs(1, msg, repo, now);
        assert!((45..=50).contains(&delay), "delay was {delay}");
    }

    #[test]
    fn test_contains_status_token_and_boundary_checks() {
        // Exact tokens with standard separators
        assert!(contains_status_token(
            "request failed (429): too many requests",
            "429"
        ));
        assert!(contains_status_token(
            "status: 500 internal server error",
            "500"
        ));
        assert!(contains_status_token("gateway 502 returned", "502"));
        assert!(contains_status_token("503", "503"));

        // Must NOT match substrings in repository names, hyphens, or larger numbers
        assert!(!contains_status_token("org/repo-500 failed", "500"));
        assert!(!contains_status_token("project_500_test", "500"));
        assert!(!contains_status_token("error code 5000", "500"));
        assert!(!contains_status_token("4290 entries returned", "429"));

        // Verification of calculate_backoff_delay_secs against repo name false-positives
        let repo = "my-team/repo-500";
        let now = 1_000_000;
        // Normal network error mentioning repo name repo-500 should use standard network backoff (base 15s) rather than 5xx backoff (base 30s)
        let delay = calculate_backoff_delay_secs(1, "connection reset for repo-500", repo, now);
        assert!((15..=20).contains(&delay), "delay was {delay}");
    }
}
