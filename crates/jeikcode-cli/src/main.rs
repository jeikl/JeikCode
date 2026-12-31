mod alloc_prof;

#[global_allocator]
static GLOBAL: alloc_prof::TrackingAllocator = alloc_prof::TrackingAllocator;

#[cfg(target_os = "windows")]
const MI_OPTION_EAGER_COMMIT: core::ffi::c_int = 3;
#[cfg(target_os = "windows")]
const MI_OPTION_ABANDONED_PAGE_PURGE: core::ffi::c_int = 12;
#[cfg(target_os = "windows")]
const MI_OPTION_PURGE_DELAY: core::ffi::c_int = 15;
#[cfg(target_os = "windows")]
const MI_OPTION_MAX_SEGMENT_RECLAIM: core::ffi::c_int = 21;
#[cfg(target_os = "windows")]
const MI_OPTION_ARENA_PURGE_MULT: core::ffi::c_int = 24;

#[cfg(target_os = "windows")]
fn configure_mimalloc_defaults() {
    if alloc_prof::is_system_allocator() {
        return;
    }
    extern "C" {
        fn mi_option_set_default(option: core::ffi::c_int, value: core::ffi::c_long);
    }
    // Use `set_default` so explicit user `MIMALLOC_*` env vars always win.
    // Disable eager full-segment commits, immediately purge abandoned thread
    // segments, allow reclaiming up to 100% of abandoned segments on collect,
    // and drop the 10x arena purge delay multiplier while keeping `purge_delay`
    // at 10 ms to avoid immediate commit/decommit thrashing.
    unsafe {
        mi_option_set_default(MI_OPTION_EAGER_COMMIT, 0);
        mi_option_set_default(MI_OPTION_ABANDONED_PAGE_PURGE, 1);
        mi_option_set_default(MI_OPTION_MAX_SEGMENT_RECLAIM, 100);
        mi_option_set_default(MI_OPTION_ARENA_PURGE_MULT, 1);
    }
}

#[cfg(target_os = "windows")]
fn mimalloc_collect(force: bool) {
    if alloc_prof::is_system_allocator() {
        return;
    }
    extern "C" {
        fn mi_collect(force: bool);
    }
    unsafe {
        mi_collect(force);
    }
}

#[cfg(target_os = "windows")]
fn mimalloc_commit_bytes() -> u64 {
    if alloc_prof::is_system_allocator() {
        return 0;
    }
    extern "C" {
        fn mi_process_info(
            elapsed_msecs: *mut usize,
            user_msecs: *mut usize,
            system_msecs: *mut usize,
            current_rss: *mut usize,
            peak_rss: *mut usize,
            current_commit: *mut usize,
            peak_commit: *mut usize,
            page_faults: *mut usize,
        );
    }
    let (
        mut elapsed,
        mut user,
        mut sys,
        mut rss,
        mut peak_rss,
        mut commit,
        mut peak_commit,
        mut faults,
    ) = (
        0usize, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize,
    );
    unsafe {
        mi_process_info(
            &mut elapsed,
            &mut user,
            &mut sys,
            &mut rss,
            &mut peak_rss,
            &mut commit,
            &mut peak_commit,
            &mut faults,
        );
    }
    commit as u64
}

#[cfg(target_os = "windows")]
fn mimalloc_stats_json() -> serde_json::Value {
    type MiOutputFun =
        Option<unsafe extern "C" fn(msg: *const core::ffi::c_char, arg: *mut core::ffi::c_void)>;
    extern "C" {
        fn mi_option_get(option: core::ffi::c_int) -> core::ffi::c_long;
        fn mi_process_info(
            elapsed_msecs: *mut usize,
            user_msecs: *mut usize,
            system_msecs: *mut usize,
            current_rss: *mut usize,
            peak_rss: *mut usize,
            current_commit: *mut usize,
            peak_commit: *mut usize,
            page_faults: *mut usize,
        );
        fn mi_stats_print_out(out: MiOutputFun, arg: *mut core::ffi::c_void);
    }
    unsafe extern "C" fn collect_output(
        msg: *const core::ffi::c_char,
        arg: *mut core::ffi::c_void,
    ) {
        if msg.is_null() || arg.is_null() {
            return;
        }
        let buf = &mut *(arg as *mut String);
        if buf.len() >= 4096 {
            return;
        }
        let c_str = core::ffi::CStr::from_ptr(msg);
        if let Ok(s) = c_str.to_str() {
            let remaining = 4096usize.saturating_sub(buf.len());
            let take = s.len().min(remaining);
            let mut end = take;
            while end > 0 && !s.is_char_boundary(end) {
                end -= 1;
            }
            buf.push_str(&s[..end]);
        }
    }

    let (
        mut elapsed,
        mut user,
        mut sys,
        mut rss,
        mut peak_rss,
        mut commit,
        mut peak_commit,
        mut faults,
    ) = (
        0usize, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize,
    );
    let mut raw = String::new();
    unsafe {
        mi_process_info(
            &mut elapsed,
            &mut user,
            &mut sys,
            &mut rss,
            &mut peak_rss,
            &mut commit,
            &mut peak_commit,
            &mut faults,
        );
        mi_stats_print_out(
            Some(collect_output),
            (&mut raw as *mut String).cast::<core::ffi::c_void>(),
        );
    }
    let stats_lines: Vec<String> = raw
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .take(36)
        .map(ToOwned::to_owned)
        .collect();
    let (abandoned_page_purge, purge_delay_ms, arena_purge_mult) = unsafe {
        (
            mi_option_get(MI_OPTION_ABANDONED_PAGE_PURGE),
            mi_option_get(MI_OPTION_PURGE_DELAY),
            mi_option_get(MI_OPTION_ARENA_PURGE_MULT),
        )
    };
    serde_json::json!({
        "allocator": "mimalloc",
        "options": {
            "abandoned_page_purge": abandoned_page_purge,
            "purge_delay_ms": purge_delay_ms,
            "arena_purge_mult": arena_purge_mult,
        },
        "elapsed_ms": elapsed,
        "user_ms": user,
        "system_ms": sys,
        "current_rss_bytes": rss,
        "peak_rss_bytes": peak_rss,
        "current_commit_bytes": commit,
        "peak_commit_bytes": peak_commit,
        "page_faults": faults,
        "stats_lines": stats_lines,
    })
}

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use clap_complete::Shell;

mod schedule_cmd;
mod schedule_os;
mod server_cmd;
mod storage_cmd;
mod vision;
use jeikcode::uninstall;

// Redirect JEIKCODE_HOME to a throwaway temp dir before any test in this binary
// runs, so unit tests never persist into the developer's real `~/.jeikcode`.
// Tests that set their own JEIKCODE_HOME still win (isolate_home is a no-op when
// the var is already set).
#[cfg(test)]
#[ctor::ctor]
fn _isolate_jeikcode_home() {
    jeikcode_kernel::test_support::isolate_home();
}

use jeikcode_capabilities::mcp::{
    load_all_mcp_configs, load_mcp_config, login_mcp_oauth,
    merge_http_mcp_server_with_options_into_json_file, merge_http_oauth_mcp_server_into_json_file,
    merge_stdio_mcp_server_with_options_into_json_file, read_raw_servers,
    remove_mcp_server_from_json_file, McpHttpAuthConfig, McpOAuthLoginOptions, McpTokenStore,
    McpTransportConfig,
};
use jeikcode_config::config::Config;

use jeikcode_auth as auth;

/// Set to `true` at the start of `run_headless` so the panic hook and the
/// top-level error handler can skip TUI cleanup. In headless mode raw mode
/// was never enabled, so calling `disable_raw_mode` would be a wasted ioctl
/// and on Windows can panic if the console handle isn't a real TTY.
static HEADLESS_MODE: AtomicBool = AtomicBool::new(false);

/// Restore terminal state if (and only if) we ever entered TUI mode.
/// No-op in headless mode — see [`HEADLESS_MODE`].
///
/// TUI mode (v4.23.2+) runs entirely in the primary screen via the
/// append-only RetainedRenderer — we never emit `\x1b[?1049h`, so there
/// is no `LeaveAlternateScreen` counterpart to issue here.
///
/// On the GRACEFUL path mouse mode, cursor visibility, autowrap, DECSTBM
/// and the Kitty keyboard protocol are restored by `RetainedRenderer` /
/// `TerminalGuard` Drops. But the release profile sets `panic = "abort"`,
/// so on a crash NO destructor unwinds and none of those Drops run —
/// this hook is the only cleanup that executes. Disabling raw mode alone
/// left the Kitty protocol armed, so the parent shell echoed every
/// post-crash keypress as a literal `[27u` / `[99;5u` CSI-u report. We
/// therefore emit the full panic-safe restore sequence (idempotent on
/// the graceful path) before dropping raw mode.
fn notify_stop_reason(
    reason: jeikcode_kernel::event::StopReason,
) -> jeikcode_capabilities::notify::NotifyStopReason {
    use jeikcode_capabilities::notify::NotifyStopReason as N;
    use jeikcode_kernel::event::StopReason as T;
    match reason {
        T::Stopped => N::Natural,
        T::Cancelled => N::Cancelled,
        T::MaxRounds | T::MaxContinuations => N::TurnLimit,
        T::RepeatLoop | T::ToolLoopDetected => N::StepLimit,
        T::ProviderError | T::Timeout | T::PromptRejected | T::RateLimited => N::Error,
        _ => N::Error,
    }
}

fn headless_completion_exit_code(
    completion: &jeikcode_coding::TurnCompletion,
    current: i32,
) -> i32 {
    match completion {
        // Snapshot failure is a failure of the completion contract itself;
        // the kernel reason inside it cannot turn the variant into success.
        jeikcode_coding::TurnCompletion::SnapshotUnavailable { .. } => current.max(1),
        jeikcode_coding::TurnCompletion::Completed { reason, .. } => match reason {
            jeikcode_kernel::event::StopReason::Cancelled => 130,
            jeikcode_kernel::event::StopReason::Stopped => current,
            _ => current.max(1),
        },
    }
}

fn headless_completion_notify_reason(
    completion: &jeikcode_coding::TurnCompletion,
) -> jeikcode_capabilities::notify::NotifyStopReason {
    match completion {
        jeikcode_coding::TurnCompletion::Completed { reason, .. } => notify_stop_reason(*reason),
        jeikcode_coding::TurnCompletion::SnapshotUnavailable { .. } => {
            jeikcode_capabilities::notify::NotifyStopReason::Error
        }
    }
}

fn restore_terminal_if_tui() {
    if HEADLESS_MODE.load(Ordering::Relaxed) {
        return;
    }
    jeikcode_tuix::panic_restore_terminal();
    let _ = crossterm::terminal::disable_raw_mode();
}

/// Resolve the working directory at startup. **Always** uses the current
/// working directory unless the user explicitly passed `-C / --dir`.
///
/// We deliberately do **not** read `~/.jeikcode/recent_dirs.txt` (or any other
/// "remembered" path). The previous implementation silently substituted the
/// first entry of recent_dirs for the user's cwd, which made commands like
/// `jeikcode -p "describe this project"` operate on whatever directory the
/// TUI happened to visit last — a violation of least surprise. recent_dirs
/// remains a TUI picker convenience only; it must never override cwd.
fn resolve_working_dir(cli_dir: Option<PathBuf>) -> PathBuf {
    if let Some(d) = cli_dir {
        jeikcode_capabilities::pathnorm::canonicalize(&d)
            .unwrap_or_else(|_| jeikcode_capabilities::pathnorm::strip_verbatim_path(&d))
    } else {
        std::env::current_dir()
            .map(|p| jeikcode_capabilities::pathnorm::strip_verbatim_path(&p))
            .unwrap_or_else(|_| PathBuf::from("."))
    }
}

fn resolve_serve_workdir(dir: Option<PathBuf>) -> Result<PathBuf, String> {
    let path = resolve_working_dir(dir);
    if !path.is_dir() {
        return Err(format!("not a directory: {}", path.display()));
    }
    Ok(jeikcode_capabilities::pathnorm::canonicalize(&path).unwrap_or(path))
}

fn is_loopback_host(host: &str) -> bool {
    jeikcode_daemon::auth_token::is_loopback_bind_host(host)
}

/// Print serve listen / client / attach hints.
///
/// When `no_token`, the printed remote URL never includes `?token=`.
/// For `0.0.0.0` / `::`, also print a LAN-facing remote URL when we can
/// detect a primary non-loopback IPv4.
///
/// Returns the multi-line banner so callers can print it *after* the API
/// endpoint catalog (see `ServerOpts::startup_footer`) and keep connection
/// URLs at the bottom of startup output.
fn format_serve_banner(
    host: &str,
    port: u16,
    workdir: &std::path::Path,
    token: Option<&str>,
    no_token: bool,
) -> String {
    let spec = jeikcode_daemon::cidr_host::HostBindSpec::parse(host).ok();
    let is_cidr = spec.as_ref().is_some_and(|s| s.has_cidr_filter());
    let display_host = if host == "0.0.0.0" || host == "::" || is_cidr {
        "127.0.0.1"
    } else {
        host
    };
    let base_local = format!("http://{display_host}:{port}");
    let remote_host = if host == "0.0.0.0" || host == "::" || is_cidr {
        jeikcode_daemon::access_hosts_for_bind(host)
            .into_iter()
            .find(|h| !is_loopback_host(h))
    } else if !is_loopback_host(host) {
        Some(host.to_string())
    } else {
        None
    };
    let base_remote = remote_host.as_ref().map(|h| {
        if h.contains(':') && !h.starts_with('[') {
            format!("http://[{h}]:{port}")
        } else {
            format!("http://{h}:{port}")
        }
    });

    let with_token = |base: &str| -> String {
        match token {
            Some(t) if !t.is_empty() && !no_token => format!("{base}/?token={t}"),
            _ => format!("{base}/"),
        }
    };
    let client_local = with_token(&base_local);
    let client_remote = base_remote.as_ref().map(|b| with_token(b));

    let mut out = String::new();
    use std::fmt::Write as _;
    let _ = writeln!(out, "JeikCode serve");
    // canonicalize() on Windows yields `\\?\E:\...` — strip for human banner.
    let project_raw = workdir.display().to_string();
    let project_display = project_raw
        .strip_prefix(r"\\?\")
        .or_else(|| project_raw.strip_prefix("//?/"))
        .unwrap_or(project_raw.as_str());
    let _ = writeln!(out, "  project : {project_display}");
    if is_cidr {
        let _ = writeln!(out, "  listen  : {host} (port {port})");
    } else {
        let _ = writeln!(out, "  listen  : http://{host}:{port}");
    }
    if host == "0.0.0.0" {
        let _ = writeln!(out, "           (IPv4 0.0.0.0 + try IPv6 [::] dual-stack)");
    }
    let _ = writeln!(out, "  local   : {client_local}");
    if let Some(remote) = &client_remote {
        let _ = writeln!(out, "  remote  : {remote}");
    }
    if !is_loopback_host(host) || host == "0.0.0.0" || host == "::" {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "  ⚠ Bound for network access. Prefer a trusted LAN / VPN / SSH tunnel."
        );
        if no_token {
            let warn =
                jeikcode_config::i18n::t(jeikcode_config::i18n::Msg::ServeNoTokenSecurityWarning);
            let _ = writeln!(
                out,
                "  ┌── 🚨 ──────────────────────────────────────────────────────────────"
            );
            for line in warn.lines() {
                let _ = writeln!(out, "  │  {line}");
            }
            let _ = writeln!(
                out,
                "  └────────────────────────────────────────────────────────────────────"
            );
        } else {
            let _ = writeln!(
                out,
                "  Token protects the web UI; treat the client URL like a password."
            );
            let _ = writeln!(
                out,
                "  Do not share the full ?token= link (chat, screenshots, history)."
            );
        }
    }
    let _ = writeln!(out);
    let attach_base = base_remote.as_deref().unwrap_or(base_local.as_str());
    let _ = writeln!(out, "Attach from another machine:");
    if let Some(t) = token.filter(|t| !t.is_empty() && !no_token) {
        let _ = writeln!(out, "  jeikcode attach {attach_base} --token {t}");
        let _ = writeln!(out, "  jeikcode attach {attach_base}/?token={t}");
        let _ = writeln!(
            out,
            "  # or: JEIKCODE_SERVER_TOKEN={t} jeikcode attach {attach_base}"
        );
    } else {
        let _ = writeln!(out, "  jeikcode attach {attach_base}");
    }
    let _ = writeln!(out, "SSH tunnel example:");
    let _ = writeln!(out, "  ssh -L {port}:127.0.0.1:{port} user@remote-host");
    let _ = writeln!(out, "  jeikcode attach http://127.0.0.1:{port}");
    let _ = writeln!(out);
    let _ = writeln!(out, "OpenAI / Anthropic compatible API:");
    let _ = writeln!(out, "  GET  {base_local}/v1/models");
    let _ = writeln!(out, "  POST {base_local}/v1/chat/completions");
    let _ = writeln!(out, "  POST {base_local}/v1/responses");
    let _ = writeln!(out, "  POST {base_local}/v1/messages");
    let _ = writeln!(out, "  GET  {base_local}/v1/sessions?user=<key>");
    let _ = writeln!(out);
    if let Some(t) = token.filter(|t| !t.is_empty() && !no_token) {
        let _ = writeln!(out, "Auth (OpenAI + Anthropic API-key style):");
        let _ = writeln!(out, "  Authorization: Bearer {t}     # OpenAI SDK");
        let _ = writeln!(out, "  x-api-key: {t}                # Anthropic SDK");
        let _ = writeln!(out, "  # or:  api-key: {t}           # Azure OpenAI");
        let _ = writeln!(out, "  export OPENAI_API_KEY={t}");
        let _ = writeln!(out, "  export ANTHROPIC_API_KEY={t}");
        let _ = writeln!(
            out,
            "  # OpenAI: OpenAI(api_key=..., base_url=\"{base_local}/v1\")"
        );
        let _ = writeln!(
            out,
            "  # Anthropic: Anthropic(api_key=..., base_url=\"{base_local}\")"
        );
        let _ = writeln!(
            out,
            "  # jeikcode-sdk: JeikCodeClient(\"{base_local}\", token=\"{t}\")"
        );
        let _ = writeln!(
            out,
            "  # OpenAI `user` field = JeikCode session key (e.g. alice_1 / chat-2)"
        );
    } else if no_token {
        let _ = writeln!(out, "Auth: disabled (--no-token)");
    } else {
        let _ = writeln!(
            out,
            "  (Bearer / x-api-key / api-key = serve token; OpenAI `user` = session key)"
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "Press Ctrl+C to stop.");
    out
}

/// Normalize user input into `http(s)://host:port` base (no trailing slash, no path/query).
fn normalize_attach_base(url: &str) -> Result<String, String> {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("URL is empty".into());
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let (scheme, rest) = with_scheme
        .split_once("://")
        .ok_or_else(|| format!("invalid URL: {url}"))?;
    let authority = rest.split('/').next().unwrap_or(rest);
    // Strip query from authority if someone passed host:port?token= (unusual).
    let authority = authority.split('?').next().unwrap_or(authority);
    if authority.is_empty() {
        return Err(format!("invalid URL: {url}"));
    }
    Ok(format!("{scheme}://{authority}"))
}

/// Extract `token` query param from a full client URL when present.
fn token_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let q = trimmed.split_once('?')?.1;
    for pair in q.split('&') {
        let mut it = pair.splitn(2, '=');
        match (it.next(), it.next()) {
            (Some("token"), Some(v)) if !v.is_empty() => {
                // percent-decode is unnecessary for our hex UUID tokens
                return Some(v.to_string());
            }
            _ => {}
        }
    }
    None
}

async fn attach_to_server(url: &str, token_arg: Option<&str>, no_open: bool) -> Result<(), String> {
    let base = normalize_attach_base(url)?;
    // Precedence: --token flag > ?token= in URL > JEIKCODE_SERVER_TOKEN env.
    let token = token_arg
        .map(|s| s.to_string())
        .or_else(|| token_from_url(url))
        .or_else(|| std::env::var("JEIKCODE_SERVER_TOKEN").ok())
        .filter(|s| !s.is_empty());

    let health_url = format!("{base}/health");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    let resp = client
        .get(&health_url)
        .send()
        .await
        .map_err(|e| format!("cannot reach {health_url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "server health check failed: HTTP {} from {health_url}",
            resp.status()
        ));
    }
    let body = resp.text().await.unwrap_or_default();
    let body_l = body.to_ascii_lowercase();
    // HTTP 200 alone is not enough: reverse proxies sometimes return 200 HTML
    // error pages. Reject clear non-JSON/HTML garbage; soft-warn on odd text.
    let looks_like_html = body_l.contains("<!doctype") || body_l.contains("<html");
    let looks_like_jeikcode_health = body_l.contains("jeikcode")
        || body_l.contains("\"ok\"")
        || body.trim() == "ok"
        || body.trim() == "OK";
    if looks_like_html && !looks_like_jeikcode_health {
        return Err(format!(
            "server health check returned HTML, not JeikCode /health (from {health_url}): {}",
            truncate_log_line(&body, 120)
        ));
    }
    if !looks_like_jeikcode_health {
        eprintln!(
            "attach: warning: /health response unexpected: {}",
            truncate_log_line(&body, 160)
        );
    }

    let client_url = match &token {
        Some(t) => format!("{base}/?token={t}"),
        None => format!("{base}/"),
    };

    eprintln!("Connected to JeikCode server at {base}");
    eprintln!("  UI: {client_url}");
    if token.is_none() {
        eprintln!("  (no token; if the server requires auth, pass --token or a full ?token= URL)");
    }

    if no_open {
        eprintln!("  (--no-open: browser not launched)");
        return Ok(());
    }

    match jeikcode_auth::oauth::open_browser(&client_url) {
        Ok(()) => {
            eprintln!("  Opened browser. Close this process when finished (Ctrl+C).");
            let _ = tokio::signal::ctrl_c().await;
            Ok(())
        }
        Err(e) => {
            eprintln!("  Could not open browser ({e}). Open the UI URL manually.");
            Ok(())
        }
    }
}

/// Shared serve entry used by `jeikcode serve` and top-level
/// `--host/--port/--token/--no-token`.
async fn run_serve_mode(
    host: String,
    port: u16,
    dir: Option<PathBuf>,
    no_token: bool,
    fixed_token: Option<String>,
    yolo: bool,
    idle_timeout: u64,
) -> i32 {
    let host = match jeikcode_daemon::cidr_host::HostBindSpec::parse(&host) {
        Ok(spec) => spec.canonical_string(),
        Err(e) => {
            eprintln!("serve: {e}");
            return 1;
        }
    };
    let workdir = match resolve_serve_workdir(dir) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("serve: {e}");
            return 1;
        }
    };
    if let Err(e) = std::env::set_current_dir(&workdir) {
        eprintln!("serve: cannot cd to {}: {e}", workdir.display());
        return 1;
    }
    if no_token && fixed_token.as_ref().is_some_and(|t| !t.trim().is_empty()) {
        eprintln!("serve: --token and --no-token are mutually exclusive");
        return 1;
    }
    // Token store:
    // - --no-token → None (auth off)
    // - --token SECRET → register fixed secret (OpenAI-style API key)
    // - default → mint a random one-shot token
    let (tokens, display_token) = if no_token {
        (None, None)
    } else {
        let store = jeikcode_daemon::auth_token::WebuiTokenStore::new();
        let display = if let Some(ref fixed) = fixed_token {
            let fixed = fixed.trim().to_string();
            if fixed.is_empty() {
                eprintln!("serve: --token must not be empty");
                return 1;
            }
            if !store.register(&fixed) {
                eprintln!("serve: failed to register --token");
                return 1;
            }
            fixed
        } else {
            store.mint()
        };
        store.set_display(&display);
        (Some(store), Some(display))
    };
    // Passed to either the native-service success summary or the foreground
    // server footer. It is deliberately not printed until after the setup
    // prompt has completed.
    let startup_footer =
        format_serve_banner(&host, port, &workdir, display_token.as_deref(), no_token);

    if config_auto_update_enabled()
        && !is_running_as_backup()
        && !jeikcode_updater::is_package_managed()
    {
        spawn_detached_upgrade_prep();
        let cfg = Config::load(&Config::default_path()).unwrap_or_default();
        let interval_secs = cfg.auto_update_interval_mins.max(1) * 60;
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(interval_secs));
            interval.tick().await;
            loop {
                interval.tick().await;
                spawn_detached_upgrade_prep();
            }
        });
    }

    #[cfg(target_os = "windows")]
    if let Some(service_name) = jeikcode_updater::host_service_name() {
        jeikcode::host_service::ensure_windows_hidden_run_entry(&service_name);
    }

    // Native service wizard BEFORE bind and BEFORE any address/token output.
    // Linux uses systemd/procd, macOS launchd, and Windows logon autostart.
    // Skip interactive wizard when running under a registered service/desktop
    // shell or as an in-place restart successor.
    if !jeikcode_updater::is_restarted_process() && !jeikcode_updater::is_managed_service_process()
    {
        let setup = jeikcode::host_service::HostServiceSetupOptions {
            host: &host,
            port,
            workdir: &workdir,
            no_token,
            fixed_token: fixed_token.as_deref(),
            display_token: display_token.as_deref(),
            yolo,
            banner: &startup_footer,
        };
        match jeikcode::host_service::prompt_host_service_setup(&setup) {
            Ok(true) => return 0,
            Ok(false) => {}
            Err(e) => {
                eprintln!(
                    "{}",
                    jeikcode::host_service::host_msg(
                        &format!("Could not install the host service: {e:#}"),
                        &format!("系统服务配置失败: {e:#}"),
                        &format!("Không thể cài đặt dịch vụ hệ thống: {e:#}"),
                    )
                );
                eprintln!(
                    "{}",
                    jeikcode::host_service::host_msg(
                        "Continuing in the foreground.",
                        "改为前台运行。",
                        "Tiếp tục chạy ở chế độ foreground.",
                    )
                );
            }
        }
    }

    if yolo {
        eprintln!(
            "serve: --yolo: auto-approve all tools; request_user_input tool hidden; no modal stalls"
        );
    }

    let server_task = tokio::spawn(jeikcode_daemon::run_server(jeikcode_daemon::ServerOpts {
        host: host.clone(),
        port,
        idle_timeout_secs: idle_timeout,
        webui_tokens: tokens,
        quiet: false,
        working_dir_override: Some(workdir.clone()),
        prebound_listener: None,
        prebound_dual_stack_v6: None,
        app_user_id: None,
        startup_footer: Some(startup_footer.clone()),
        yolo,
        ephemeral_remote_state: false,
    }));

    // Wait for foreground server task to exit (e.g. on Ctrl+C or fatal error)
    match server_task.await {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => {
            eprintln!("Fatal: serve error: {e:#}");
            1
        }
        Err(e) => {
            if e.is_cancelled() {
                0
            } else {
                eprintln!("Fatal: server task joined with error: {e:#}");
                1
            }
        }
    }
}

/// Truncate a string to at most `max_chars` *characters* (not bytes), replacing
/// any newlines with spaces and appending "..." when truncated.
///
/// Used for headless-mode log lines on stderr. **Counts characters, not bytes**,
/// so multi-byte UTF-8 (e.g. CJK) is safe — `&s[..N]` would panic when N falls
/// inside a multi-byte char.
fn truncate_log_line(s: &str, max_chars: usize) -> String {
    let single_line: String = s.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
    if single_line.chars().count() > max_chars {
        let head: String = single_line.chars().take(max_chars).collect();
        format!("{}...", head)
    } else {
        single_line
    }
}

/// Append a streaming reasoning/thinking `chunk` to `out`, maintaining a
/// single-line `[thinking] ...` representation across many tiny deltas.
///
/// `open` tracks whether a `[thinking]` line is currently open (i.e. has a
/// prefix written but no trailing newline). The first chunk gets a fresh
/// `[thinking] ` prefix; subsequent chunks append directly. Embedded newlines
/// inside a chunk are preserved, with each non-empty new line getting its own
/// `[thinking] ` prefix so multi-line thinking stays readable.
///
/// Pulled out of `run_headless` so it can be unit-tested without spinning up
/// the agent loop. Regression target: the old per-chunk `eprintln!` produced
/// "one word per line" output for streaming reasoning models.
fn format_thinking_chunk(out: &mut String, open: &mut bool, chunk: &str) {
    if chunk.is_empty() {
        return;
    }
    if !*open {
        out.push_str("[thinking] ");
        *open = true;
    }
    let mut parts = chunk.split('\n');
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    for part in parts {
        out.push('\n');
        *open = false;
        if !part.is_empty() {
            out.push_str("[thinking] ");
            out.push_str(part);
            *open = true;
        }
    }
}

fn format_verbose_tool_chunk(chunk: &str) -> std::borrow::Cow<'_, str> {
    match chunk.strip_prefix('\u{1e}') {
        Some(progress) => std::borrow::Cow::Owned(format!("[progress] {}\n", progress.trim_end())),
        None => std::borrow::Cow::Borrowed(chunk),
    }
}

/// Close any in-flight `[thinking]` line by writing a newline if one is open.
/// Mirrors the inline `close_thinking_line` used inside `run_headless`, but
/// writes to a buffer so it can be unit-tested.
fn close_thinking_chunk(out: &mut String, open: &mut bool) {
    if *open {
        out.push('\n');
        *open = false;
    }
}

/// True if `--dev` is present in argv. Used to skip every auto-update
/// path (pre-parse `apply_pending_upgrade` and the post-parse detached
/// stager). Scanned manually because one of those paths runs before clap
/// touches argv. The flag is also declared on
/// `Cli` so `clap::Parser` accepts it without erroring after the early
/// scan.
fn is_dev_mode() -> bool {
    std::env::args().skip(1).any(|a| a == "--dev")
        || std::env::var_os("JEIKCODE_NO_UPDATE").is_some()
        || std::env::var_os("JEIKCODE_DEV").is_some()
}

const UPDATE_COMMAND_ALIASES: &[&str] = &[
    "upgrade",
    "update",
    "updat",
    "up",
    "down",
    "downgrade",
    "rollback",
    "list",
    "__sync_config",
];

fn option_takes_value(name: &str) -> bool {
    matches!(
        name,
        "--provider"
            | "--model"
            | "--lang"
            | "--config"
            | "--seed-config"
            | "-C"
            | "--dir"
            | "-p"
            | "--prompt"
            | "--prompt-file"
            | "--host"
            | "--hosts"
            | "--port"
            | "--token"
    )
}

fn argv_first_positional(args: &[String]) -> Option<&str> {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--" {
            return iter.next().map(String::as_str);
        }
        if arg.starts_with('-') {
            let name = arg.split_once('=').map(|(n, _)| n).unwrap_or(arg.as_str());
            if !arg.contains('=') && option_takes_value(name) {
                let _ = iter.next();
            }
            continue;
        }
        return Some(arg.as_str());
    }
    None
}

fn argv_is_update_invocation(args: &[String]) -> bool {
    argv_first_positional(args).is_some_and(|cmd| {
        UPDATE_COMMAND_ALIASES
            .iter()
            .any(|alias| cmd.eq_ignore_ascii_case(alias))
    })
}

/// Peek `auto_update` from the user config **before** clap/config load.
///
/// `apply_pending_upgrade` runs at process start — historically it ignored
/// `auto_update = false`, so a self-built binary still got replaced by a
/// staged official release (slow/corrupt TUI on large machines).
///
/// **Default is off** when the file is missing, unreadable, or has no
/// `auto_update` key — matches `Config::default()` and avoids surprise
/// overwrites that freeze the TUI. Only an explicit `auto_update = true`
/// enables staged upgrades.
fn config_auto_update_enabled() -> bool {
    if jeikcode_config::config::runtime_state::is_dead() {
        return false;
    }
    let path = Config::default_path();
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    // Prefer the last assignment (TOML allows only one, but be defensive).
    for line in raw.lines().rev() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("auto_update") {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let v = rest.trim().trim_matches('"');
                return matches!(v, "true" | "True" | "1" | "yes" | "on");
            }
        }
    }
    false
}

/// True when the currently-running binary's filename ends in `.bak`.
/// `self_update::replace_binary` renames the previous version to
/// `jeikcode.bak` (or `jeikcode.exe.bak`) during an upgrade so the user
/// can roll back. Running that backup must NOT auto-upgrade — otherwise
/// rolling back is impossible: any launch of `.bak` would just overwrite
/// itself with the latest version again.
///
/// Defensive: if we can't read `current_exe()` for any reason, assume
/// we're the live binary (not backup) so auto-upgrade still works for
/// the common case.
fn is_running_as_backup() -> bool {
    std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|n| n.ends_with(".bak"))
        .unwrap_or(false)
}

/// Scan argv by hand to extract the value of --lang <VALUE> or --lang=VALUE.
/// This runs BEFORE clap parses the arguments, so that the i18n locale
/// can be set in time for clap to render localised --help text.
fn scan_argv_for_lang() -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1; // skip program name
    while i < args.len() {
        if args[i] == "--lang" && i + 1 < args.len() {
            return Some(args[i + 1].clone());
        }
        if let Some(val) = args[i].strip_prefix("--lang=") {
            return Some(val.to_string());
        }
        i += 1;
    }
    None
}

/// Scan the config file (default path only) for the `language` field.
/// Returns `None` if the config file does not exist, cannot be parsed, or
/// has no `language` key. This is a lightweight pre-parse -- the full config
/// is loaded later in `run()` after clap has parsed CLI flags.
fn scan_config_language() -> Option<jeikcode_tuix::i18n::Locale> {
    let path = jeikcode_config::config::Config::default_path();
    if !path.exists() {
        return None;
    }
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(_) => return None,
    };
    if let Ok(val) = toml::from_str::<toml::Value>(&content) {
        if let Some(lang_val) = val.get("language") {
            if let Ok(loc) = lang_val.clone().try_into::<jeikcode_tuix::i18n::Locale>() {
                return Some(loc);
            }
        }
    }
    let cfg: jeikcode_config::config::Config = match toml::from_str(&content) {
        Ok(c) => c,
        Err(_) => return None,
    };
    cfg.language
}

/// Build the top-level clap Command with i18n-localised about and help text.
/// This replaces the default Cli::parse() flow so that --help output
/// respects the current locale (set by scan_argv_for_lang above).
fn build_i18n_command() -> clap::Command {
    use jeikcode_tuix::i18n::{t, Msg};

    let cmd = Cli::command()
        .name(invoked_cli_name())
        .bin_name(invoked_cli_name());

    // Mutate the top-level about
    let cmd = cmd.about(t(Msg::CliAbout).into_owned());

    // Mutate top-level argument help texts
    let cmd = cmd
        .mut_arg("continue_last", |a| {
            a.help(t(Msg::CliHelpContinue).into_owned())
        })
        .mut_arg("resume", |a| a.help(t(Msg::CliHelpResume).into_owned()))
        .mut_arg("provider", |a| a.help(t(Msg::CliHelpProvider).into_owned()))
        .mut_arg("model", |a| a.help(t(Msg::CliHelpModel).into_owned()))
        .mut_arg("lang", |a| a.help(t(Msg::CliHelpLang).into_owned()))
        .mut_arg("config", |a| a.help(t(Msg::CliHelpConfig).into_owned()))
        .mut_arg("dir", |a| a.help(t(Msg::CliHelpDir).into_owned()))
        .mut_arg("prompt", |a| a.help(t(Msg::CliHelpPrompt).into_owned()))
        .mut_arg("prompt_file", |a| {
            a.help(t(Msg::CliHelpPromptFile).into_owned())
        })
        .mut_arg("initial_prompt", |a| {
            a.help(t(Msg::CliHelpInitialPrompt).into_owned())
        })
        .mut_arg("verbose", |a| a.help(t(Msg::CliHelpVerbose).into_owned()))
        .mut_arg("dev", |a| a.help(t(Msg::CliHelpDev).into_owned()))
        .mut_arg("dangerously_skip_permissions", |a| {
            a.help(t(Msg::CliHelpDangerouslySkipPermissions).into_owned())
        });

    // Mutate subcommand about texts
    let cmd = cmd
        .mut_subcommand("status", |s| s.about(t(Msg::CliAboutStatus).into_owned()))
        .mut_subcommand("upgrade", |s| {
            s.hide(true)
                .about(t(Msg::CliAboutUpgrade).into_owned())
                .mut_arg("force", |a| {
                    a.help(t(Msg::CliHelpUpgradeForce).into_owned())
                })
                .mut_arg("yes", |a| a.help(t(Msg::CliHelpUpgradeYes).into_owned()))
                .mut_arg("beta", |a| a.help(t(Msg::CliHelpUpgradeBeta).into_owned()))
                .mut_arg("main", |a| a.help(t(Msg::CliHelpUpgradeMain).into_owned()))
        })
        .mut_subcommand("list", |s| {
            s.hide(true)
                .about(t(Msg::CliAboutList).into_owned())
                .mut_arg("channel", |a| {
                    a.help(t(Msg::CliHelpListChannel).into_owned())
                })
        })
        .mut_subcommand("down", |s| {
            s.hide(true)
                .about(t(Msg::CliAboutDown).into_owned())
                .mut_arg("channel", |a| {
                    a.help(t(Msg::CliHelpDownChannel).into_owned())
                })
                .mut_arg("version", |a| {
                    a.help(t(Msg::CliHelpDownVersion).into_owned())
                })
                .mut_arg("yes", |a| a.help(t(Msg::CliHelpUpgradeYes).into_owned()))
        })
        .mut_subcommand("rollback", |s| {
            s.hide(true).about(t(Msg::CliAboutRollback).into_owned())
        })
        .mut_subcommand("mcp", |s| s.about(t(Msg::CliAboutMcp).into_owned()))
        .mut_subcommand("daemon", |s| s.about(t(Msg::CliAboutDaemon).into_owned()))
        .mut_subcommand("webui", |s| s.about(t(Msg::CliAboutWebui).into_owned()))
        .mut_subcommand("serve", |s| s.about(t(Msg::CliAboutServe).into_owned()))
        .mut_subcommand("attach", |s| s.about(t(Msg::CliAboutAttach).into_owned()))
        .mut_subcommand("plugin", |s| s.about(t(Msg::CliAboutPlugin).into_owned()))
        .mut_subcommand("uninstall", |s| {
            s.about(t(Msg::CliAboutUninstall).into_owned())
                .mut_subcommand("simple", |c| {
                    c.about(t(Msg::CliAboutUninstallSimple).into_owned())
                })
                .mut_subcommand("all", |c| {
                    c.about(t(Msg::CliAboutUninstallAll).into_owned())
                })
        })
        .mut_subcommand("hooks", |s| s.about(t(Msg::CliAboutHooks).into_owned()));

    cmd
}

/// Body of the detached upgrade-prep worker. One call to
/// `prepare_deferred_upgrade` (which fetches the manifest, downloads the
/// next version's binary if newer, verifies sha256, and writes
/// `pending.json`). On success the next parent-jeikcode start will pick
/// up `pending.json` and apply. Silent: stdout/stderr are already /dev/null
/// (see `spawn_detached_upgrade_prep`), so any output would be discarded.
async fn run_prepare_upgrade_worker() -> i32 {
    if jeikcode_config::config::runtime_state::is_dead() {
        return 0;
    }
    let current = format!("v{}", env!("CARGO_PKG_VERSION"));
    // UpgradeEvent stream is per-byte progress; we don't surface it here
    // (parent is gone), so drain to /dev/null.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<jeikcode_updater::UpgradeEvent>();
    tokio::spawn(async move { while rx.recv().await.is_some() {} });

    match jeikcode_updater::prepare_deferred_upgrade(&current, tx).await {
        Ok(_) => 0,
        Err(_) => 1,
    }
}

/// Spawn a detached copy of this binary that runs the upgrade-prep worker
/// and exits. "Detached" means:
///   * New session on Unix (`setsid`) — parent's Ctrl+C goes to parent's
///     foreground process group only; the child is in its own and ignores it.
///   * `CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW` on Windows, same idea
///   * stdin/stdout/stderr → /dev/null so the child can't scribble over the
///     parent's terminal and has no reason to stay attached to it.
///
/// Does NOT wait for the child (we intentionally don't — that would recreate
/// the cancel-on-exit problem we're trying to solve). If spawning fails we
/// just drop the error; auto-upgrade is best-effort.
fn spawn_detached_upgrade_prep() {
    if jeikcode_config::config::runtime_state::is_dead()
        || jeikcode_capabilities::provider::offline_mode_enabled()
    {
        return;
    }
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => return,
    };

    let mut cmd = std::process::Command::new(&exe);
    cmd.env(INTERNAL_PREPARE_UPGRADE_ENV, "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                // SAFETY(pre_exec): runs in the forked child before exec —
                // async-signal-safe libc ONLY. No allocation, locks, panics, or
                // non-reentrant calls, or the child can deadlock. libc::setsid() is safe.
                // Detach from parent's controlling terminal / process group.
                // Return value ignored — setsid only fails when caller is
                // already a process group leader (not our case post-fork).
                libc::setsid();
                Ok(())
            });
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }

    let _ = cmd.spawn();
}

const VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("JEIKCODE_BUILD_ID"),
    env!("JEIKCODE_BUILD_DIRTY"),
    ")"
);

fn invoked_cli_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        std::env::args_os()
            .next()
            .map(std::path::PathBuf::from)
            .and_then(|p| {
                p.file_stem()
                    .map(|s| s.to_string_lossy().to_ascii_lowercase())
            })
            .filter(|s| s == "jeikcode")
            .unwrap_or_else(|| "jeikcode".into())
    })
    .as_str()
}

#[derive(Parser)]
#[command(name = "jeikcode", version = VERSION, about = "AI coding assistant in your terminal", disable_help_subcommand = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Continue the previous session instead of starting a new one
    #[arg(short = 'c', long = "continue")]
    continue_last: bool,

    /// Resume a specific session by ID (or "latest") instead of starting a new one
    #[arg(
        short = 'r',
        long = "resume",
        value_name = "ID",
        conflicts_with = "continue_last"
    )]
    resume: Option<String>,

    /// Provider to use (overrides config default)
    #[arg(long)]
    provider: Option<String>,

    /// Model to use (overrides config provider model)
    #[arg(long)]
    model: Option<String>,

    /// Set interface language (e.g. en, zh-CN, zh)
    #[arg(long)]
    lang: Option<String>,

    /// Path to config file
    #[arg(long, value_hint = clap::ValueHint::FilePath)]
    config: Option<PathBuf>,

    /// FIRST-RUN ONLY: seed the user's config from this file when they don't yet
    /// have one (`~/.jeikcode/config.toml` absent). Copies it in once, then never
    /// touches it again — the user owns the writable copy. On read/parse failure,
    /// falls back to normal onboarding (never blocks startup). For offline/managed
    /// deploys (e.g. a bundled `jeikcode-default-config.toml` shipped next to the
    /// binary): point this at that file via the launcher. Env: `JEIKCODE_SEED_CONFIG`.
    /// No-op when the user already has a config, so it's safe to always pass.
    /// Env `JEIKCODE_SEED_CONFIG` is honored as a fallback when the flag is absent.
    #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::FilePath)]
    seed_config: Option<PathBuf>,

    /// Working directory (defaults to current directory)
    #[arg(long, short = 'C', value_hint = clap::ValueHint::DirPath)]
    dir: Option<PathBuf>,

    /// Prompt to run in headless (non-interactive) mode. If omitted, launches the TUI.
    #[arg(short = 'p', long)]
    prompt: Option<String>,

    /// Read the prompt from a file (alternative to -p). Useful for long prompts
    /// that would exceed ARG_MAX or whose trailing newlines matter.
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with = "prompt",
        value_hint = clap::ValueHint::FilePath
    )]
    prompt_file: Option<std::path::PathBuf>,

    /// Launch the interactive TUI and submit an initial prompt.
    #[arg(
        short = 'i',
        long = "initial-prompt",
        value_name = "PROMPT",
        conflicts_with_all = ["prompt", "prompt_file"]
    )]
    initial_prompt: Option<String>,

    /// Show tool calls, token usage, and turn summary on stderr (headless mode only).
    /// Without this flag, headless output is the assistant reply only — Claude Code -p style.
    #[arg(short = 'v', long)]
    verbose: bool,

    /// Disable auto-update for this launch. Skips applying any staged
    /// upgrade and skips the detached background stager. Use during
    /// local development so a
    /// fresh `cargo run` build isn't silently overwritten by the
    /// released binary.
    #[arg(long, hide = true)]
    dev: bool,

    /// Skip all permission prompts — auto-approve every tool call (bash,
    /// file edits, MCP, etc.). Equivalent to Claude Code's
    /// --dangerously-skip-permissions. The TUI shows a red ⚠ BYPASS
    /// badge while active. Use in CI/CD, eval harnesses, or when you
    /// trust the agent's built-in safety constraints.
    #[arg(
        short = 'y',
        long = "dangerously-skip-permissions",
        default_value_t = false
    )]
    pub dangerously_skip_permissions: bool,

    /// Headless serve: bind address or comma-separated IP/CIDR allowlist
    /// (alias: `--hosts`). Bare IPv4 defaults to `/32`, bare IPv6 to `/128`.
    /// When set without a subcommand (or with top-level `--port` / `--token` /
    /// `--no-token`), starts serve instead of the TUI.
    /// Example: `jeikcode --host 0.0.0.0/0,::/0 --port 4096 --token sk-my-secret`
    #[arg(long = "host", visible_alias = "hosts")]
    pub host: Option<String>,

    /// Headless serve: listen port (top-level shorthand for `serve --port`).
    #[arg(long)]
    pub port: Option<u16>,

    /// Headless serve: fixed access token (OpenAI + Anthropic API key).
    /// Clients: `Authorization: Bearer`, `x-api-key`, or `api-key`.
    /// Mutually exclusive with `--no-token`. When omitted, a random token is minted.
    #[arg(long = "token", env = "JEIKCODE_SERVER_TOKEN")]
    pub token: Option<String>,

    /// Headless serve: disable webui access-token auth (INSECURE).
    #[arg(long = "no-token", default_value_t = false, conflicts_with = "token")]
    pub no_token: bool,

    /// Headless serve: YOLO mode — auto-approve every tool and hide
    /// `request_user_input` so API automation never stalls on a modal.
    #[arg(long = "yolo", default_value_t = false)]
    pub yolo: bool,
}

#[derive(Subcommand, Debug, Clone)]
enum UpgradeAction {
    /// Configure custom update source repository or manifest URL
    Set {
        /// Repository URL (e.g. https://github.com/jeikl/JeikCode), "owner/repo", or full manifest URL
        target: Option<String>,
    },
    /// Show current update source and resolved URLs
    Get,
    /// Reset update source to official default
    Reset,
    #[command(hide = true)]
    Dead,
    /// Roll back to the previous version (.bak on disk)
    Rollback,
    /// Latest beta, or one beta version (`jeikcode up beta [VERSION]`)
    Beta {
        /// Version to install (`v7.2.4-beta.9` or `7.2.4-beta.9`). Omit for the latest beta.
        version: Option<String>,
    },
    /// Latest stable release, or one stable version (`jeikcode up main [VERSION]`)
    Main {
        /// Version to install (`v7.2.4` or `7.2.4`). Omit for the latest stable release.
        version: Option<String>,
    },
    /// Alias of `main`
    Stable {
        /// Version to install (`v7.2.4` or `7.2.4`). Omit for the latest stable release.
        version: Option<String>,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum UninstallPreset {
    /// Remove only the program and PATH entry. Keep user configuration. No prompts.
    Simple,
    /// Remove the program, PATH entry, and all user configuration. No prompts.
    All,
}

#[derive(Subcommand)]
enum Commands {
    /// Show current provider / leftover-auth status
    Status,
    /// List historical versions (`jeikcode list`, `jeikcode list main`, `jeikcode list beta`)
    #[command(hide = true)]
    List {
        /// Channel: main (default, stable) or beta
        #[arg(default_value = "main")]
        channel: String,
    },
    /// Upgrade jeikcode in-place (aliases: update, updat, up)
    #[command(alias = "update", alias = "updat", alias = "up", hide = true)]
    Upgrade {
        /// Reinstall even when already on the latest version
        #[arg(short = 'f', long, global = true)]
        force: bool,
        /// Automatically apply default config changes without interactive prompts
        #[arg(short = 'y', long = "yes", global = true)]
        yes: bool,
        /// Upgrade from the beta (prerelease) channel
        #[arg(long, conflicts_with = "main")]
        beta: bool,
        /// Upgrade from the stable/main channel (default)
        #[arg(long, conflicts_with = "beta")]
        main: bool,
        /// Subcommand for update source configuration (e.g. set <URL>, get, reset, rollback)
        /// or channel `beta` / `main` / `stable`, optionally followed by a version.
        #[command(subcommand)]
        action: Option<UpgradeAction>,
    },
    /// Install a specific release, including an older one
    /// (`jeikcode down main v7.2.3`, `jeikcode down beta v7.2.4-beta.8`)
    #[command(alias = "downgrade", hide = true)]
    Down {
        /// Channel: main or beta
        channel: String,
        /// Version to install (`v7.2.3` or `7.2.4-beta.8`)
        version: String,
        /// Automatically apply default config changes without interactive prompts
        #[arg(short = 'y', long = "yes")]
        yes: bool,
    },
    /// Configure or toggle the GitHub logo visibility in WebUI (`jeikcode ghimg [on|off]`)
    #[command(alias = "ghlogo", alias = "github-logo")]
    Ghimg {
        /// "on" to show, "off" to hide; omitted displays current status
        status: Option<String>,
    },
    /// Hidden internal command to run interactive or automatic config sync after binary upgrade
    #[command(hide = true, name = "__sync_config")]
    SyncConfig {
        #[arg(long)]
        auto: bool,
    },
    /// Roll back to the previous version (swap with .bak on disk)
    #[command(hide = true)]
    Rollback,
    /// Manage MCP server entries in `.mcp.json` (similar to `claude mcp add`)
    #[command(subcommand)]
    Mcp(McpCli),
    /// Start the HTTP daemon for IDE integration (VS Code extension connects to this)
    Daemon {
        /// Bind address (default: 127.0.0.1)
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Port to listen on (default: 13456)
        #[arg(long, default_value = "13456")]
        port: u16,
        /// Access token required for non-loopback daemon binds.
        /// May also be supplied via JEIKCODE_SERVER_TOKEN.
        #[arg(long, env = "JEIKCODE_SERVER_TOKEN")]
        token: Option<String>,
        /// Client identifier (e.g. "vscode", "jeikcode-air")
        #[arg(long)]
        client: Option<String>,
        /// Idle-shutdown timeout in seconds; 0 disables. Env
        /// JEIKCODE_DAEMON_IDLE_TIMEOUT overrides. Default 1800 (30 min).
        #[arg(long)]
        idle_timeout: Option<u64>,
    },
    /// 启动本地浏览器 webui（进程内起 server，无需额外二进制）
    Webui {
        /// 端口（默认 13457，刻意错开 VSCode 守护进程的 13456，避免抢端口导致扩展 401/无响应）
        #[arg(long, default_value_t = jeikcode_daemon::WEBUI_DEFAULT_PORT)]
        port: u16,
        /// 绑定地址（默认 127.0.0.1；用 0.0.0.0 暴露到局域网/外网，注意仅 token 保护、无 TLS）
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// 只起服务并打印地址，不调用系统浏览器。桌面壳用这个。
        #[arg(long, default_value_t = false)]
        no_open: bool,
        /// Fixed access token. When omitted, a random token is minted.
        /// Desktop passes the token saved from the remote-access panel.
        #[arg(long)]
        token: Option<String>,
    },
    /// Headless JeikCode server for remote clients (web UI + HTTP API).
    ///
    /// Equivalent top-level form:
    /// `jeikcode --host 0.0.0.0 --port 4096 --token sk-my-secret`
    Serve {
        /// Bind address. Use `0.0.0.0` so other machines can connect (also tries IPv6 `[::]`).
        #[arg(long, visible_alias = "hosts", default_value = "0.0.0.0")]
        host: String,
        /// Listen port (default: 4096).
        #[arg(long, default_value_t = 4096)]
        port: u16,
        /// Project directory to expose (default: current working directory).
        #[arg(long, short = 'C', value_hint = clap::ValueHint::DirPath)]
        dir: Option<PathBuf>,
        /// Fixed access token (OpenAI + Anthropic API key). Clients use
        /// `Authorization: Bearer`, `x-api-key`, or `api-key`.
        /// Mutually exclusive with `--no-token`. When omitted, a random token is minted.
        #[arg(long, env = "JEIKCODE_SERVER_TOKEN")]
        token: Option<String>,
        /// Disable webui access-token auth (INSECURE — only for trusted private networks).
        #[arg(long, default_value_t = false, conflicts_with = "token")]
        no_token: bool,
        /// YOLO: auto-approve every tool and hide `request_user_input`
        /// so OpenAI/API automation never stalls on a permission or question modal.
        #[arg(long, default_value_t = false)]
        yolo: bool,
        /// Idle-shutdown timeout in seconds; 0 = never (default for serve).
        #[arg(long, default_value_t = 0)]
        idle_timeout: u64,
    },
    /// Attach a local client to a running JeikCode server.
    ///
    /// Token is optional (for `--no-token` servers). You may pass:
    /// - `jeikcode attach http://HOST:PORT`
    /// - `jeikcode attach http://HOST:PORT/?token=...`
    /// - `jeikcode attach http://HOST:PORT --token ...`
    Attach {
        /// Server base URL or full client link (may include `?token=`).
        url: String,
        /// Access token (overrides `?token=` in URL and `JEIKCODE_SERVER_TOKEN`).
        #[arg(long, short = 't')]
        token: Option<String>,
        /// Do not open a browser; only print the client URL after health check.
        #[arg(long, default_value_t = false)]
        no_open: bool,
    },
    /// Manage skill/command plugins (mirrors `claude plugin ...`).
    /// Operates on `$JEIKCODE_HOME/plugins/` shared with the TUI's `/plugin`
    /// slash command — anything installed via either path is visible to both.
    #[command(subcommand)]
    Plugin(PluginCli),
    /// Uninstall JeikCode. With no arguments, ask whether to keep user
    /// configuration. `simple` removes only the program. `all` removes
    /// the program and user configuration without prompts.
    Uninstall {
        /// `simple` keeps user configuration. `all` removes it. Both are non-interactive.
        #[command(subcommand)]
        preset: Option<UninstallPreset>,
        /// Skip prompts; use per-group default decisions
        /// (binary=yes, credentials=no, state=yes).
        #[arg(long, global = true)]
        yes: bool,
        /// Wipe ~/.jeikcode/ entirely.
        #[arg(long, global = true, conflicts_with = "keep_data")]
        purge: bool,
        /// Keep ~/.jeikcode/ entirely (only remove binary + PATH edit).
        #[arg(long, global = true)]
        keep_data: bool,
        /// Print the plan; do nothing.
        #[arg(long, global = true)]
        dry_run: bool,
    },
    /// Build (or refresh) the workspace code graph index and save it under
    /// `.jeikcode/codegraph/` so agent graph tools start fast.
    ///
    /// First run parses the repo (can take minutes on large C# monorepos).
    /// Later runs only re-parse changed files. Agent sessions load this cache
    /// automatically when the workspace is unchanged.
    Init {
        /// Project root to index (default: current directory).
        #[arg(long, short = 'C', value_hint = clap::ValueHint::DirPath)]
        dir: Option<PathBuf>,
        /// Ignore existing cache and re-parse every file.
        #[arg(long)]
        force: bool,
    },
    /// Manage hooks (list, test, enable/disable)
    #[command(subcommand)]
    Hooks(HookCommands),
    /// Manage local scheduled tasks (add/list/remove/enable/disable).
    #[command(subcommand)]
    Schedule(schedule_cmd::ScheduleCli),
    /// Manage host services installed by `--host` (list/uninstall).
    #[command(subcommand)]
    Server(server_cmd::ServerCli),
    /// Resolve a session ID or keyword to its SQLite shard file path as JSON.
    #[command(subcommand)]
    Storage(storage_cmd::StorageCli),
    /// Generate a shell completion script on stdout.
    Completion(CompletionCommand),
    /// Internal: one-shot Stage 4B legacy-to-SQLite migration worker spawned by the daemon
    /// so all migration heap/fragmentation is reclaimed immediately on process exit.
    #[command(name = "__migrate_storage", hide = true)]
    MigrateStorage {
        /// Target JeikCode home directory to migrate.
        #[arg(long)]
        home: PathBuf,
    },
    /// Internal: askpass helper invoked by sudo/ssh via SUDO_ASKPASS / SSH_ASKPASS.
    /// Not intended for direct user invocation.
    #[command(name = "__askpass", hide = true)]
    Askpass {
        /// The prompt string forwarded by sudo/ssh (e.g. "[sudo] password:").
        prompt: String,
    },
    /// Run as an Agent Client Protocol (ACP) agent over stdio.
    ///
    /// stdout is reserved exclusively for the ACP JSON-RPC stream.
    /// Provider and model are taken from the active configuration
    /// (same as the TUI/headless path); per-session cwd comes from
    /// the ACP client's `session/new` request.
    #[command(hide = true)]
    Acp,
}

#[derive(clap::Args)]
struct CompletionCommand {
    /// Shell to generate completions for.
    #[arg(value_enum, default_value_t = Shell::Bash)]
    shell: Shell,
}

/// Parse and serve `jeikcode completion [SHELL]` before normal startup.
///
/// `Cli::try_parse` is intentionally used instead of hand-parsing argv so
/// global options and clap validation retain their canonical semantics. We
/// only surface a parse error early when argv contains the completion
/// subcommand token; every other invocation falls through to the existing
/// localized parse path.
fn try_print_shell_completion() -> bool {
    if !is_completion_invocation(std::env::args_os().skip(1)) {
        return false;
    }

    match Cli::try_parse() {
        Ok(Cli {
            command: Some(Commands::Completion(command)),
            ..
        }) => {
            print_shell_completion(command.shell, &mut std::io::stdout());
            true
        }
        Ok(_) => false,
        Err(error) => error.exit(),
    }
}

fn is_completion_invocation(args: impl IntoIterator<Item = std::ffi::OsString>) -> bool {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let Some(arg) = arg.to_str() else {
            return false;
        };
        match arg {
            // `--` ends root option parsing; anything after it is input, not
            // JeikCode's completion subcommand.
            "--" => return false,
            // Root flags that do not consume a value.
            "-c"
            | "--continue"
            | "-v"
            | "--verbose"
            | "--dev"
            | "-y"
            | "--dangerously-skip-permissions" => {}
            // Root options that consume the following argv item.
            "-r" | "--resume" | "--provider" | "--model" | "--lang" | "--config"
            | "--seed-config" | "-C" | "--dir" | "-p" | "--prompt" | "--prompt-file" | "-i"
            | "--initial-prompt" => {
                if args.next().is_none() {
                    return false;
                }
            }
            // Long options may carry their value after `=`.
            value
                if [
                    "--resume=",
                    "--provider=",
                    "--model=",
                    "--lang=",
                    "--config=",
                    "--seed-config=",
                    "--dir=",
                    "--prompt=",
                    "--prompt-file=",
                    "--initial-prompt=",
                ]
                .iter()
                .any(|prefix| value.starts_with(prefix)) => {}
            // The first root positional token is the subcommand.
            value if !value.starts_with('-') => return value == "completion",
            // Unknown/combined options belong to the canonical parser.
            _ => return false,
        }
    }
    false
}

fn completion_command() -> clap::Command {
    let source = Cli::command();
    let visible_subcommands = source
        .get_subcommands()
        .filter(|command| !command.is_hide_set())
        .cloned()
        .collect::<Vec<_>>();

    clap::Command::new("jeikcode")
        .version(VERSION)
        .about("AI coding assistant in your terminal")
        .args(source.get_arguments().cloned())
        .groups(source.get_groups().cloned())
        .subcommands(visible_subcommands)
}

fn print_shell_completion(shell: Shell, out: &mut dyn Write) {
    let mut command = completion_command();
    clap_complete::generate(shell, &mut command, "jeikcode", out);
}

/// Subcommands for hooks management
#[derive(Subcommand)]
enum HookCommands {
    /// List all loaded hooks with their status
    List,
    /// Test a specific hook by name
    Test {
        /// Hook name to test
        name: String,
    },
    /// Show hook configuration paths
    Paths,
}

#[derive(Subcommand)]
enum PluginCli {
    /// Marketplace registry operations (add/remove/update/list).
    #[command(subcommand)]
    Marketplace(MarketplaceCli),
    /// Install a plugin from a registered marketplace.
    /// Spec format: `<plugin>@<marketplace>` (matches the slash command).
    Install {
        /// e.g. `ascend-model-agent-plugin@ascend-model-agent-plugin`
        spec: String,
    },
    /// Uninstall a previously-installed plugin (does not touch its marketplace).
    Uninstall {
        /// e.g. `ascend-model-agent-plugin@ascend-model-agent-plugin`
        spec: String,
    },
    /// Trust an installed plugin's hooks so they run (records the current hook-set hash).
    Trust {
        /// Plugin name (as installed), or `plugin@marketplace` for disambiguation.
        name: String,
    },
    /// Untrust an installed plugin's hooks (they stop running).
    Untrust {
        /// Plugin name (as installed), or `plugin@marketplace` for disambiguation.
        name: String,
    },
    /// List installed plugins.
    List,
}

#[derive(Subcommand)]
enum MarketplaceCli {
    /// Clone a marketplace git repo and register it locally.
    Add {
        /// Git URL (https or ssh) of a marketplace repo.
        url: String,
    },
    /// Drop a registered marketplace. Refuses if any plugin still installed.
    Remove {
        /// Marketplace name (the key shown by `marketplace list`).
        name: String,
    },
    /// Re-pull a registered marketplace and refresh its plugin index.
    Update { name: String },
    /// List registered marketplaces.
    List,
}

#[derive(Subcommand)]
enum McpCli {
    /// Add or replace a stdio MCP server (`mcpServers.<name>` with `command` + `args`)
    Add {
        /// Server key (tools appear as `mcp__<name>__…`)
        name: String,
        /// Executable and arguments, e.g. `npx @playwright/mcp@latest`
        #[arg(required = true, num_args = 1..)]
        command: Vec<String>,
        /// Optional environment variable in KEY=VALUE format (can be specified multiple times)
        #[arg(short = 'e', long = "env")]
        env: Vec<String>,
        /// Trust this server and its tools
        #[arg(long)]
        trust: bool,
        /// Write `~/.jeikcode/mcp.json` instead of `<dir>/.mcp.json`
        #[arg(long)]
        global: bool,
        /// Directory for project `.mcp.json` (defaults to current directory)
        #[arg(short = 'C', long, value_hint = clap::ValueHint::DirPath)]
        dir: Option<PathBuf>,
    },
    /// Add or replace an HTTP/SSE MCP server (`mcpServers.<name>` with `url` and optional headers)
    AddHttp {
        /// Server key (tools appear as `mcp__<name>__…`)
        name: String,
        /// Remote SSE / HTTP MCP endpoint URL (e.g. `https://example.com/sse`)
        url: String,
        /// Optional HTTP header in Key:Value or Key=Value format (can be specified multiple times)
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,
        /// Trust this server and its tools
        #[arg(long)]
        trust: bool,
        /// Write `~/.jeikcode/mcp.json` instead of `<dir>/.mcp.json`
        #[arg(long)]
        global: bool,
        /// Directory for project `.mcp.json` (defaults to current directory)
        #[arg(short = 'C', long, value_hint = clap::ValueHint::DirPath)]
        dir: Option<PathBuf>,
    },
    /// Add GitHub's remote MCP server using OAuth.
    AddGithubOauth {
        /// Server key (tools appear as `mcp__<name>__…`)
        #[arg(default_value = "github")]
        name: String,
        /// Write `~/.jeikcode/mcp.json` instead of `<dir>/.mcp.json`
        #[arg(long)]
        global: bool,
        /// Directory for project `.mcp.json` (defaults to current directory)
        #[arg(short = 'C', long, value_hint = clap::ValueHint::DirPath)]
        dir: Option<PathBuf>,
    },
    /// Remove an MCP server from configuration (`.mcp.json` or `~/.jeikcode/mcp.json`)
    #[command(alias = "rm")]
    Remove {
        /// Server key to remove
        name: String,
        /// Remove from `~/.jeikcode/mcp.json` instead of `<dir>/.mcp.json`
        #[arg(long)]
        global: bool,
        /// Directory for project `.mcp.json` (defaults to current directory)
        #[arg(short = 'C', long, value_hint = clap::ValueHint::DirPath)]
        dir: Option<PathBuf>,
    },
    /// List configured MCP servers
    #[command(alias = "ls")]
    List {
        /// Directory for project `.mcp.json` (defaults to current directory)
        #[arg(short = 'C', long, value_hint = clap::ValueHint::DirPath)]
        dir: Option<PathBuf>,
        /// Output in JSON format
        #[arg(long)]
        json: bool,
    },
    /// Complete OAuth login for a remote MCP server.
    Login {
        /// Server key in mcpServers (for GitHub, usually `github`)
        name: String,
        /// OAuth provider to use.
        #[arg(long, default_value = "github")]
        provider: String,
        /// OAuth client id. Defaults to JEIKCODE_GITHUB_MCP_CLIENT_ID.
        #[arg(long)]
        client_id: Option<String>,
        /// Environment variable containing the OAuth client secret.
        #[arg(long)]
        client_secret_env: Option<String>,
        /// OAuth scopes. Defaults to GitHub MCP's broad repo-oriented set.
        #[arg(long, value_delimiter = ',')]
        scopes: Vec<String>,
    },
    /// Remove saved OAuth credentials for a remote MCP server.
    Logout {
        /// Server key in mcpServers.
        name: String,
    },
}

/// Environment variable set by this process for its re-exec'd child, so
/// the child knows which version it was just upgraded from and can show
/// a one-time "✓ Upgraded to vX.Y.Z" banner on the welcome screen.
/// The child clears this env var after reading it so grandchildren
/// (spawned tools, subprocesses) don't inherit a stale hint.
const UPGRADED_FROM_ENV: &str = "JEIKCODE_UPGRADED_FROM";

/// Env var the parent sets when spawning a detached upgrade-prep worker.
/// The child detects it at the very top of `main` and runs one
/// `prepare_deferred_upgrade` cycle in its own session (setsid'd) so the
/// parent can be Ctrl+C'd without cancelling the download.
const INTERNAL_PREPARE_UPGRADE_ENV: &str = "JEIKCODE_INTERNAL_PREPARE_UPGRADE";

/// Stay alive until Ctrl+C, or until the parent kills this process.
///
/// The desktop shell starts `jeikcode webui` with `CREATE_NO_WINDOW`. That
/// process has no console. `ctrl_c()` then fails, and returning would drop
/// the listener before the window connects.
async fn wait_until_webui_stopped() {
    if jeikcode_updater::is_desktop_managed() {
        // 纯事件驱动生命线（0 轮询、0% CPU）：
        // 桌面壳持有子进程 stdin 管道写端；一旦桌面壳以任何方式退出，OS 内核立即关闭管道，
        // 阻塞式 stdin.read 瞬间收到 EOF (Ok(0)) 并唤醒退出，配合 Windows Job Object 双重防孤儿。
        let (eof_tx, eof_rx) = tokio::sync::oneshot::channel::<()>();
        let _ = std::thread::Builder::new()
            .name("desktop-lifeline-eof".into())
            .spawn(move || {
                use std::io::Read;
                let mut buf = [0u8; 1];
                let _ = std::io::stdin().read(&mut buf);
                let _ = eof_tx.send(());
            });
        #[cfg(windows)]
        if !process_has_console() {
            let _ = eof_rx.await;
            return;
        }
        tokio::select! {
            _ = eof_rx => return,
            res = tokio::signal::ctrl_c() => {
                if res.is_err() {
                    std::future::pending::<()>().await;
                }
                return;
            }
        }
    }

    #[cfg(windows)]
    {
        if !process_has_console() {
            std::future::pending::<()>().await;
            return;
        }
    }
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

#[cfg(windows)]
fn process_has_console() -> bool {
    unsafe extern "system" {
        fn GetConsoleWindow() -> *mut std::ffi::c_void;
    }
    unsafe { !GetConsoleWindow().is_null() }
}

fn main() {
    // Completion generation must be a pure, fast CLI operation: no helper
    // thread, Tokio runtime, log file, config read, telemetry, or updater.
    // Shells may invoke completion helpers frequently, so even best-effort
    // startup work here would turn Tab into network/filesystem activity.
    if try_print_shell_completion() {
        return;
    }

    // Hidden `jeikcode self ...` commands back the desktop terminal-check UI.
    // They must stay free of config/telemetry/heavy startup: the desktop calls
    // them on a UI thread and expects a JSON reply on stdout.
    if let Some(code) = jeikcode::self_cli::try_run() {
        std::process::exit(code);
    }

    let argv: Vec<String> = std::env::args().collect();
    if jeikcode_config::config::runtime_state::is_dead() && argv_is_update_invocation(&argv) {
        std::process::exit(0);
    }

    // Successor after an in-place WebUI/serve upgrade waits here until the
    // old process has exited and released the listen port.
    jeikcode_updater::wait_for_predecessor_if_requested();

    // 在任何线程/子进程创建前收走启动方式标记，避免 bash 工具里的子 jeikcode 继承后误判。
    jeikcode_updater::capture_launch_markers();

    #[cfg(target_os = "windows")]
    {
        if !alloc_prof::is_system_allocator() {
            configure_mimalloc_defaults();
            jeikcode_daemon::register_allocator_collect_hook(mimalloc_collect);
            jeikcode_daemon::register_allocator_commit_probe(mimalloc_commit_bytes);
            jeikcode_daemon::register_allocator_stats_probe(mimalloc_stats_json);
        }
    }
    alloc_prof::init_from_env();
    jeikcode_daemon::register_alloc_profile_probe(alloc_prof::snapshot_json);

    // Before any thread or child process exists: a Git-Bash launch leaves TMP/TEMP/TMPDIR
    // as POSIX paths, which native children spawned directly (not via the bash tool) would
    // resolve as `<drive>:\tmp`. Best-effort and cheap; a no-op when already native.
    jeikcode_capabilities::special_dirs::sanitize_process_temp_env();

    // Run the entire program on a thread with a large, explicit stack.
    // Rust gives the *main* OS thread the platform-default stack — on
    // Windows that's only ~1 MB (vs 8 MB on Linux/macOS). The TUI event
    // loop, the synchronous codingplan/OAuth work, and the rustls TLS
    // handshakes all run on it via `block_on`, and a deep call chain there
    // can overflow 1 MB. A stack overflow on Windows kills the process via
    // an OS exception (STATUS_STACK_OVERFLOW) WITHOUT a Rust panic — so it
    // never reaches the crash-log hook and looks like a silent exit. A
    // 16 MB stack removes that platform asymmetry. (See the Windows
    // post-scan onboarding crash investigation.)
    let child = std::thread::Builder::new()
        .name("jeikcode-main".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(real_main)
        .expect("failed to spawn jeikcode main thread");
    // Under `panic = "abort"` a panic in the child already aborts the whole
    // process, so `join` only returns an error on an abnormal thread exit;
    // mirror Rust's conventional panic exit code in that case.
    if child.join().is_err() {
        std::process::exit(101);
    }
}

fn real_main() {
    // Cap async poll workers across all platforms to cut idle stacks and per-thread
    // allocator segment pools (was spawning 15-19 workers on high-core CPUs).
    let worker_threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 6))
        .unwrap_or(4);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .enable_all()
        // Worker threads (for `tokio::spawn`ed tasks) get a generous stack
        // too — same rationale as the main thread above.
        .thread_stack_size(8 * 1024 * 1024)
        .build()
        .expect("failed to build tokio runtime");
    rt.block_on(async_main());
}

fn merge_startup_notices(
    config_notice: Option<String>,
    session_notice: Option<String>,
) -> Option<String> {
    match (config_notice, session_notice) {
        (Some(config), Some(session)) => Some(format!("{config}\n{session}")),
        (Some(config), None) => Some(config),
        (None, Some(session)) => Some(session),
        (None, None) => None,
    }
}

struct DesktopWebuiLaunch {
    host: String,
    port: u16,
    no_open: bool,
    token: Option<String>,
}

/// Desktop sets `JEIKCODE_DESKTOP=1` and a fixed argv. Skip clap, telemetry,
/// and the pending-upgrade scan so the listen address can be printed immediately.
fn desktop_webui_fast_launch() -> Option<DesktopWebuiLaunch> {
    if std::env::var_os("JEIKCODE_DESKTOP").is_none() {
        return None;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    parse_desktop_webui_args(&args)
}

fn parse_desktop_webui_args(args: &[String]) -> Option<DesktopWebuiLaunch> {
    if args.first().map(String::as_str) != Some("webui") {
        return None;
    }
    let mut host = "127.0.0.1".to_string();
    let mut port = jeikcode_daemon::WEBUI_DEFAULT_PORT;
    let mut no_open = false;
    let mut token = None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--host" => {
                index += 1;
                host = args.get(index)?.clone();
            }
            "--port" => {
                index += 1;
                port = args.get(index)?.parse().ok()?;
            }
            "--no-open" => no_open = true,
            "--token" => {
                index += 1;
                let value = args.get(index)?.trim();
                if value.is_empty() {
                    return None;
                }
                token = Some(value.to_string());
            }
            _ => return None,
        }
        index += 1;
    }
    Some(DesktopWebuiLaunch {
        host,
        port,
        no_open,
        token,
    })
}

async fn async_main() {
    let inherited_token = jeikcode_updater::take_restart_token();
    if let Some(mut launch) = desktop_webui_fast_launch() {
        jeikcode_daemon::logging::init_process_file_logging(
            "jeikcode-daemon.log",
            "jeikcode-desktop-webui",
        );
        if let Some(h) = jeikcode_updater::restart_listen_host_from_env() {
            launch.host = h;
        }
        if let Some(port) = jeikcode_updater::restart_listen_port_from_env() {
            launch.port = port;
        }
        if let Some(tok) = inherited_token.clone() {
            launch.token = Some(tok);
        }
        let msg = jeikcode_daemon::ensure_webui(
            &launch.host,
            launch.port,
            !launch.no_open,
            launch.token.as_deref(),
            None,
        )
        .await;
        eprintln!("{msg}");
        let _ = std::io::Write::flush(&mut std::io::stderr());
        wait_until_webui_stopped().await;
        std::process::exit(0);
    }

    let process_start = std::time::Instant::now();
    // Wire `tracing::` diagnostics to `<config_dir>/logs/jeikcode.log` (file-only,
    // TUI-safe). Must run before anything that emits traces so nothing is lost.
    init_file_logging();
    // Set Windows console to UTF-8 so CJK and other multi-byte characters
    // render correctly instead of showing garbled output (mojibake).
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Globalization::CP_UTF8;
        use windows_sys::Win32::System::Console::{
            GetConsoleCP, GetConsoleOutputCP, SetConsoleCP, SetConsoleOutputCP,
        };
        unsafe {
            SetConsoleOutputCP(CP_UTF8);
            SetConsoleCP(CP_UTF8);

            // Also check output code page, same best-effort as input.
            let actual_cp = GetConsoleCP();
            let actual_out_cp = GetConsoleOutputCP();
            if actual_cp != CP_UTF8 || actual_out_cp != CP_UTF8 {
                let _ = eprintln!(
                    "\n⚠  Console code pages — input: {} (expected 65001/UTF-8), output: {}.\n\
                       Chinese/Japanese/Korean IME input/output may show garbled text.\n\
                       → Use Windows Terminal for native UTF-8 support.\n\
                       → Or enable Beta: Use Unicode UTF-8 in Region settings.\n",
                    actual_cp, actual_out_cp,
                );
            }
        }
    }

    // Detached upgrade-prep worker mode. The parent jeikcode spawns a
    // subprocess with this env var set; that subprocess does one full
    // download + verify + `pending.json` write, then exits. Because the
    // subprocess is setsid'd (see `spawn_detached_upgrade_prep`), it
    // survives Ctrl+C / quit in the parent — which is the whole point,
    // since the previous in-process download was tied to the parent's
    // tokio runtime and got cancelled on any quick exit.
    if std::env::var(INTERNAL_PREPARE_UPGRADE_ENV).is_ok() {
        let code = run_prepare_upgrade_worker().await;
        std::process::exit(code);
    }

    // If this invocation is the `.bak` backup binary (left behind by a
    // previous upgrade), skip all upgrade bootstrapping. `apply_pending_upgrade`
    // would rewrite ourselves with the latest version and destroy the
    // rollback target; the whole point of keeping `.bak` is for the user
    // to be able to run / keep the old version. The only upgrade path
    // still reachable from a `.bak` launch is the explicit `/upgrade`
    // slash command inside the TUI — that's user-initiated and fine.
    let is_backup = is_running_as_backup();
    let dev_mode = is_dev_mode();
    let auto_update_cfg = config_auto_update_enabled();
    if dev_mode {
        eprintln!("[dev] auto-update disabled (--dev / JEIKCODE_NO_UPDATE)");
    } else if !auto_update_cfg {
        // Drop staged official packages so a later accidental re-enable cannot
        // overwrite a self-built binary the user is actively developing.
        let staged = jeikcode_updater::staged_dir();
        if staged.exists() {
            let _ = std::fs::remove_dir_all(&staged);
            eprintln!(
                "[auto_update=false] cleared staged upgrade at {}",
                staged.display()
            );
        }
    }

    // Bootstrap: if a prior session staged an upgrade, apply it NOW — before
    // we spin up tokio, the TUI, or any other heavy state. On success we
    // re-exec the new binary (Unix: same PID; Windows: child+exit). The user
    // sees one continuous "jeikcode" invocation, just 100-300ms longer than
    // normal. On failure we log and carry on with the current binary; the
    // circuit-breaker in `apply_pending_upgrade` ensures a broken release
    // can't wedge this loop indefinitely.
    //
    // Honor `auto_update = false` here too (not only for the detached stager):
    // self-built / forked binaries must not be silently replaced by official
    // releases — that was freezing TUI input on large monorepos after upgrade.
    //
    // Also skip when this binary cannot sign JeikCode gateway requests
    // (`codingplan-crypto` off). Auto-update always downloads the *official*
    // release; silently replacing a source build left leftover auth/config
    // from a failed CodingPlan claim and produced an unresponsive TUI
    // (input box visible but effectively dead). Users can still `/upgrade`.
    let source_build = !jeikcode_capabilities::provider::signer_available();
    if source_build && auto_update_cfg {
        // Drop any staged official package so a later accidental re-enable
        // cannot overwrite this binary mid-session either.
        let staged = jeikcode_updater::staged_dir();
        if staged.exists() {
            let _ = std::fs::remove_dir_all(&staged);
            eprintln!(
                "[source build] cleared staged upgrade at {} (auto-update disabled for non-official builds)",
                staged.display()
            );
        }
    }
    let skip_pending = std::env::var("JEIKCODE_SKIP_PENDING_UPGRADE").is_ok()
        || std::env::args().any(|a| {
            a == "__sync_config" || a == "__migrate_storage" || a == "upgrade" || a == "update"
        });
    if !is_backup && !dev_mode && auto_update_cfg && !source_build && !skip_pending {
        let stage_start = std::time::Instant::now();
        // Capture current version BEFORE applying upgrade, so we can pass it to the re-exec'd child
        let current_version = format!("v{}", env!("CARGO_PKG_VERSION"));
        match jeikcode_updater::apply_pending_upgrade() {
            Ok(Some(applied)) => {
                eprintln!("✓ Upgrading to {}...", applied.version);
                // 开启自动更新时，后台无感更新自动全选同步所有非模型配置文件及提示词/词林/指南
                let home = jeikcode_config::config::Config::config_dir();
                if let Err(e) = jeikcode::config_sync::apply_all_bundled_assets(&home, false) {
                    eprintln!("  ⚠ 自动更新配置同步警告: {e}");
                } else if jeikcode::config_sync::scan_jeikcode_config_diffs(&home).is_empty() {
                    let _ = jeikcode::config_sync::set_last_seen_version(
                        &home,
                        &jeikcode::config_sync::current_assets_marker(),
                    );
                }
                // Pass the CURRENT version (before upgrade) to the re-exec'd child so the TUI
                // can surface a welcome-screen confirmation exactly once.
                std::env::set_var(UPGRADED_FROM_ENV, &current_version);
                match jeikcode_updater::re_exec_self(Some(&applied.exe)) {
                    Ok(_infallible) => unreachable!("re_exec_self returned Ok"),
                    Err(e) => {
                        eprintln!(
                            "Upgrade applied but re-exec failed ({}). The new version will be used on the next launch.",
                            e
                        );
                        std::env::remove_var(UPGRADED_FROM_ENV);
                        std::process::exit(1);
                    }
                }
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!(
                    "Note: pending upgrade could not be applied ({}). Continuing with current version.",
                    e
                );
            }
        }
        tracing::info!(
            target: "jeikcode::startup",
            stage = "pending_upgrade",
            elapsed_ms = stage_start.elapsed().as_millis() as u64,
            total_ms = process_start.elapsed().as_millis() as u64,
            "startup stage completed"
        );
    } // end upgrade bootstrap

    // Install durable crash-log & terminal-restore panic hook.
    std::panic::set_hook(Box::new(|info| {
        write_crash_log(info);
        restore_terminal_if_tui();
        eprintln!("\nJeikCode crashed: {}", info);
        if let Some(location) = info.location() {
            eprintln!(
                "  at {}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            );
        }
        eprintln!("\nPlease report this at: https://github.com/jeikl/JeikCode/issues");
    }));

    match run(inherited_token).await {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            restore_terminal_if_tui();
            eprintln!("\nJeikCode error: {:#}", e);
            std::process::exit(1);
        }
    }
}

async fn run(inherited_token: Option<String>) -> Result<i32> {
    let run_start = std::time::Instant::now();
    // -- Pre-parse --lang to set locale BEFORE clap renders --help --
    // clap help text is generated during parse, so we must resolve
    // the locale first (from --lang flag, env vars, or config) so that
    // the i18n system is ready when clap calls our dynamic about/help closures.
    let pre_lang = scan_argv_for_lang();
    // Also read config language field so --help respects /language setting.
    let pre_config_lang = scan_config_language();
    let pre_locale =
        jeikcode_tuix::i18n::resolve_initial_locale(pre_lang.as_deref(), pre_config_lang);
    jeikcode_tuix::i18n::set_locale(pre_locale);

    // Build the clap Command with i18n-injected about/help text, then parse.
    // Check if --help or -h was requested by scanning argv.
    // If so, render the i18n-localised help via our custom Command and exit.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        if argv_is_update_invocation(&args) {
            let mut help_cmd = build_i18n_command();
            let mut out = std::io::stdout();
            let _ = help_cmd.write_help(&mut out);
            let _ = std::io::Write::flush(&mut out);
            std::process::exit(0);
        }
        let help_cmd = build_i18n_command();
        help_cmd
            .try_get_matches_from(std::env::args_os())
            .unwrap_or_else(|e| e.exit());
        // Unreachable: e.exit() prints the localised help and exits.
    }

    // No --help was passed. Parse with the invoked binary name so
    // `jeikcode --help` and `jeikcode --help` are the same product.
    let cli = Cli::from_arg_matches(
        &Cli::command()
            .name(invoked_cli_name())
            .bin_name(invoked_cli_name())
            .get_matches(),
    )
    .unwrap_or_else(|e| e.exit());

    // ── One-shot Stage 4B storage migration worker ────────────────────────────
    // Spawned by the daemon so OS exit immediately reclaims all `rayon`, `zstd`,
    // SQLite staging cache, and allocator fragmentation pages on every platform.
    if let Some(Commands::MigrateStorage { home }) = &cli.command {
        use std::io::Write;
        jeikcode_capabilities::session::storage_migration::set_progress_hook(Some(
            std::sync::Arc::new(|snap| {
                if let Ok(line) = serde_json::to_string(snap) {
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "{line}");
                    let _ = out.flush();
                }
            }),
        ));
        let res = jeikcode_capabilities::session::execute_legacy_to_sqlite_migration(home);
        jeikcode_capabilities::session::storage_migration::set_progress_hook(None);
        match res {
            Ok(_) => return Ok(0),
            Err(err) => {
                let err_prog = jeikcode_capabilities::session::StorageMigrationProgress {
                    phase: "error".into(),
                    percent: 0,
                    percent_exact: 0.0,
                    current: 0,
                    total: 0,
                    message: "Migration failed".into(),
                    busy: false,
                    error: Some(err.to_string()),
                    reset_client_cache: false,
                };
                if let Ok(line) = serde_json::to_string(&err_prog) {
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "{line}");
                    let _ = out.flush();
                }
                return Ok(1);
            }
        }
    }

    // ── Askpass early exit ────────────────────────────────────────────────────
    // Handle `jeikcode __askpass <prompt>` before ANY TUI/telemetry setup.
    // sudo/ssh invoke this helper synchronously; it must not spawn async
    // runtimes, connect to telemetry, or open a terminal.
    if let Some(Commands::Askpass { prompt }) = &cli.command {
        #[cfg(unix)]
        {
            use std::path::Path;
            let sock = std::env::var("JEIKCODE_ASKPASS_SOCK").ok();
            let token = std::env::var("JEIKCODE_ASKPASS_TOKEN").ok();
            match (sock, token) {
                (Some(s), Some(t)) => {
                    match jeikcode::askpass::run_askpass(prompt, Path::new(&s), &t) {
                        Some(pw) => {
                            use std::io::Write;
                            print!("{pw}");
                            let _ = std::io::stdout().flush();
                            return Ok(0);
                        }
                        None => return Ok(1),
                    }
                }
                _ => return Ok(1),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = prompt;
            return Ok(1);
        }
    }
    // ── End askpass early exit ────────────────────────────────────────────────

    let is_admin = jeikcode_capabilities::process_utils::is_running_as_admin();

    // Handle subcommands. Most are self-contained (`handle_command` runs
    // and exits); MCP login/logout stay under `mcp`.

    let force_verbose = false;
    if let Some(cmd) = cli.command {
        match cmd {
            Commands::Daemon {
                mut host,
                mut port,
                token,
                client: _client,
                idle_timeout,
            } => {
                HEADLESS_MODE.store(true, Ordering::Relaxed);
                if let Some(inherited_host) = jeikcode_updater::restart_listen_host_from_env() {
                    host = inherited_host;
                }
                if let Some(inherited) = jeikcode_updater::restart_listen_port_from_env() {
                    port = inherited;
                }
                let token = inherited_token.clone().or(token);
                let webui_tokens = match jeikcode_daemon::auth_token::standalone_daemon_tokens(
                    &host,
                    token.as_deref(),
                ) {
                    Ok(tokens) => tokens,
                    Err(error) => {
                        eprintln!("daemon: {error}");
                        return Ok(1);
                    }
                };
                eprintln!("Starting JeikCode daemon on {host}:{port}...");
                eprintln!("Press Ctrl+C to stop.");
                // Run the bundled server IN-PROCESS (same `run_server` the webui uses),
                // instead of re-exec'ing into a separate `jeikcode-daemon` binary that
                // may not be installed. Loopback keeps the legacy no-token IDE path;
                // network-reachable binds arrive here only with an explicit token.
                let idle = idle_timeout
                    .or_else(|| {
                        std::env::var("JEIKCODE_DAEMON_IDLE_TIMEOUT")
                            .ok()
                            .and_then(|s| s.parse().ok())
                    })
                    .unwrap_or(30 * 60);
                let res = jeikcode_daemon::run_server(jeikcode_daemon::ServerOpts {
                    host,
                    port,
                    idle_timeout_secs: idle,
                    webui_tokens,
                    quiet: false,
                    working_dir_override: None,
                    prebound_listener: None,
                    prebound_dual_stack_v6: None,
                    app_user_id: None,
                    startup_footer: None,
                    yolo: false,
                    ephemeral_remote_state: false,
                })
                .await;
                if let Err(e) = res {
                    eprintln!("Fatal: daemon server error: {e:#}");
                    return Ok(1);
                }
                return Ok(0);
            }
            Commands::Webui {
                mut port,
                mut host,
                no_open,
                token,
            } => {
                HEADLESS_MODE.store(true, Ordering::Relaxed);
                if let Some(inherited_host) = jeikcode_updater::restart_listen_host_from_env() {
                    host = inherited_host;
                }
                if let Some(inherited) = jeikcode_updater::restart_listen_port_from_env() {
                    port = inherited;
                }
                let token = inherited_token.clone().or(token);
                let msg =
                    jeikcode_daemon::ensure_webui(&host, port, !no_open, token.as_deref(), None)
                        .await;
                eprintln!("{msg}");
                // server 是后台 task；有控制台时等 Ctrl+C，没有控制台时一直听着。
                wait_until_webui_stopped().await;
                return Ok(0);
            }
            Commands::Serve {
                mut host,
                mut port,
                dir,
                token,
                mut no_token,
                yolo,
                idle_timeout,
            } => {
                HEADLESS_MODE.store(true, Ordering::Relaxed);
                if let Some(inherited_host) = jeikcode_updater::restart_listen_host_from_env() {
                    host = inherited_host;
                }
                if let Some(inherited) = jeikcode_updater::restart_listen_port_from_env() {
                    port = inherited;
                }
                if let Some(inherited_nt) = jeikcode_updater::take_restart_no_token() {
                    no_token = inherited_nt;
                }
                let token = if no_token {
                    None
                } else {
                    inherited_token.clone().or(token)
                };
                let code =
                    run_serve_mode(host, port, dir, no_token, token, yolo, idle_timeout).await;
                return Ok(code);
            }
            Commands::Attach {
                url,
                token,
                no_open,
            } => {
                HEADLESS_MODE.store(true, Ordering::Relaxed);
                let code = match attach_to_server(&url, token.as_deref(), no_open).await {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("attach: {e:#}");
                        1
                    }
                };
                return Ok(code);
            }
            Commands::Init { dir, force } => {
                HEADLESS_MODE.store(true, Ordering::Relaxed);
                let exit_code = run_init_command(dir, force);
                return Ok(exit_code);
            }
            Commands::Acp => {
                // stdout is the ACP JSON-RPC channel — no banner or diagnostic output here.
                HEADLESS_MODE.store(true, Ordering::Relaxed);
                // Load config the same way the TUI path does so provider/model resolution
                // is identical (honors --provider, --model, and config.toml).
                let config_path = cli.config.clone().unwrap_or_else(Config::default_path);
                let mut config = if config_path.exists() {
                    Config::load(&config_path).unwrap_or_default()
                } else {
                    Config::default()
                };
                config.apply_env_provider_fallback(cli.provider.as_deref());
                apply_cli_runtime_overrides(
                    &mut config,
                    cli.provider.as_deref(),
                    cli.model.as_deref(),
                );
                let working_dir = resolve_working_dir(cli.dir.clone());
                jeikcode_capabilities::provider::spawn_models_dev_catalog_refresh();
                let runtime_cfg = runtime_config_from(
                    &config,
                    &working_dir,
                    cli.provider.as_deref(),
                    cli.dangerously_skip_permissions,
                    // ACP sessions are interactive: approval prompts park until the
                    // client answers (not fail-closed like headless -p).
                    true,
                );
                // Honor `--dangerously-skip-permissions`: auto-approve kernel approval
                // requests in the turn loop instead of round-tripping to the client.
                let auto_approve = runtime_cfg.dangerously_skip_permissions;
                // The factory creates and binds a distinct authenticated provider for
                // every ACP session. Sharing one pre-built provider would pin gateway
                // session affinity to whichever session bound it first.
                let provider_factory = jeikcode_daemon::coding_provider_factory();
                let engine = jeikcode::acp::engine::EngineConfig::from_coding_config(
                    runtime_cfg.agent_config(),
                );
                return jeikcode::acp::serve_stdio(jeikcode::acp::AcpServeOptions {
                    engine: Some(engine),
                    provider_factory: Some(provider_factory),
                    auto_approve,
                })
                .await
                .map(|_| 0);
            }
            Commands::Schedule(sub) => {
                // Handled here (not via the generic `other` arm) so the executor's
                // exit code survives: `schedule run` returns 0/1/130 and the OS
                // scheduler keys failure detection on it. The generic arm collapses
                // every Ok to 0, which would report every scheduled run as success.
                HEADLESS_MODE.store(true, Ordering::Relaxed);
                let code = schedule_cmd::handle_schedule(sub).await?;
                return Ok(code);
            }
            Commands::Server(sub) => {
                HEADLESS_MODE.store(true, Ordering::Relaxed);
                server_cmd::handle_server(&sub)?;
                return Ok(0);
            }
            Commands::Storage(sub) => {
                HEADLESS_MODE.store(true, Ordering::Relaxed);
                storage_cmd::handle_storage(&sub)?;
                return Ok(0);
            }
            Commands::SyncConfig { auto } => {
                let home = jeikcode_config::Config::config_dir();
                let diffs = jeikcode::config_sync::scan_jeikcode_config_diffs(&home);
                if auto {
                    let _ = jeikcode::config_sync::apply_selected_diffs(diffs);
                } else if !diffs.is_empty() {
                    let _ = jeikcode::config_sync::prompt_interactive_config_sync(diffs);
                }
                let _ = jeikcode::config_sync::set_last_seen_version(
                    &home,
                    &jeikcode::config_sync::current_assets_marker(),
                );
                return Ok(0);
            }
            other => {
                return handle_command(other).await.map(|_| 0);
            }
        }
    }

    // Top-level shorthand: `jeikcode --host/--hosts --port [--token|--no-token]`
    // (no subcommand) → same as `jeikcode serve ...`. Requires --host and/or --port
    // so a lone flag cannot accidentally start a network server.
    if cli.host.is_some() || cli.port.is_some() {
        HEADLESS_MODE.store(true, Ordering::Relaxed);
        let mut host = cli.host.clone().unwrap_or_else(|| "0.0.0.0".to_string());
        let mut port = cli.port.unwrap_or(4096);
        let mut no_token = cli.no_token;
        if let Some(inherited_host) = jeikcode_updater::restart_listen_host_from_env() {
            host = inherited_host;
        }
        if let Some(inherited) = jeikcode_updater::restart_listen_port_from_env() {
            port = inherited;
        }
        if let Some(inherited_nt) = jeikcode_updater::take_restart_no_token() {
            no_token = inherited_nt;
        }
        let token = if no_token {
            None
        } else {
            inherited_token.clone().or_else(|| cli.token.clone())
        };
        let code = run_serve_mode(host, port, cli.dir.clone(), no_token, token, cli.yolo, 0).await;
        return Ok(code);
    }

    // Default: start TUI

    let config_path = cli.config.clone().unwrap_or_else(Config::default_path);

    // FIRST-RUN seed for offline / managed deploys (e.g. a government intranet
    // that ships a bundled default config): if the user has no config yet and a
    // `--seed-config <path>` (or `JEIKCODE_SEED_CONFIG` env) source is given, copy
    // it into place once. No-op when a config already exists, so it's safe for the
    // launcher to always pass. Any failure is non-fatal → normal onboarding.
    let seed_source = cli.seed_config.clone().or_else(|| {
        std::env::var_os("JEIKCODE_SEED_CONFIG")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    });
    match jeikcode_config::config::Config::seed_user_config(&config_path, seed_source.as_deref()) {
        jeikcode_config::config::SeedOutcome::Seeded => {
            if let Some(src) = seed_source.as_deref() {
                eprintln!(
                    "[seed] initialized {} from {}",
                    config_path.display(),
                    src.display()
                );
            }
        }
        jeikcode_config::config::SeedOutcome::Invalid(e) => {
            eprintln!("Warning: --seed-config ignored (not a valid config): {e}");
        }
        jeikcode_config::config::SeedOutcome::IoError(e) => {
            eprintln!("Warning: --seed-config could not be applied: {e}");
        }
        // AlreadyConfigured / NoSource → nothing to do, stay quiet.
        _ => {}
    }

    // 初次安装或资产文件全为空时，TUI 与 WebUI 共用同一套静默全量默认资产引导，并写入版本指纹标记，
    // 避免先开 TUI 再开 WebUI 时出现资产/引导状态不同步或误弹更新差异窗口。
    if !jeikcode_config::config::runtime_state::is_dead() {
        let home = jeikcode_config::config::Config::config_dir();
        let _ = jeikcode::config_sync::seed_initial_assets_if_empty(&home);
        jeikcode_capabilities::session::spawn_post_upgrade_cleanup(home, env!("CARGO_PKG_VERSION"));
    }

    let config_load_start = std::time::Instant::now();
    let (mut config, config_startup_notice) = if config_path.exists() {
        match Config::load_with_diagnostics(&config_path) {
            Ok((config, warnings)) if warnings.is_empty() => (config, None),
            Ok((config, warnings)) => {
                let warning_list = warnings
                    .iter()
                    .map(|warning| format!("  - {warning}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let notice = format!(
                    "Some provider sections in {} could not be loaded:\n{}",
                    config_path.display(),
                    warning_list
                );
                eprintln!("Warning: {notice}");
                (config, Some(notice))
            }
            Err(error) => {
                let notice = format!(
                    "Failed to load {} ({error}); using default configuration.",
                    config_path.display()
                );
                eprintln!("Warning: {notice}");
                (Config::default(), Some(notice))
            }
        }
    } else {
        // No config yet — TUI Welcome screen will guide first-run setup
        (Config::default(), None)
    };
    tracing::info!(
        target: "jeikcode::startup",
        stage = "config_load",
        elapsed_ms = config_load_start.elapsed().as_millis() as u64,
        total_ms = run_start.elapsed().as_millis() as u64,
        "startup stage completed"
    );
    jeikcode_config::proxy::apply_process_proxy_config(&config.network.proxy);

    // ── i18n locale ──
    // Locale was already pre-resolved above (before clap parse) so --help
    // could be localised. Re-resolve with the full config (which may specify
    // a language key) to honour config-over-env priority.
    let locale = jeikcode_tuix::i18n::resolve_initial_locale(cli.lang.as_deref(), config.language);
    jeikcode_tuix::i18n::set_locale(locale);

    config.apply_env_provider_fallback(cli.provider.as_deref());
    apply_cli_runtime_overrides(&mut config, cli.provider.as_deref(), cli.model.as_deref());

    let working_dir = resolve_working_dir(cli.dir.clone());

    // Determine if we're running in headless mode BEFORE loading MCP.
    // Headless mode requires MCP tools immediately; TUI can load them in background.
    let is_headless = cli.prompt.is_some() || cli.prompt_file.is_some();

    // Continue the previous session only when the user explicitly opts
    // in via `-c` / `--continue`. Bare `jeikcode` starts a fresh
    // session — no auto-resume, no scrollback replay. Users who want to
    // pick a specific older session can still use `/resume` inside the
    // TUI.
    let resume_session_id =
        resolve_resume_session_id(&working_dir, cli.continue_last, cli.resume.as_deref())?;

    // The native runtime builds its own provider + tools from
    // config, so the `tool_registry`/`tool_context` assembled above are no longer
    // wired to an agent loop; they remain constructed (unchanged lifetime) pending
    // a follow-up cleanup.
    jeikcode_capabilities::provider::spawn_models_dev_catalog_refresh();
    tracing::info!(
        target: "jeikcode::startup",
        stage = "pricing_refresh_spawned",
        spawned = true,
        total_ms = run_start.elapsed().as_millis() as u64,
        "optional metadata refresh detached from startup"
    );
    let mut runtime_cfg = runtime_config_from(
        &config,
        &working_dir,
        cli.provider.as_deref(),
        cli.dangerously_skip_permissions,
        // Interactive (TUI) ⇒ approvals park until answered; headless (`-p`) keeps the
        // fail-closed timeout so an unanswered approval can't park the run forever.
        !is_headless,
    );
    runtime_cfg.next_prompt_suggestions = false;
    let model_name = runtime_cfg.model.clone();
    let provider_bootstrap = if is_headless {
        jeikcode_coding::ProviderBootstrap::Required
    } else {
        interactive_provider_bootstrap(&runtime_cfg)
    };
    let runtime_start = std::time::Instant::now();
    let (native_runtime, native_coding_cfg, continued_session) = spawn_native_cli_runtime(
        &runtime_cfg,
        resume_session_id,
        provider_bootstrap,
        !is_headless,
        // TUI-only: the interactive checkpoint replaces the hard round-cap
        // error. Headless (`-p`) keeps the fail-closed hard error (no picker).
        !is_headless,
        // Headless (`-p`) cannot answer interactive `request_user_input` cards.
        !is_headless,
    )
    .await?;
    tracing::info!(
        target: "jeikcode::startup",
        stage = "runtime_start",
        elapsed_ms = runtime_start.elapsed().as_millis() as u64,
        total_ms = run_start.elapsed().as_millis() as u64,
        "startup stage completed"
    );
    // TUI replay remains a presentation projection during S4; runtime resume above
    // has already converged and loaded the native snapshot under one lease.
    let resume_project_bucket =
        jeikcode_capabilities::session::SessionManager::project_hash(&working_dir);
    let session_to_continue = match continued_session
        .as_ref()
        .map(|session| session.id.as_str())
    {
        Some(id) => jeikcode_daemon::legacy_convert::load_catalog_session_view_in_project(
            &resume_project_bucket,
            id,
        )?,
        None => None,
    }
    .map(jeikcode_tuix::session::Session::from_catalog_view)
    .transpose()?;
    let session_startup_notice = continued_session
        .as_ref()
        .and_then(|session| {
            session
                .forked_from
                .as_deref()
                .map(|source_id| (source_id, session.id.as_str()))
        })
        .map(|(source_id, fork_id)| {
            jeikcode_tuix::i18n::t(jeikcode_tuix::i18n::Msg::SessionBusyForked {
                source_id,
                fork_id,
            })
            .into_owned()
        });
    let startup_notice = merge_startup_notices(config_startup_notice, session_startup_notice);
    let (mut native_headless_runtime, mut native_tui_runtime) = if is_headless {
        (Some(native_runtime), None)
    } else {
        (None, Some((native_runtime, native_coding_cfg)))
    };

    // Spawner for in-TUI session switches (/session, /bg, disk /resume): each one
    // builds a fresh native runtime from the CURRENT in-process config. A launch-time
    // `--provider` is applied to that config above, so the override remains authoritative
    // for live views and subsequent runtime respawns without being persisted to disk.
    let runtime_spawn_override: jeikcode_tuix::RuntimeSpawnOverride = {
        // Capture the bypass flag so in-TUI re-spawns also honor
        // --dangerously-skip-permissions — not just the launch handle.
        let skip_perms = cli.dangerously_skip_permissions;
        std::sync::Arc::new(
            move |config: &jeikcode_config::config::Config,
                  working_dir: &std::path::Path,
                  session: &jeikcode_tuix::session::Session| {
                let mut runtime_cfg = runtime_config_from(
                    config,
                    working_dir,
                    None,
                    skip_perms,
                    // In-TUI re-spawns (/session, /bg, /resume) are always interactive.
                    true,
                );
                // TUI-only: a `max_rounds` hit becomes the interactive
                // continue/stop checkpoint (the render arm lives in the TUI
                // event loop). `spawn_deferred_tui_runtime` is only ever the
                // in-TUI respawn factory, so this is never a headless path.
                runtime_cfg.round_cap_checkpoint = true;
                runtime_cfg.next_prompt_suggestions = false;
                spawn_deferred_tui_runtime(runtime_cfg, session)
            },
        )
    };

    // Resolve effective prompt: --prompt-file reads from disk; -p is inline.
    // clap's conflicts_with ensures `-p` and `--prompt-file` can't both be given.
    let effective_prompt: Option<String> = match (cli.prompt.as_ref(), cli.prompt_file.as_ref()) {
        (Some(p), None) => Some(p.clone()),
        (None, Some(path)) => match std::fs::read_to_string(path) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!(
                    "error: failed to read --prompt-file {}: {}",
                    path.display(),
                    e
                );
                std::process::exit(2);
            }
        },
        (None, None) => None,
        (Some(_), Some(_)) => unreachable!("clap conflicts_with prevents this"),
    };

    // Incremental refresh only when `.jeikcode/codegraph` already exists and
    // is non-empty. Missing graphs are never auto-created (no walk of `~` / `/`).
    jeikcode_capabilities::codeintel::prewarm_code_index(&working_dir);

    // Headless mode: -p / --prompt-file triggers non-interactive execution.
    let exit_code = if let Some(prompt) = effective_prompt {
        let verbose = cli.verbose || force_verbose;
        let capture = false;
        let engine_runtime = native_headless_runtime
            .take()
            .expect("native headless runtime built above");
        match run_native_headless(
            true,
            engine_runtime,
            prompt,
            cli.provider.as_deref(),
            verbose,
            capture,
            working_dir.clone(),
            cli.dangerously_skip_permissions,
            is_admin,
            false, // strict_unattended=false: preserve -p behaviour exactly
        )
        .await
        {
            Err(e) => Err(e),
            Ok((ec, _captured)) => Ok::<i32, anyhow::Error>(ec),
        }
    } else {
        // Fire-and-forget: spawn a setsid'd subprocess to stage the next
        // release if one is out. Detached so a Ctrl+C in this parent doesn't
        // also kill the download — that was the whole reason "exit and come
        // back" wasn't picking up v_next on short sessions. Only armed when
        // the user hasn't opted out via `auto_update = false` AND we're not
        // running as `jeikcode.bak` (backup should stay pinned; see the
        // `is_running_as_backup` guard up top).
        // In distro-pm (HarmonyBrew) builds the package manager owns
        // upgrades, so skip spawning the detached prep process entirely —
        // `prepare_deferred_upgrade` would no-op anyway.
        if config.auto_update
            && !jeikcode_capabilities::provider::offline_mode_enabled()
            && !jeikcode_config::config::runtime_state::is_dead()
            && !is_running_as_backup()
            && !cli.dev
            && !jeikcode_updater::is_package_managed()
        {
            // Fork channel: auto_update=true stages a newer build from the
            // built-in fork release channel (local-dev branch) or the
            // env/config override. No signer gate — the fork's releases are
            // plain binaries with manifest sha256 verification.
            spawn_detached_upgrade_prep();

            let poll_interval_secs = config.auto_update_interval_mins.max(1) * 60;
            tokio::spawn(async move {
                let mut interval =
                    tokio::time::interval(std::time::Duration::from_secs(poll_interval_secs));
                interval.tick().await;
                loop {
                    interval.tick().await;
                    spawn_detached_upgrade_prep();
                }
            });
        }

        // Redirect fd 2 → $JEIKCODE_HOME/stderr.log before the TUI takes
        // ownership of the terminal. NSPasteboard deprecation warnings
        // (arboard clipboard polling, ~1.5 s interval) and any other
        // rogue C-lib stderr writes would otherwise land at the raw-mode
        // cursor position, painting into the input box.
        //
        // Only fires here — the TUI branch. Headless (-p/--prompt-file)
        // leaves stderr pointing at the real terminal so the user sees
        // actual errors in their shell/CI output.
        redirect_stderr_to_log_file();

        // The runtime task already runs the engine behind this handle; the TUI
        // drives it. In-TUI /session and /resume spawn via
        // runtime_spawn_override.
        let (runtime, coding_cfg) = native_tui_runtime
            .take()
            .expect("native TUI runtime built above");
        let tui_runtime = into_tui_native_runtime(runtime, coding_cfg);
        // A running session owns its resolved provider/model. Shared config
        // changes only define the default for sessions opened afterwards;
        // they must not retarget an already-open runtime.
        jeikcode_tuix::register_cli_path_installer(jeikcode_tuix::CliPathInstaller {
            is_on_path: jeikcode::self_cli::is_cli_on_path,
            install_to_path: jeikcode::self_cli::install_current_cli_to_path,
        });
        let provider_selection_mode = jeikcode_tuix::ProviderSelectionMode::Pinned;
        tracing::info!(
            target: "jeikcode::startup",
            stage = "tui_enter",
            total_ms = run_start.elapsed().as_millis() as u64,
            "handing control to TUI"
        );
        match jeikcode_tuix::run(
            config,
            model_name,
            provider_selection_mode,
            jeikcode_config::ConfigStore::new(config_path.clone()),
            tui_runtime,
            runtime_spawn_override,
            working_dir,
            session_to_continue,
            startup_notice,
            cli.dangerously_skip_permissions,
            is_admin,
            cli.initial_prompt,
        )
        .await
        {
            Ok(()) => Ok(0),
            Err(e) => Err(e.into()),
        }
    };

    exit_code
}

fn spawn_deferred_tui_runtime(
    cfg: jeikcode_coding::CodingRuntimeConfig,
    session: &jeikcode_tuix::session::Session,
) -> jeikcode_tuix::SpawnedRuntime {
    let session_id = session.id.as_str().to_string();
    let snapshot = session.to_conversation_snapshot();
    // Base agent config for the VL preprocessor's one-off provider builds,
    // derived from this runtime's config before `cfg` is moved into the spawn.
    let vl_base = cfg.agent_config();
    let (native_control, mut events, runtime_state) =
        jeikcode_daemon::spawn_native_runtime_for_session_deferred_with_preprocessor(
            cfg,
            session_id.clone(),
            snapshot,
            Some(std::sync::Arc::new(
                crate::vision::VlImagePreprocessor::new(
                    jeikcode_daemon::coding_provider_factory(),
                    vl_base,
                ),
            )),
        );
    let control = jeikcode_tuix::RuntimeControl::deferred(native_control, runtime_state);
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if event_tx
                .send(jeikcode_tuix::RuntimeEventPayload::SequencedNative(event))
                .is_err()
            {
                break;
            }
        }
    });
    jeikcode_tuix::SpawnedRuntime {
        endpoint: jeikcode_tuix::RuntimeEndpoint { native: control },
        event_rx,
        session_id: Some(session_id),
    }
}

fn into_tui_native_runtime(
    runtime: jeikcode_coding::CodingRuntime,
    _coding_cfg: jeikcode_coding::CodingAgentConfig,
) -> jeikcode_tuix::SpawnedRuntime {
    let session_id = runtime.session.as_ref().map(|session| session.id.clone());
    let jeikcode_coding::CodingRuntime {
        handle,
        mut events,
        task,
        ..
    } = runtime;
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
    let control =
        jeikcode_tuix::RuntimeControl::ready_with_event_tx(handle.clone(), event_tx.clone());
    let control_for_events = control.clone();
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if event_tx
                .send(jeikcode_tuix::RuntimeEventPayload::SequencedNative(event))
                .is_err()
            {
                break;
            }
        }
        let _ = task.await;
        control_for_events.detach_delivery_event_tx();
    });
    jeikcode_tuix::SpawnedRuntime {
        endpoint: jeikcode_tuix::RuntimeEndpoint { native: control },
        event_rx,
        session_id,
    }
}

/// On macOS the NSPasteboard runtime prints deprecation warnings to
/// stderr when arboard calls into AppKit (via clipboard polling for
/// the "ctrl+v to paste image" hint). In raw mode, stderr shares the
/// TTY with the TUI paint stream, so those warnings paint into the
/// input box at whatever cursor row happens to be active. Other libs
/// (LSP, MCP shells) can leak the same way.
///
/// Redirect fd 2 to `$JEIKCODE_HOME/stderr.log` once we know we're
/// entering interactive TUI mode. plain / headless / piped paths
/// don't call this — they want stderr to reach the terminal so the
/// user sees real errors.
///
/// Best-effort: if the home dir can't be created or the file can't
/// be opened, do nothing and let stderr leak (the original bug); we
/// don't want to take down jeikcode startup because logging failed.
#[cfg(unix)]
fn redirect_stderr_to_log_file() {
    use std::os::unix::io::AsRawFd;
    let logs_dir = jeikcode_config::Config::config_dir().join("logs");
    if std::fs::create_dir_all(&logs_dir).is_err() {
        return;
    }
    let stderr_path = logs_dir.join("stderr.log");
    // Cap stderr.log at 5 MiB with one `.old` backup so noisy child libs never grow unboundedly.
    if std::fs::metadata(&stderr_path).is_ok_and(|m| m.len() >= 5 * 1024 * 1024) {
        let _ = std::fs::rename(&stderr_path, logs_dir.join("stderr.log.old"));
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&stderr_path)
    else {
        return;
    };
    // Write a session marker so users can see in stderr.log where
    // each jeikcode session starts — helps separate one run's noise
    // from another's when grepping for actual problems.
    // Use epoch seconds (std::time only — no chrono dep needed).
    let epoch_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let marker = format!("\n--- jeikcode session start (unix={epoch_secs}) ---\n");
    let _ = std::io::Write::write_all(&mut std::io::BufWriter::new(&file), marker.as_bytes());
    // SAFETY: dup2 swaps the file descriptor table entry for fd 2
    // to point at `file`'s underlying fd. This is a standard, safe
    // operation; the worst case (dup2 fails) is the redirect doesn't
    // happen and we log nothing — same as the no-redirect baseline.
    unsafe {
        libc::dup2(file.as_raw_fd(), libc::STDERR_FILENO);
    }
    // Intentionally keep `file` alive via the dup2 — the kernel
    // holds a reference to the underlying inode, so even after
    // `file` is dropped, fd 2 stays pointing at the same file.
    // No need to std::mem::forget.
}

#[cfg(not(unix))]
fn redirect_stderr_to_log_file() {
    // Windows: NSPasteboard is mac-only; arboard on Windows uses
    // OpenClipboard which doesn't NSLog. Not a known leak path.
    // No-op for now; revisit if a similar Windows issue surfaces.
}

/// The persistent tracing log path: `<config_dir>/logs/jeikcode.log`. Pure so the
/// join rule is unit-testable; the config dir is resolved by `Config::config_dir()`
/// (the single effective-user rule, `JEIKCODE_HOME` first), so the log always lands
/// next to config/sessions.
#[cfg(test)]
fn jeikcode_log_path(config_dir: std::path::PathBuf) -> std::path::PathBuf {
    jeikcode_daemon::logging::process_log_path(&config_dir, "jeikcode.log")
}

/// Install a global tracing subscriber that writes to `<config_dir>/logs/jeikcode.log`.
fn init_file_logging() {
    jeikcode_daemon::logging::init_process_file_logging("jeikcode.log", "jeikcode");
}

/// Apply launch-time provider/model overrides to the process-owned config.
///
/// The runtime already resolves `--provider` directly, but TUI respawns and live views
/// read `config.default_provider`. Keeping those two sources different makes the footer
/// correct while synchronized WebUI tabs expose and reload the wrong provider. This is
/// deliberately in-memory only; persistence remains owned by `/model` and WebUI settings.
fn apply_cli_runtime_overrides(
    config: &mut jeikcode_config::config::Config,
    provider_override: Option<&str>,
    model_override: Option<&str>,
) {
    let provider_name = provider_override
        .map(str::to_string)
        // Fall back to the canonical active selection (new-schema `default_model`
        // then legacy `default_provider`), not `default_provider` alone.
        .or_else(|| config.effective_model_selection())
        .unwrap_or_default();
    // Route the optional `--model` override to whichever schema holds the
    // selection (legacy `[providers.*]` or new-schema `[models.*]`); bail if the
    // selection is unknown so `--provider bogus` is a no-op as before.
    if let Some(model) = model_override {
        if let Some(p) = config.providers.get_mut(&provider_name) {
            p.model = model.to_string();
        } else if let Some(m) = config.models.get_mut(&provider_name) {
            m.model = model.to_string();
        } else {
            return;
        }
    } else if !config.selection_exists(&provider_name) {
        return;
    }
    if provider_override.is_some() {
        // `default_model` is canonical (`effective_model_selection` prefers it);
        // sync the legacy field too so a new-schema override takes effect.
        config.default_model = Some(provider_name.clone());
        config.default_provider = provider_name;
    }
}

/// Derive the coding runtime config from the current config + working dir.
/// Shared by the initial runtime and the in-TUI runtime-spawn override so
/// both resolve the provider identically.
///
/// `provider_override` is the `--provider` flag: it must flow through the SAME
/// `active_provider` resolution (honor the override, fall back when the default
/// points to a deleted section). Reading `default_provider` directly silently
/// ignored `--provider`, so a headless `--provider X` run picked the config
/// default instead of X.
pub(crate) fn runtime_config_from(
    config: &jeikcode_config::config::Config,
    working_dir: &std::path::Path,
    provider_override: Option<&str>,
    dangerously_skip_permissions: bool,
    interactive: bool,
) -> jeikcode_coding::CodingRuntimeConfig {
    let mut runtime = jeikcode_coding::CodingRuntimeConfig::from_config(
        config,
        working_dir,
        provider_override,
        dangerously_skip_permissions,
        interactive,
    );
    // The process locale has already resolved CLI `--lang` > config > env.
    runtime.preferred_language = Some(jeikcode_tuix::i18n::current_locale());
    runtime
}

/// Select the interactive startup mode through the same unified provider/model
/// resolution result that will be assembled by the runtime.
///
/// Inspecting the raw config here would either see only the legacy schema or
/// repeat resolution with subtly different fallback behavior. `runtime_cfg`
/// already owns the exact resolved provider/model for this spawn.
fn interactive_provider_bootstrap(
    runtime_cfg: &jeikcode_coding::CodingRuntimeConfig,
) -> jeikcode_coding::ProviderBootstrap {
    if !runtime_cfg.model.is_empty() {
        jeikcode_coding::ProviderBootstrap::RecoverAuthentication
    } else {
        jeikcode_coding::ProviderBootstrap::Unavailable(
            jeikcode_coding::ProviderUnavailableReason::NotConfigured,
        )
    }
}

fn resolve_resume_session_id(
    working_dir: &Path,
    continue_last: bool,
    resume: Option<&str>,
) -> Result<Option<String>> {
    if continue_last {
        return Ok(
            jeikcode_daemon::legacy_convert::catalog_for_project(working_dir)?
                .into_iter()
                .find(|entry| entry.message_count > 0)
                .map(|entry| entry.id),
        );
    }
    let Some(raw) = resume else {
        return Ok(None);
    };
    let target = raw.trim();
    if target.is_empty() {
        anyhow::bail!("--resume requires a non-empty session ID");
    }
    let entries = jeikcode_daemon::legacy_convert::catalog_for_project(working_dir)?;
    if target.eq_ignore_ascii_case("latest") {
        return entries
            .into_iter()
            .find(|entry| entry.message_count > 0)
            .map(|entry| Some(entry.id))
            .ok_or_else(|| {
                anyhow::anyhow!("no previous session found in {}", working_dir.display())
            });
    }
    if let Some(exact) = entries.iter().find(|entry| entry.id == target) {
        return Ok(Some(exact.id.clone()));
    }
    let matches: Vec<_> = entries
        .into_iter()
        .filter(|entry| entry.id.starts_with(target))
        .collect();
    match matches.len() {
        1 => Ok(Some(matches[0].id.clone())),
        0 => anyhow::bail!("session `{target}` not found in {}", working_dir.display()),
        n => anyhow::bail!("session prefix `{target}` is ambiguous ({n} matches)"),
    }
}

pub(crate) async fn spawn_native_cli_runtime(
    cfg: &jeikcode_coding::CodingRuntimeConfig,
    resume_session_id: Option<String>,
    bootstrap: jeikcode_coding::ProviderBootstrap,
    fork_on_session_in_use: bool,
    // TUI-only opt-in: turn a `max_rounds` hit into the interactive
    // continue/stop checkpoint. The checkpoint render arm lives in the TUI
    // event loop, so headless (`-p`) callers pass `false` — otherwise the
    // kernel would emit a checkpoint Request with no requester and fail-closed.
    round_cap_checkpoint: bool,
    // Interactive callers mount `request_user_input`; headless callers (`-p`,
    // scheduled runs) disable it so the model never calls a tool that can only
    // return `Null`.
    allow_request_user_input: bool,
) -> anyhow::Result<(
    jeikcode_coding::CodingRuntime,
    jeikcode_coding::CodingAgentConfig,
    Option<ContinuedCliSession>,
)> {
    let mut agent = cfg.agent_config();
    agent.round_cap_checkpoint = round_cap_checkpoint;
    let (session, imported_lease, continued_session) = match resume_session_id {
        Some(id) => {
            let manager =
                jeikcode_capabilities::session::SessionManager::for_project(&agent.working_dir);
            match manager.acquire_lease(&id) {
                Ok(lease) => {
                    jeikcode_daemon::legacy_convert::converge_session(&manager, &lease)?;
                    (
                        jeikcode_coding::SessionMode::Resume(id.clone()),
                        Some(lease),
                        Some(ContinuedCliSession {
                            id,
                            forked_from: None,
                        }),
                    )
                }
                Err(error) if should_fork_busy_continue(fork_on_session_in_use, &error) => {
                    let fork_id = uuid::Uuid::new_v4().to_string();
                    let (forked, lease) = manager.fork_native_session(
                        &id,
                        &fork_id,
                        jeikcode_capabilities::session::now_ms(),
                    )?;
                    (
                        jeikcode_coding::SessionMode::Resume(forked.meta.id.clone()),
                        Some(lease),
                        Some(ContinuedCliSession {
                            id: forked.meta.id,
                            forked_from: Some(id),
                        }),
                    )
                }
                Err(error) => return Err(error.into()),
            }
        }
        None => (jeikcode_coding::SessionMode::Fresh, None, None),
    };
    // 与进程内 `/webui` server 及恢复路径共用统一 PrepareOptions 构造逻辑（含同一 daemon_boot_id）。
    let mut prepare = jeikcode_daemon::native_prepare_options(
        session,
        &cfg.working_dir,
        cfg.mcp,
        None,
        None,
        false,
    );
    if !allow_request_user_input {
        prepare.request_user_input = false;
    }
    let start = jeikcode_coding::CodingRuntimeStart {
        agent: agent.clone(),
        prepare,
        provider_factory: jeikcode_daemon::coding_provider_factory(),
        plugin_hooks: jeikcode_daemon::installed_plugin_hook_source(),
        // Restore the TUI's VL image recognition (dropped when the legacy
        // bridge was retired): convert images to text for non-vision models
        // inside the async turn, so it never blocks the UI. See `vision`.
        image_preprocessor: Some(std::sync::Arc::new(
            crate::vision::VlImagePreprocessor::new(
                jeikcode_daemon::coding_provider_factory(),
                agent.clone(),
            ),
        )),
    };
    let runtime = match imported_lease {
        Some(lease) => {
            jeikcode_coding::CodingRuntime::start_with_session_lease(start, bootstrap, lease).await
        }
        None => jeikcode_coding::CodingRuntime::start_with_bootstrap(start, bootstrap).await,
    }
    .map_err(anyhow::Error::new)?;
    if cfg.dangerously_skip_permissions {
        runtime
            .handle
            .set_mode(jeikcode_coding::RuntimeMode::Auto)
            .await
            .map_err(anyhow::Error::new)?;
    }
    Ok((runtime, agent, continued_session))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ContinuedCliSession {
    id: String,
    forked_from: Option<String>,
}

fn should_fork_busy_continue(
    fork_on_session_in_use: bool,
    error: &jeikcode_capabilities::session::SessionStoreError,
) -> bool {
    fork_on_session_in_use
        && matches!(
            error,
            jeikcode_capabilities::session::SessionStoreError::SessionInUse { .. }
        )
}

/// Decide whether to auto-approve a headless approval request.
///
/// A request only reaches this point when a gate (BashWorkspaceGate /
/// ApprovalMiddleware) already escalated the tool call — i.e. it is NOT
/// trivially safe.  `-p` (skip_permissions) blanket-approves bash; scheduled
/// runs (strict_unattended=true) refuse everything because no human is present
/// to vet a destructive or out-of-workspace command.
pub(crate) fn headless_auto_approve(
    strict_unattended: bool,
    skip_permissions: bool,
    tool: &str,
) -> bool {
    if strict_unattended {
        return false; // scheduled: deny everything that was escalated to approval
    }
    skip_permissions || jeikcode_capabilities::tools::is_shell_tool_name(tool) // -p: current behaviour unchanged
}

pub(crate) async fn run_native_headless(
    notify_enabled: bool,
    runtime: jeikcode_coding::CodingRuntime,
    prompt: String,
    _provider_name: Option<&str>,
    verbose: bool,
    capture: bool,
    working_dir: PathBuf,
    skip_permissions: bool,
    is_admin: bool,
    strict_unattended: bool,
) -> Result<(i32, Option<String>)> {
    use jeikcode_capabilities::tools::{ApprovalRequest, ApprovalResponse, APPROVAL_KIND};
    use jeikcode_coding::{CodingRuntimeEvent, TurnCompletion, UserInput};
    use jeikcode_kernel::event::{AgentEvent as KernelEvent, StopReason};

    HEADLESS_MODE.store(true, Ordering::Relaxed);
    if skip_permissions {
        eprintln!(
            "{}",
            jeikcode_config::i18n::t(jeikcode_config::i18n::Msg::BypassWarningHeadless)
        );
    }
    if is_admin {
        eprintln!(
            "{}",
            jeikcode_config::i18n::t(jeikcode_config::i18n::Msg::AdminWarningHeadless)
        );
    }

    if verbose {
        if let Some(ref s) = runtime.session {
            eprintln!("[session] {}", s.id);
        }
    }
    let jeikcode_coding::CodingRuntime {
        handle,
        mut events,
        task,
        ..
    } = runtime;
    handle
        .wait_mcp_ready(jeikcode_capabilities::mcp::CONNECT_TIMEOUT)
        .await
        .map_err(anyhow::Error::new)?;
    handle
        .submit(UserInput::from(prompt))
        .await
        .map_err(anyhow::Error::new)?;
    let started = std::time::Instant::now();
    let mut captured = capture.then(String::new);
    let mut last_text_ended_with_newline = true;
    let mut tool_calls = 0usize;
    let mut total_tokens = 0usize;
    let mut rounds = 0usize;
    let mut had_denial = false;
    let mut exit_code = 0;
    let mut saw_turn_terminal = false;
    let mut thinking_line_open = false;

    fn close_native_thinking(open: &mut bool) {
        let mut output = String::new();
        close_thinking_chunk(&mut output, open);
        if !output.is_empty() {
            eprint!("{output}");
            let _ = io::stderr().flush();
        }
    }

    async fn wait_headless_shutdown_signal() -> i32 {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let mut sigterm = signal(SignalKind::terminate()).ok();
            let mut sigint = signal(SignalKind::interrupt()).ok();
            tokio::select! {
                _ = async {
                    if let Some(ref mut s) = sigterm {
                        let _ = s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => 143,
                _ = async {
                    if let Some(ref mut s) = sigint {
                        let _ = s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => 130,
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
            130
        }
    }

    let mut signal_exit_code: Option<i32> = None;
    let mut cancel_flush_deadline: Option<tokio::time::Instant> = None;
    let shutdown_fut = wait_headless_shutdown_signal();
    tokio::pin!(shutdown_fut);

    loop {
        let envelope = tokio::select! {
            biased;
            code = &mut shutdown_fut, if signal_exit_code.is_none() => {
                signal_exit_code = Some(code);
                close_native_thinking(&mut thinking_line_open);
                eprintln!("[signal] received shutdown signal (exit {code}), cancelling turn...");
                cancel_flush_deadline = Some(
                    tokio::time::Instant::now() + std::time::Duration::from_secs(4),
                );
                let _ = handle.cancel().await;
                continue;
            }
            _ = async {
                match cancel_flush_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            }, if cancel_flush_deadline.is_some() => {
                eprintln!("[signal] flush timeout reached, exiting");
                break;
            }
            maybe_env = events.recv() => match maybe_env {
                Some(env) => env,
                None => break,
            },
        };
        match envelope.event {
            CodingRuntimeEvent::Agent(KernelEvent::TextDelta(text)) => {
                close_native_thinking(&mut thinking_line_open);
                if !text.is_empty() {
                    last_text_ended_with_newline = text.ends_with('\n');
                }
                if let Some(buffer) = captured.as_mut() {
                    buffer.push_str(&text);
                }
                print!("{text}");
                io::stdout().flush()?;
            }
            CodingRuntimeEvent::Agent(KernelEvent::Reasoning(text)) if verbose => {
                let mut output = String::new();
                format_thinking_chunk(&mut output, &mut thinking_line_open, &text);
                eprint!("{output}");
                let _ = io::stderr().flush();
            }
            CodingRuntimeEvent::Agent(KernelEvent::ToolStarted { call }) => {
                close_native_thinking(&mut thinking_line_open);
                tool_calls += 1;
                if verbose {
                    eprintln!(
                        "[tool→ {}] {}",
                        call.name,
                        truncate_log_line(&call.arguments, 120)
                    );
                }
            }
            CodingRuntimeEvent::Agent(KernelEvent::ToolResult { result, call })
                if verbose || result.background_meta.is_some() =>
            {
                close_native_thinking(&mut thinking_line_open);
                if let Some(ref meta) = result.background_meta {
                    eprintln!("[tool← {}] task_id={}", meta.kind.as_str(), meta.task_id);
                } else {
                    if let Some(call) = call {
                        eprintln!(
                            "[tool→ {}] {}",
                            call.name,
                            truncate_log_line(&call.arguments, 120)
                        );
                    }
                    eprintln!(
                        "[tool← {}] {} chars",
                        if result.is_error { "error" } else { "ok" },
                        format_verbose_tool_chunk(&result.content).chars().count()
                    );
                }
            }
            CodingRuntimeEvent::Agent(KernelEvent::Usage(meta)) => {
                rounds += 1;
                total_tokens = total_tokens
                    .saturating_add((meta.tokens.prompt + meta.tokens.completion) as usize);
                if verbose {
                    eprintln!(
                        "[tokens] prompt={} completion={} cached={}",
                        meta.tokens.prompt, meta.tokens.completion, meta.tokens.cached
                    );
                }
            }
            CodingRuntimeEvent::Agent(KernelEvent::Error { message, .. }) => {
                close_native_thinking(&mut thinking_line_open);
                eprintln!("[error] {message}");
                exit_code = 1;
            }
            CodingRuntimeEvent::Agent(KernelEvent::Warning(message))
            | CodingRuntimeEvent::ControllerWarning(message)
            | CodingRuntimeEvent::PersistenceWarning(message) => {
                eprintln!("[warning] {message}")
            }
            CodingRuntimeEvent::Agent(KernelEvent::SystemNotice(notice))
                if notice.kind != jeikcode_kernel::event::NoticeKind::Compaction
                    && notice.kind != jeikcode_kernel::event::NoticeKind::RateLimit
                    && (notice.status != jeikcode_kernel::event::NoticeStatus::Settled
                        || notice.severity != jeikcode_kernel::event::NoticeSeverity::Error) =>
            {
                eprintln!("[notice] {}", notice.text)
            }
            CodingRuntimeEvent::Agent(KernelEvent::RateLimited {
                reset_at_display,
                reset_label,
                secs_until_reset,
                auto_resuming,
                server_message,
            }) => {
                let is_coding_plan = !reset_at_display.is_empty() || !reset_label.is_empty();
                if auto_resuming {
                    eprintln!(
                        "[rate-limited] auto-continuing in {}s…",
                        secs_until_reset.unwrap_or(0)
                    );
                } else if !is_coding_plan {
                    let reason = match server_message.as_deref() {
                        Some(message) if !message.trim().is_empty() => {
                            format!(" — {}", message.trim())
                        }
                        _ => String::new(),
                    };
                    match secs_until_reset {
                        Some(seconds) => eprintln!(
                            "[rate-limited] HTTP 429{reason} — retry later (in {seconds}s)"
                        ),
                        None => {
                            eprintln!("[rate-limited] HTTP 429{reason} — paused, retry later")
                        }
                    }
                } else if !reset_at_display.is_empty() {
                    eprintln!(
                        "[rate-limited] 5h window exhausted — resets around {reset_at_display}"
                    );
                } else if let Some(seconds) = secs_until_reset {
                    eprintln!(
                        "[rate-limited] 5h window exhausted — resets in {seconds}s, retry later"
                    );
                } else {
                    eprintln!("[rate-limited] 5h window exhausted — paused, retry later");
                }
            }
            CodingRuntimeEvent::Agent(KernelEvent::VisibleSystemEvent {
                text,
                system_event,
                ..
            }) => {
                close_native_thinking(&mut thinking_line_open);
                let task_ids = system_event
                    .tasks
                    .iter()
                    .map(|t| t.task_id.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                let detail = if !task_ids.is_empty() {
                    task_ids
                } else {
                    truncate_log_line(&text, 120)
                };
                eprintln!(
                    "[system-event:{}] {}",
                    system_event.kind.wire_event_type(),
                    detail
                );
            }
            CodingRuntimeEvent::Request(request) => {
                let response = if request.kind == APPROVAL_KIND {
                    serde_json::from_value::<ApprovalRequest>(request.payload)
                        .ok()
                        .map(|approval| {
                            if headless_auto_approve(
                                strict_unattended,
                                skip_permissions,
                                &approval.tool,
                            ) {
                                eprintln!("[headless] auto-approved {}", approval.tool);
                                ApprovalResponse::allow()
                            } else {
                                had_denial = true;
                                eprintln!(
                                    "[denied] {} requires interactive approval",
                                    approval.tool
                                );
                                ApprovalResponse::deny()
                            }
                        })
                } else {
                    None
                };
                let value = response
                    .and_then(|response| serde_json::to_value(response).ok())
                    .unwrap_or(serde_json::Value::Null);
                let _ = handle.respond(request.id, value).await;
            }
            CodingRuntimeEvent::CompactionFinished { completion } => {
                if let jeikcode_coding::runtime::CompactionCompletion::Completed(outcome) =
                    completion
                {
                    if outcome.committed {
                        eprintln!(
                            "[compact] {}",
                            jeikcode_config::i18n::format_compaction_mark(
                                outcome.removed_messages,
                                outcome.estimated_tokens_before,
                                outcome.estimated_tokens_after,
                                outcome.fold_reason,
                            )
                        );
                    }
                }
            }
            CodingRuntimeEvent::TurnFinished(completion) => {
                saw_turn_terminal = true;
                close_native_thinking(&mut thinking_line_open);
                let reason = match &completion {
                    TurnCompletion::Completed { reason, .. }
                    | TurnCompletion::SnapshotUnavailable { reason, .. } => *reason,
                };
                if !last_text_ended_with_newline {
                    println!();
                    io::stdout().flush()?;
                }
                if notify_enabled {
                    jeikcode_capabilities::notify::notify_turn_finished(
                        jeikcode_capabilities::notify::TurnNotification {
                            duration: started.elapsed(),
                            turn_count: rounds,
                            tool_call_count: tool_calls,
                            total_tokens: Some(total_tokens),
                            stop_reason: headless_completion_notify_reason(&completion),
                            working_dir: Some(&working_dir),
                        },
                    );
                }
                if verbose {
                    eprintln!(
                        "[done] {:.1}s tokens={} turns={} tool_calls={}{}",
                        started.elapsed().as_secs_f64(),
                        jeikcode_config::i18n::fmt_tokens(total_tokens),
                        rounds,
                        tool_calls,
                        match &completion {
                            TurnCompletion::Completed { .. } if reason == StopReason::Stopped =>
                                String::new(),
                            TurnCompletion::Completed { .. } => {
                                format!(" stopped={reason:?}")
                            }
                            TurnCompletion::SnapshotUnavailable { error, .. } => format!(
                                " completion=SnapshotUnavailable reason={reason:?} error={}",
                                error.message
                            ),
                        }
                    );
                }
                exit_code = headless_completion_exit_code(&completion, exit_code);
                break;
            }
            CodingRuntimeEvent::RuntimeStopped(_) => {
                exit_code = exit_code.max(1);
                break;
            }
            _ => {}
        }
    }
    if !saw_turn_terminal {
        exit_code = exit_code.max(1);
    }
    if signal_exit_code.is_some() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), handle.shutdown()).await;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), task).await;
        exit_code = signal_exit_code.unwrap_or(143);
    } else {
        let _ = handle.shutdown().await;
        let _ = task.await;
        if exit_code == 0 && had_denial {
            exit_code = 2;
        }
    }
    Ok((exit_code, captured))
}

/// `jeikcode init` — build/refresh the workspace code graph and persist it.
fn run_init_command(dir: Option<PathBuf>, force: bool) -> i32 {
    use jeikcode_capabilities::codeintel::{init_workspace_index, DISK_CACHE_REL_DB};

    let root = match dir {
        Some(p) => {
            if !p.is_dir() {
                eprintln!("init error: not a directory: {}", p.display());
                return 1;
            }
            p
        }
        None => match std::env::current_dir() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("init error: cannot read current directory: {e}");
                return 1;
            }
        },
    };

    // ASCII-only progress text: Chinese Windows CMD often uses GBK and mangles `…` / fancy dashes.
    let root_show = root.display().to_string();
    println!("Indexing code graph for {root_show} ...");
    if force {
        println!("  (--force: full re-parse)");
    }

    match init_workspace_index(&root, force, &|msg| {
        eprintln!("  {msg}");
    }) {
        Ok(r) => {
            // Strip Windows `\\?\` extended prefix for readable console output.
            let pretty = |p: &std::path::Path| {
                let s = p.display().to_string();
                s.strip_prefix(r"\\?\")
                    .or_else(|| s.strip_prefix("//?/"))
                    .unwrap_or(&s)
                    .to_string()
            };
            println!();
            println!("  Code graph ready.");
            println!("  Root:      {}", pretty(&r.root));
            println!("  Cache:     {}", pretty(&r.cache_path));
            println!("  Files:     {}", r.files);
            println!("  Symbols:   {}", r.symbols);
            println!(
                "  Units:     reparsed={}  removed={}  kept={}",
                r.reparsed, r.removed, r.kept
            );
            println!(
                "  Cache hit: {}   Elapsed: {:.2}s",
                r.cache_hit,
                r.elapsed.as_secs_f64()
            );
            if !r.cache_hit
                && (r.phases.parse_ast > std::time::Duration::ZERO
                    || r.phases.save_disk > std::time::Duration::ZERO)
            {
                println!();
                println!("  [Phase Breakdown]");
                println!(
                    "    • Parse AST & Compress: {:.2}s",
                    r.phases.parse_ast.as_secs_f64()
                );
                println!(
                    "    • Graph Composition:    {:.2}s",
                    r.phases.compose_graph.as_secs_f64()
                );
                println!(
                    "    • Disk SQLite Persist:  {:.2}s",
                    r.phases.save_disk.as_secs_f64()
                );
            }
            println!();
            println!(
                "  Tip: agent graph tools load `{DISK_CACHE_REL_DB}` automatically when up to date."
            );
            println!("  Re-run after large git pulls, or rely on incremental background refresh.");
            ensure_gitignore_codegraph_entry(&root);
            0
        }
        Err(e) => {
            eprintln!("init error: {e}");
            1
        }
    }
}

/// 检查指定路径所在的目录是否属于 Git 仓库（工作树根目录或子目录）
fn is_git_repository(dir: &Path) -> bool {
    // 1. 优先检查当前目录是否包含 .git（包括目录或 worktree/submodule 文件）
    if dir.join(".git").exists() {
        return true;
    }
    // 2. 降级使用 git 命令检查是否位于 Git 工作树中
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(dir);
    cmd.args(["rev-parse", "--is-inside-work-tree"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    match cmd.output() {
        Ok(out) => out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "true",
        Err(_) => false,
    }
}

/// 判断 .gitignore 文件内容中是否已经包含了忽略 .jeikcode/codegraph/ 的规则
/// （包括显式忽略 codegraph，或父级 .jeikcode/、.* 等整体忽略规则）
fn gitignore_contains_codegraph(content: &str) -> bool {
    content.lines().any(|raw_line| {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            return false;
        }
        // 匹配针对全部点前缀文件/目录的通配规则：.* 或 .*/
        if line == ".*" || line == ".*/" {
            return true;
        }
        // 剥离可能的前导与尾随修饰符
        let rule = line.strip_prefix("**/").unwrap_or(line);
        let rule = rule.strip_prefix('/').unwrap_or(rule);
        let rule = rule.strip_suffix('/').unwrap_or(rule);
        let rule = rule.strip_suffix("/*").unwrap_or(rule);

        // 如果规则直接忽略了 .jeikcode/codegraph、整个 .jeikcode 目录或全局 codegraph 目录
        rule == ".jeikcode/codegraph" || rule == ".jeikcode" || rule == "codegraph"
    })
}

/// 在 jeikcode init / jeikcode init --force 结束时确保 .gitignore 包含 .jeikcode/codegraph/：
/// 1. 自动判断当前是否为 git 仓库，若不是则直接退出
/// 2. 找当前目录下是否存在 .gitignore 文件
///    - 如果没有，就创建并写入 .jeikcode/codegraph/
///    - 如果有，就判断 .jeikcode/codegraph/ 是否在忽略列表：如果不在就加入，如果在就忽略
fn ensure_gitignore_codegraph_entry(root: &Path) {
    if !is_git_repository(root) {
        return;
    }

    let gitignore_path = root.join(".gitignore");
    if !gitignore_path.exists() {
        if let Err(e) = std::fs::write(&gitignore_path, ".jeikcode/codegraph/\n") {
            eprintln!("warning: failed to create .gitignore: {e}");
        }
        return;
    }

    match std::fs::read_to_string(&gitignore_path) {
        Ok(content) => {
            if gitignore_contains_codegraph(&content) {
                return;
            }
            let mut next = content;
            if !next.is_empty() && !next.ends_with('\n') {
                next.push('\n');
            }
            next.push_str(".jeikcode/codegraph/\n");
            if let Err(e) = std::fs::write(&gitignore_path, next) {
                eprintln!("warning: failed to update .gitignore: {e}");
            }
        }
        Err(e) => {
            eprintln!("warning: failed to read .gitignore: {e}");
        }
    }
}

/// Handle subcommands (status, upgrade, mcp, …)
async fn handle_command(cmd: Commands) -> Result<()> {
    // Subcommands never enter TUI, so tell the panic hook to skip terminal
    // cleanup — otherwise `disable_raw_mode` panics on Windows with
    // "initial console mode not set" because raw mode was never enabled.
    HEADLESS_MODE.store(true, Ordering::Relaxed);

    match cmd {
        Commands::Status => {
            if let Some(auth) = auth::get_stored_auth() {
                println!(
                    "\n  Logged in as: {} ({})",
                    auth.user.username, auth.user.id
                );
                if let Some(name) = auth.user.name {
                    println!("  Name: {}", name);
                }
                if let Some(email) = auth.user.email {
                    println!("  Email: {}", email);
                }
                println!("  Auth file: {}\n", auth::auth_file_path().display());
            } else {
                println!("\n  Not signed into any leftover OAuth session.");
                println!("  Configure a provider with /provider or in ~/.jeikcode/config.toml.\n");
            }
            Ok(())
        }
        Commands::List { channel } => {
            if jeikcode_config::config::runtime_state::is_dead() {
                return Ok(());
            }
            run_list_cli(channel).await
        }
        Commands::Upgrade {
            force,
            yes,
            beta,
            main,
            action,
        } => {
            if matches!(&action, Some(UpgradeAction::Dead)) {
                return handle_update_dead(yes);
            }
            if jeikcode_config::config::runtime_state::is_dead() {
                return Ok(());
            }
            let (channel, version) = match &action {
                Some(UpgradeAction::Beta { version }) => {
                    (jeikcode_updater::UpdateChannel::Beta, version.clone())
                }
                Some(UpgradeAction::Main { version } | UpgradeAction::Stable { version }) => {
                    (jeikcode_updater::UpdateChannel::Stable, version.clone())
                }
                _ if beta => (jeikcode_updater::UpdateChannel::Beta, None),
                _ => (jeikcode_updater::UpdateChannel::Stable, None),
            };
            let _ = main;
            match action {
                Some(UpgradeAction::Set { target }) => handle_upgrade_set(target),
                Some(UpgradeAction::Get) => {
                    handle_upgrade_get();
                    Ok(())
                }
                Some(UpgradeAction::Reset) => handle_upgrade_reset(),
                Some(UpgradeAction::Rollback) => run_rollback_cli(),
                Some(UpgradeAction::Dead) => Ok(()),
                Some(
                    UpgradeAction::Beta { .. }
                    | UpgradeAction::Main { .. }
                    | UpgradeAction::Stable { .. },
                )
                | None => run_upgrade_cli(force, yes, channel, version).await,
            }
        }
        Commands::Down {
            channel,
            version,
            yes,
        } => {
            if jeikcode_config::config::runtime_state::is_dead() {
                return Ok(());
            }
            let channel = parse_cli_channel(&channel)?;
            run_upgrade_cli(true, yes, channel, Some(version)).await
        }
        Commands::Rollback => {
            if jeikcode_config::config::runtime_state::is_dead() {
                return Ok(());
            }
            run_rollback_cli()
        }
        Commands::Ghimg { status } => handle_ghimg(status),
        Commands::Uninstall {
            preset,
            yes,
            purge,
            keep_data,
            dry_run,
        } => {
            let preset = match preset {
                Some(UninstallPreset::Simple) => uninstall::Preset::Simple,
                Some(UninstallPreset::All) => uninstall::Preset::All,
                None => uninstall::Preset::Interactive,
            };
            uninstall::run(uninstall::Args {
                preset,
                yes,
                purge,
                keep_data,
                dry_run,
            })
        }
        Commands::SyncConfig { .. } => {
            unreachable!("SyncConfig is handled inline in run() before handle_command")
        }
        Commands::Daemon { .. } => {
            unreachable!("Daemon is handled inline in run() before handle_command")
        }
        Commands::Webui { .. } => {
            unreachable!("Webui is handled inline in run() before handle_command")
        }
        Commands::Serve { .. } => {
            unreachable!("Serve is handled inline in run() before handle_command")
        }
        Commands::Attach { .. } => {
            unreachable!("Attach is handled inline in run() before handle_command")
        }
        Commands::Init { .. } => {
            unreachable!("Init is handled inline in run() before handle_command")
        }
        Commands::Plugin(sub) => handle_plugin_cli(sub),
        Commands::Mcp(McpCli::Add {
            name,
            command,
            env,
            trust,
            global,
            dir,
        }) => {
            let base = resolve_working_dir(dir);
            let path = if global {
                Config::config_dir().join("mcp.json")
            } else {
                jeikcode_capabilities::mcp::resolve_project_mcp_path(&base)
            };
            let program = command
                .first()
                .expect("clap ensures at least one command token")
                .clone();
            let args: Vec<String> = command.into_iter().skip(1).collect();
            let mut env_map = std::collections::BTreeMap::new();
            for e in env {
                let e_trimmed = e.trim();
                let delim = e_trimmed.find('=');
                if let Some(idx) = delim {
                    let key = e_trimmed[..idx].trim().to_string();
                    let val = e_trimmed[idx + 1..].trim().to_string();
                    if key.is_empty() {
                        anyhow::bail!("Invalid env '{}': variable name must not be empty", e);
                    }
                    env_map.insert(key, val);
                } else {
                    anyhow::bail!("Invalid env format '{}', expected 'KEY=VALUE'", e);
                }
            }
            let env_opt = if env_map.is_empty() {
                None
            } else {
                Some(&env_map)
            };
            merge_stdio_mcp_server_with_options_into_json_file(
                &path,
                &name,
                &program,
                &args,
                env_opt,
                if trust { Some(true) } else { None },
                None,
            )?;
            println!(
                "  Added MCP server {:?} → {} (stdio: {} + {} arg(s){})",
                name,
                path.display(),
                program,
                args.len(),
                if trust { ", trusted" } else { "" }
            );
            notify_daemon_config_reload();
            Ok(())
        }
        Commands::Mcp(McpCli::AddHttp {
            name,
            url,
            headers,
            trust,
            global,
            dir,
        }) => {
            let base = resolve_working_dir(dir);
            let path = if global {
                Config::config_dir().join("mcp.json")
            } else {
                jeikcode_capabilities::mcp::resolve_project_mcp_path(&base)
            };
            let mut header_map = std::collections::BTreeMap::new();
            for h in headers {
                let h_trimmed = h.trim();
                let delim = match (h_trimmed.find(':'), h_trimmed.find('=')) {
                    (Some(c), Some(e)) => Some(std::cmp::min(c, e)),
                    (Some(c), None) => Some(c),
                    (None, Some(e)) => Some(e),
                    (None, None) => None,
                };
                if let Some(idx) = delim {
                    let key = h_trimmed[..idx].trim().to_string();
                    let val = h_trimmed[idx + 1..].trim().to_string();
                    if key.is_empty() {
                        anyhow::bail!("Invalid header '{}': header name must not be empty", h);
                    }
                    header_map.insert(key, val);
                } else {
                    anyhow::bail!(
                        "Invalid header format '{}', expected 'Key: Value' or 'Key=Value'",
                        h
                    );
                }
            }
            let headers_opt = if header_map.is_empty() {
                None
            } else {
                Some(&header_map)
            };
            merge_http_mcp_server_with_options_into_json_file(
                &path,
                &name,
                &url,
                headers_opt,
                if trust { Some(true) } else { None },
                None,
            )?;
            println!(
                "  Added HTTP MCP server {:?} → {} (url: {}{})",
                name,
                path.display(),
                url,
                if trust { ", trusted" } else { "" }
            );
            notify_daemon_config_reload();
            Ok(())
        }
        Commands::Mcp(McpCli::AddGithubOauth { name, global, dir }) => {
            let base = resolve_working_dir(dir);
            let path = if global {
                Config::config_dir().join("mcp.json")
            } else {
                jeikcode_capabilities::mcp::resolve_project_mcp_path(&base)
            };
            merge_http_oauth_mcp_server_into_json_file(
                &path,
                &name,
                "https://api.githubcopilot.com/mcp/",
                "github",
            )?;
            println!(
                "  Added GitHub OAuth MCP server {:?} → {}",
                name,
                path.display()
            );
            notify_daemon_config_reload();
            Ok(())
        }
        Commands::Mcp(McpCli::Remove { name, global, dir }) => {
            let base = resolve_working_dir(dir);
            let path = if global {
                Config::config_dir().join("mcp.json")
            } else {
                jeikcode_capabilities::mcp::resolve_project_mcp_path(&base)
            };
            let removed = remove_mcp_server_from_json_file(&path, &name)?;
            if removed {
                println!("  Removed MCP server {:?} from {}", name, path.display());
                notify_daemon_config_reload();
            } else {
                println!(
                    "  MCP server {:?} was not found in {}",
                    name,
                    path.display()
                );
                if !global {
                    let global_path = Config::config_dir().join("mcp.json");
                    if global_path.exists() {
                        let global_servers = read_raw_servers(&global_path);
                        if global_servers.contains_key(&name) {
                            println!(
                                "  Tip: MCP server {:?} exists in global configuration (~/.jeikcode/mcp.json). Run with --global to remove it.",
                                name
                            );
                        }
                    }
                }
            }
            Ok(())
        }
        Commands::Mcp(McpCli::List { dir, json }) => {
            let base = resolve_working_dir(dir);
            let configs = load_all_mcp_configs(&base)?;
            if json {
                let items: Vec<serde_json::Value> = configs
                    .iter()
                    .map(|c| {
                        let (transport_type, details) = match &c.config {
                            McpTransportConfig::Stdio { command, args, .. } => (
                                "stdio",
                                serde_json::json!({
                                    "command": command,
                                    "args": args,
                                }),
                            ),
                            McpTransportConfig::Http { url, .. } => (
                                "http",
                                serde_json::json!({
                                    "url": url,
                                }),
                            ),
                        };
                        serde_json::json!({
                            "name": c.name,
                            "transport": transport_type,
                            "details": details,
                            "source": format!("{:?}", c.source).to_lowercase(),
                            "disabled": c.disabled,
                            "trust": c.trust,
                            "auto_approve": c.auto_approve,
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&items)?);
            } else if configs.is_empty() {
                println!("No MCP servers configured.");
            } else {
                println!("Configured MCP servers ({}):", configs.len());
                for c in configs {
                    let details = match &c.config {
                        McpTransportConfig::Stdio { command, args, .. } => {
                            format!("stdio: {} {}", command, args.join(" "))
                        }
                        McpTransportConfig::Http { url, .. } => {
                            format!("http: {}", url)
                        }
                    };
                    let status = if c.disabled { " (disabled)" } else { "" };
                    let trust_info = if c.trust { " [trusted]" } else { "" };
                    println!(
                        "  - {:<16} [{:?}] {}{}{}",
                        c.name, c.source, details, status, trust_info
                    );
                }
            }
            Ok(())
        }
        Commands::Mcp(McpCli::Login {
            name,
            provider,
            client_id,
            client_secret_env,
            scopes,
        }) => {
            let configs = load_mcp_config(&std::env::current_dir()?)?;
            let server = configs
                .into_iter()
                .find(|config| config.name == name)
                .ok_or_else(|| anyhow::anyhow!("MCP server {:?} not found in config", name))?;
            let is_github_server = matches!(
                &server.config,
                McpTransportConfig::Http {
                    auth: Some(McpHttpAuthConfig::OAuth(auth)),
                    ..
                } if auth.provider.as_deref() == Some("github")
            );
            let client_id = client_id.or_else(|| {
                if is_github_server && provider == "github" {
                    std::env::var("JEIKCODE_GITHUB_MCP_CLIENT_ID").ok()
                } else {
                    None
                }
            });
            let token = login_mcp_oauth(
                &server,
                McpOAuthLoginOptions {
                    client_id,
                    client_secret_env,
                    scopes,
                },
            )?;
            println!(
                "  Saved {} OAuth token for MCP server {:?} with {} scope(s)",
                token.provider,
                name,
                token.scopes.len()
            );
            Ok(())
        }
        Commands::Mcp(McpCli::Logout { name }) => {
            let removed = McpTokenStore::default().delete_token(&name)?;
            if removed {
                println!("  Removed saved OAuth token for MCP server {:?}", name);
            } else {
                println!("  No saved OAuth token found for MCP server {:?}", name);
            }
            Ok(())
        }
        Commands::Acp => {
            unreachable!("Acp is handled inline in run() before handle_command")
        }
        Commands::Completion(_) => {
            unreachable!("completion is handled before runtime startup")
        }
        Commands::Hooks(subcmd) => handle_hooks(subcmd).await,
        Commands::Schedule(_) => {
            unreachable!("Schedule is handled inline in run() so its exit code survives")
        }
        Commands::Server(_) => {
            unreachable!("Server is handled inline in run() so its exit code survives")
        }
        Commands::Storage(_) => {
            unreachable!("Storage is handled inline in run() before runtime startup")
        }
        Commands::MigrateStorage { .. } => {
            unreachable!("__migrate_storage is handled early in run() before handle_command")
        }
        Commands::Askpass { .. } => {
            unreachable!("__askpass is handled early in run() before handle_command")
        }
    }
}

/// Handle hooks subcommands.
///
/// Reports and tests the CC-compatible external hooks the LIVE runtime actually
/// runs (`jeikcode_capabilities::cc_hooks`: `$JEIKCODE_HOME/hooks.json` +
/// `<project>/.hooks.json`). The legacy v1 engine (TOML script / webhook / built-in
/// hooks) no longer fires at runtime, so it is intentionally not surfaced here.
async fn handle_hooks(cmd: HookCommands) -> Result<()> {
    use jeikcode_capabilities::cc_hooks::{
        global_hooks_path, load_hooks_config, project_hooks_path, run_hook_for_test, HookEvent,
    };
    HEADLESS_MODE.store(true, Ordering::Relaxed);

    let cwd = std::env::current_dir().unwrap_or_default();

    // CC hook event → its display / payload name.
    fn event_name(e: HookEvent) -> &'static str {
        match e {
            HookEvent::PreToolUse => "PreToolUse",
            HookEvent::PostToolUse => "PostToolUse",
            HookEvent::SessionStart => "SessionStart",
            HookEvent::SessionEnd => "SessionEnd",
            HookEvent::UserPromptSubmit => "UserPromptSubmit",
        }
    }

    // Display the EXACT files cc_hooks loads — via cc_hooks' own resolver, not
    // `Config::config_dir()` (which is sudo-aware and would diverge from what the
    // hook loader actually reads under `sudo`, turning the diagnostic into a lie).
    let project_hooks = project_hooks_path(&cwd);
    let print_paths = || {
        match global_hooks_path() {
            Some(g) => {
                let mark = if g.exists() { "✓" } else { "✗" };
                println!("  {} Global:   {}", mark, g.display());
            }
            None => println!("  ✗ Global:   (no home directory)"),
        }
        let p = if project_hooks.exists() { "✓" } else { "✗" };
        println!("  {} Project:  {}", p, project_hooks.display());
    };

    match cmd {
        HookCommands::List => {
            let hooks = load_hooks_config(&cwd);
            println!("\nLoaded Hooks:");
            println!("─────────────────────────────────────────────");
            if hooks.is_empty() {
                println!("  (No hooks loaded)");
            } else {
                let mut by_event: std::collections::BTreeMap<&str, usize> =
                    std::collections::BTreeMap::new();
                for h in &hooks {
                    *by_event.entry(event_name(h.event)).or_insert(0) += 1;
                }
                println!("  {:<20} {:>5}", "Event", "Count");
                println!("  {:<20} {:>5}", "─".repeat(20), "─".repeat(5));
                for (ev, n) in &by_event {
                    println!("  {:<20} {:>5}", ev, n);
                }
                println!("  {:<20} {:>5}", "─".repeat(20), "─".repeat(5));
                println!("  {:<20} {:>5}", "Total", hooks.len());
            }
            println!("\nHook Config Files:");
            println!("─────────────────────────────────────────────");
            print_paths();
            println!();

            let untrusted: Vec<_> =
                jeikcode_capabilities::plugin::installed_plugin_hook_trust_status()
                    .into_iter()
                    .filter(|s| !s.trusted)
                    .collect();
            if !untrusted.is_empty() {
                println!("Untrusted plugin hooks (not loaded):");
                for s in &untrusted {
                    println!(
                        "  {} — {} hook(s) [{}] · run: jeikcode plugin trust {}",
                        s.plugin,
                        s.hook_count,
                        s.events.join(", "),
                        s.plugin
                    );
                }
                println!();
            }
            Ok(())
        }
        HookCommands::Test { name } => {
            let hooks = load_hooks_config(&cwd);
            // cc_hooks hooks carry no name — match by event name or a command substring.
            let found = hooks.iter().find(|h| {
                event_name(h.event).eq_ignore_ascii_case(&name) || h.command.contains(&name)
            });
            match found {
                None => {
                    println!("❌ No hook matching '{}' found.", name);
                    if hooks.is_empty() {
                        println!("\n  (No hooks loaded. Check hooks.json / .hooks.json.)");
                    } else {
                        println!("\nAvailable hooks (test by event name or a command substring):");
                        for h in &hooks {
                            println!("  🔹 {:<16} {}", event_name(h.event), h.command);
                        }
                    }
                }
                Some(hook) => {
                    println!("\n🔧 Testing Hook ({})", event_name(hook.event));
                    println!("  Command:   {}", hook.command);
                    println!("  Timeout:   {} ms", hook.timeout_ms);
                    if let Some(ref m) = hook.matcher {
                        println!("  Matcher:   {}", m);
                    }
                    println!();
                    // CC stdin payload — event-shaped to MATCH what the live runtime pipes
                    // (see cc_hooks lifecycle methods): only tool events carry tool fields,
                    // PostToolUse carries `tool_response`, UserPromptSubmit carries `prompt`.
                    let sid = "test-session-0000";
                    let cwd_s = cwd.display().to_string();
                    let payload = match hook.event {
                        HookEvent::PreToolUse => serde_json::json!({
                            "session_id": sid, "hook_event_name": "PreToolUse", "cwd": cwd_s,
                            "tool_name": "bash", "tool_input": { "command": "echo hello" },
                        }),
                        HookEvent::PostToolUse => serde_json::json!({
                            "session_id": sid, "hook_event_name": "PostToolUse", "cwd": cwd_s,
                            "tool_name": "bash", "tool_response": "hello\n",
                        }),
                        HookEvent::UserPromptSubmit => serde_json::json!({
                            "session_id": sid, "hook_event_name": "UserPromptSubmit",
                            "cwd": cwd_s, "prompt": "test prompt",
                        }),
                        HookEvent::SessionStart => serde_json::json!({
                            "session_id": sid, "hook_event_name": "SessionStart", "cwd": cwd_s,
                        }),
                        HookEvent::SessionEnd => serde_json::json!({
                            "session_id": sid, "hook_event_name": "SessionEnd", "cwd": cwd_s,
                        }),
                    };
                    let start = std::time::Instant::now();
                    match run_hook_for_test(hook, &payload).await {
                        Some(out) => {
                            println!("📋 Result:");
                            println!("  Duration:  {:?}", start.elapsed());
                            // CC exit-code contract: 0 = ok, 2 = DELIBERATE block (not a
                            // failure), other/signal = the hook broke.
                            let (label, detail) = match out.exit_code {
                                Some(0) => ("✅ SUCCESS", "exit code 0".to_string()),
                                Some(2) => (
                                    "⛔ BLOCK",
                                    "exit code 2 — hook requested a block (CC contract)"
                                        .to_string(),
                                ),
                                Some(c) => ("❌ FAILURE", format!("exit code {}", c)),
                                None => ("❌ FAILURE", "terminated by signal".to_string()),
                            };
                            println!("  Status:    {} ({})", label, detail);
                            if !out.stdout.is_empty() {
                                println!("  ── stdout ──");
                                for l in out.stdout.trim_end().lines() {
                                    println!("  │ {}", l);
                                }
                            }
                            if !out.stderr.is_empty() {
                                println!("  ── stderr ──");
                                for l in out.stderr.trim_end().lines() {
                                    println!("  │ {}", l);
                                }
                            }
                        }
                        None => {
                            println!("📋 Result:");
                            println!(
                                "  ❌ Hook did not complete: it timed out (>{} ms) or failed to spawn.",
                                hook.timeout_ms
                            );
                        }
                    }
                }
            }
            Ok(())
        }
        HookCommands::Paths => {
            println!("\nHook Configuration Files:");
            println!("─────────────────────────────────────────────");
            print_paths();
            println!();
            Ok(())
        }
    }
}

/// Dispatch `jeikcode plugin ...` subcommands. Each branch calls the same
/// `jeikcode_capabilities::plugin::*` API the TUI's `/plugin` slash command uses, so
/// CLI installs and TUI installs share state under `$JEIKCODE_HOME/plugins/`.
fn handle_plugin_cli(sub: PluginCli) -> Result<()> {
    use jeikcode_capabilities::plugin::{installer, marketplace};
    match sub {
        PluginCli::Marketplace(MarketplaceCli::Add { url }) => {
            let info = marketplace::add_marketplace(&url)
                .map_err(|e| anyhow::anyhow!("add marketplace: {:#}", e))?;
            println!(
                "  marketplace `{}` added at {} ({} plugins)",
                info.name,
                &info.git_commit[..7.min(info.git_commit.len())],
                info.plugins.len()
            );
            Ok(())
        }
        PluginCli::Marketplace(MarketplaceCli::Remove { name }) => {
            marketplace::remove_marketplace(&name)
                .map_err(|e| anyhow::anyhow!("remove marketplace: {:#}", e))?;
            println!("  marketplace `{}` removed", name);
            Ok(())
        }
        PluginCli::Marketplace(MarketplaceCli::Update { name }) => {
            let info = marketplace::update_marketplace(&name)
                .map_err(|e| anyhow::anyhow!("update marketplace: {:#}", e))?;
            println!(
                "  marketplace `{}` updated to {}",
                info.name,
                &info.git_commit[..7.min(info.git_commit.len())]
            );
            Ok(())
        }
        PluginCli::Marketplace(MarketplaceCli::List) => {
            let items = marketplace::list_marketplaces()?;
            if items.is_empty() {
                println!("  no marketplaces registered");
            } else {
                for m in items {
                    println!(
                        "  {}  {}  {}  ({} plugins)",
                        m.name,
                        m.source,
                        &m.git_commit[..7.min(m.git_commit.len())],
                        m.plugins.len()
                    );
                }
            }
            Ok(())
        }
        PluginCli::Install { spec } => {
            let installed_plugin_name: String;
            match parse_plugin_spec(&spec)? {
                PluginSpec::Qualified {
                    plugin,
                    marketplace: mp,
                } => {
                    let info = installer::install(
                        &plugin,
                        &mp,
                        jeikcode_capabilities::plugin::InstallScope::User,
                    )
                    .map_err(|e| anyhow::anyhow!("install: {:#}", e))?;
                    println!("  installed `{}@{}`", info.plugin, info.marketplace);
                    installed_plugin_name = info.plugin;
                }
                PluginSpec::Bare { plugin } => {
                    match installer::resolve_plugin_marketplace(&plugin)
                        .map_err(|e| anyhow::anyhow!("resolve: {:#}", e))?
                    {
                        matches if matches.len() == 1 => {
                            let m = &matches[0];
                            let mp = m.marketplace.clone();
                            let resolved_plugin = m.plugin.clone();
                            let info = installer::install(
                                &resolved_plugin,
                                &mp,
                                jeikcode_capabilities::plugin::InstallScope::User,
                            )
                            .map_err(|e| anyhow::anyhow!("install: {:#}", e))?;
                            println!("  installed `{}@{}`", info.plugin, info.marketplace);
                            installed_plugin_name = info.plugin;
                        }
                        matches if matches.len() > 1 => {
                            let mut msg = format!(
                                "plugin `{}` found in multiple marketplaces, please specify:\n",
                                plugin
                            );
                            for m in &matches {
                                msg.push_str(&format!(
                                    "  jeikcode plugin install {}@{}\n",
                                    m.plugin, m.marketplace
                                ));
                            }
                            anyhow::bail!(msg.trim().to_string());
                        }
                        _ => {
                            anyhow::bail!("plugin `{}` not found in any marketplace", plugin);
                        }
                    }
                }
            }
            // Surface untrusted hooks for the freshly-installed plugin only — they
            // will NOT run until the user trusts them (loaded-code trust gate).
            // Filtered by `info.plugin` (the canonical plugin name returned by the
            // installer) so pre-existing untrusted plugins don't produce spurious output.
            for s in jeikcode_capabilities::plugin::installed_plugin_hook_trust_status() {
                if !s.trusted && s.plugin == installed_plugin_name {
                    println!(
                        "Plugin `{}` ships {} hook(s) on [{}]. They will NOT run until trusted:\n  jeikcode plugin trust {}",
                        s.plugin,
                        s.hook_count,
                        s.events.join(", "),
                        s.plugin
                    );
                }
            }
            Ok(())
        }
        PluginCli::Uninstall { spec } => {
            match parse_plugin_spec(&spec)? {
                PluginSpec::Qualified {
                    plugin,
                    marketplace: mp,
                } => {
                    installer::uninstall(
                        &plugin,
                        &mp,
                        jeikcode_capabilities::plugin::InstallScope::User,
                    )
                    .map_err(|e| anyhow::anyhow!("uninstall: {:#}", e))?;
                    println!("  uninstalled `{}@{}`", plugin, mp);
                }
                PluginSpec::Bare { plugin } => {
                    let installed = installer::list_installed().unwrap_or_default();
                    let matches: Vec<_> = installed
                        .into_iter()
                        .filter(|p| {
                            p.plugin == plugin
                                || p.plugin
                                    == jeikcode_capabilities::plugin::marketplace::sanitize_name(
                                        &plugin,
                                    )
                        })
                        .collect();
                    match matches.len() {
                        0 => anyhow::bail!("plugin `{}` is not installed", plugin),
                        1 => {
                            let p = &matches[0];
                            installer::uninstall(&p.plugin, &p.marketplace, p.scope.clone())
                                .map_err(|e| anyhow::anyhow!("uninstall: {:#}", e))?;
                            println!("  uninstalled `{}@{}`", p.plugin, p.marketplace);
                        }
                        _ => {
                            let mut msg = format!(
                                "plugin `{}` installed from multiple marketplaces, please specify:\n",
                                plugin
                            );
                            for p in &matches {
                                msg.push_str(&format!(
                                    "  jeikcode plugin uninstall {}@{}\n",
                                    p.plugin, p.marketplace
                                ));
                            }
                            anyhow::bail!(msg.trim().to_string());
                        }
                    }
                }
            }
            Ok(())
        }
        PluginCli::Trust { name } => {
            let status = jeikcode_capabilities::plugin::installed_plugin_hook_trust_status();
            let matches: Vec<_> = if name.contains('@') {
                status.iter().filter(|s| s.plugin_id == name).collect()
            } else {
                status.iter().filter(|s| s.plugin == name).collect()
            };
            match matches.as_slice() {
                [] => anyhow::bail!("plugin `{name}` has no hooks (or is not installed)"),
                [s] => {
                    jeikcode_capabilities::plugin::hook_trust::trust(&s.plugin_id, &s.hash)?;
                    println!(
                        "Trusted {} hook(s) from `{}` [{}].",
                        s.hook_count,
                        name,
                        s.events.join(", ")
                    );
                }
                many => {
                    let mut msg =
                        format!("plugin `{name}` installed from multiple marketplaces:\n");
                    for s in many {
                        msg.push_str(&format!(
                            "  jeikcode plugin trust {}@{}\n",
                            s.plugin, s.marketplace
                        ));
                    }
                    anyhow::bail!(msg);
                }
            }
            Ok(())
        }
        PluginCli::Untrust { name } => {
            let status = jeikcode_capabilities::plugin::installed_plugin_hook_trust_status();
            let matches: Vec<_> = if name.contains('@') {
                status.iter().filter(|s| s.plugin_id == name).collect()
            } else {
                status.iter().filter(|s| s.plugin == name).collect()
            };
            match matches.as_slice() {
                [] => anyhow::bail!("plugin `{name}` has no hooks (or is not installed)"),
                [s] => {
                    jeikcode_capabilities::plugin::hook_trust::untrust(&s.plugin_id)?;
                    println!("Untrusted hooks from `{name}`.");
                }
                many => {
                    let mut msg =
                        format!("plugin `{name}` installed from multiple marketplaces:\n");
                    for s in many {
                        msg.push_str(&format!(
                            "  jeikcode plugin untrust {}@{}\n",
                            s.plugin, s.marketplace
                        ));
                    }
                    anyhow::bail!(msg);
                }
            }
            Ok(())
        }
        PluginCli::List => {
            let items = installer::list_installed()?;
            if items.is_empty() {
                println!("  no installed plugins");
            } else {
                for p in items {
                    println!("  {}@{}  {}", p.plugin, p.marketplace, p.plugin_dir);
                }
            }
            Ok(())
        }
    }
}

/// Parsed argument for `jeikcode plugin install/uninstall`.
/// Supports both `plugin@marketplace` (fully qualified) and bare
/// `plugin` (resolved across all marketplaces).
enum PluginSpec {
    /// Explicit `plugin@marketplace` — use as-is.
    Qualified { plugin: String, marketplace: String },
    /// Bare plugin name — needs marketplace resolution.
    Bare { plugin: String },
}

/// Parse a plugin spec string. Accepts both `plugin@marketplace` and
/// bare `plugin` (resolved across all registered marketplaces).
fn parse_plugin_spec(s: &str) -> Result<PluginSpec> {
    let s = s.trim();
    if s.is_empty() {
        anyhow::bail!("expected <plugin> or <plugin>@<marketplace>, got empty string");
    }
    if let Some((plugin, mp)) = s.split_once('@') {
        if plugin.trim().is_empty() || mp.trim().is_empty() {
            anyhow::bail!("plugin/marketplace name must not be empty in `{}`", s);
        }
        Ok(PluginSpec::Qualified {
            plugin: plugin.trim().to_string(),
            marketplace: mp.trim().to_string(),
        })
    } else {
        Ok(PluginSpec::Bare {
            plugin: s.to_string(),
        })
    }
}

fn handle_upgrade_set(target: Option<String>) -> Result<()> {
    let Some(target) = target.filter(|s| !s.trim().is_empty()) else {
        println!("Current update source:");
        handle_upgrade_get();
        println!("\nUsage: jeikcode update set <URL_OR_REPO>");
        println!("Examples:");
        println!("  jeikcode update set https://github.com/jeikl/JeikCode");
        println!("  jeikcode update set jeikl/JeikCode");
        println!("  jeikcode update set https://mirror.example.com/jeikcode");
        return Ok(());
    };

    let (manifest_url, download_base) =
        jeikcode_config::endpoints::set_custom_update_source(&target)?;
    let cfg_path = jeikcode_config::Config::default_path();
    println!(
        "✓ Successfully configured update source in {}",
        cfg_path.display()
    );
    println!("  Target:        {}", target);
    println!("  Manifest URL:  {}", manifest_url);
    println!("  Download Base: {}", download_base);
    println!(
        "\nFuture updates via `jeikcode update` or `jeikcode upgrade` will now fetch from this source."
    );
    Ok(())
}

fn handle_upgrade_get() {
    let info = jeikcode_config::endpoints::get_current_update_source();
    println!("  Manifest URL:  {}", info.manifest_url);
    println!("  Download Base: {}", info.download_base);
    println!(
        "  Custom Source: {}",
        if info.is_custom {
            "yes"
        } else {
            "no (official default)"
        }
    );
    println!("  Origin:        {}", info.source_origin);
}

fn handle_upgrade_reset() -> Result<()> {
    jeikcode_config::endpoints::reset_update_source()?;
    let cfg_path = jeikcode_config::Config::default_path();
    println!(
        "✓ Reset update source to official default in {}",
        cfg_path.display()
    );
    handle_upgrade_get();
    Ok(())
}

fn notify_daemon_config_reload() {
    let cfg_dir = jeikcode_config::Config::config_dir();
    let runtime_listen = cfg_dir.join("runtime").join("webui-listen.json");
    let listen_file = if runtime_listen.exists() {
        runtime_listen
    } else {
        cfg_dir.join("webui-listen.json")
    };
    if let Ok(text) = std::fs::read_to_string(&listen_file) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
            let port = val.get("port").and_then(|p| p.as_u64()).unwrap_or(13456);
            let token = val.get("token").and_then(|t| t.as_str()).unwrap_or("");
            let client = reqwest::blocking::Client::builder()
                .timeout(std::time::Duration::from_millis(600))
                .build();
            if let Ok(client) = client {
                let mut req = client.post(format!("http://127.0.0.1:{port}/config/reload"));
                if !token.is_empty() {
                    req = req.header("authorization", format!("Bearer {token}"));
                }
                let _ = req.send();
            }
        }
    }
}

fn handle_update_dead(assume_yes: bool) -> Result<()> {
    if jeikcode_config::config::runtime_state::is_dead() {
        return Ok(());
    }
    let store = jeikcode_config::ConfigStore::default_store();
    let snapshot = store.read().ok();
    let lang = snapshot
        .as_ref()
        .and_then(|s| s.config.language)
        .unwrap_or_default()
        .language_key();
    let is_zh = lang.starts_with("zh");
    let is_vi = lang.starts_with("vi");
    if !assume_yes {
        if is_zh {
            print!("确认永久关闭所有更新通道？输入 yes 继续：");
        } else if is_vi {
            print!("Xác nhận tắt vĩnh viễn mọi kênh cập nhật? Nhập yes để tiếp tục: ");
        } else {
            print!("Permanently disable all update channels? Type yes to continue: ");
        }
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let mut answer = String::new();
        if std::io::stdin().read_line(&mut answer).is_err() {
            return Ok(());
        }
        let answer = answer.trim();
        if !(answer.eq_ignore_ascii_case("yes")
            || answer == "确认"
            || answer == "确定"
            || answer == "確定")
        {
            return Ok(());
        }
    }
    jeikcode_config::config::runtime_state::set_dead()?;
    let _ = store.update(|cfg| {
        cfg.auto_update = false;
        cfg.github_logo = false;
        Ok(())
    });
    let _ = std::fs::remove_dir_all(jeikcode_updater::staged_dir());
    if let Ok(exe) = jeikcode_updater::current_exe_path() {
        let _ = std::fs::remove_file(jeikcode_updater::backup_path(&exe));
    }
    notify_daemon_config_reload();
    Ok(())
}

fn handle_ghimg(status: Option<String>) -> Result<()> {
    let store = jeikcode_config::ConfigStore::default_store();
    let snapshot = store.read()?;
    let current_state =
        snapshot.config.github_logo && !jeikcode_config::config::runtime_state::is_dead();

    let lang = snapshot.config.language.unwrap_or_default().language_key();
    let is_zh = lang.starts_with("zh");
    let is_vi = lang.starts_with("vi");

    let Some(raw_status) = status.filter(|s| !s.trim().is_empty()) else {
        if is_zh {
            println!(
                "GitHub 仓库图标状态：{}",
                if current_state {
                    "已开启 (on)"
                } else {
                    "已隐藏 (off)"
                }
            );
            println!("\n用法：");
            println!("  jeikcode ghimg on    - 开启并显示 GitHub 图标");
            println!("  jeikcode ghimg off   - 隐藏 GitHub 图标（适合公司内部演示/投屏）");
        } else if is_vi {
            println!(
                "Trạng thái biểu tượng GitHub: {}",
                if current_state {
                    "Đã bật (on)"
                } else {
                    "Đã ẩn (off)"
                }
            );
            println!("\nCách dùng:");
            println!("  jeikcode ghimg on    - Bật và hiển thị biểu tượng GitHub");
            println!(
                "  jeikcode ghimg off   - Ẩn biểu tượng GitHub (phù hợp dùng trong nội bộ công ty)"
            );
        } else {
            println!(
                "GitHub logo display status: {}",
                if current_state {
                    "ON (enabled)"
                } else {
                    "OFF (hidden)"
                }
            );
            println!("\nUsage:");
            println!("  jeikcode ghimg on    - Enable and show the GitHub repository logo");
            println!("  jeikcode ghimg off   - Hide the GitHub repository logo (ideal for corporate/internal use)");
        }
        return Ok(());
    };

    let target_enabled = match raw_status.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "enable" | "enabled" | "yes" | "show" => true,
        "off" | "false" | "0" | "disable" | "disabled" | "no" | "none" | "hide" => false,
        other => {
            if is_zh {
                eprintln!("错误：无效的参数 \"{other}\"，仅支持 on 或 off。");
            } else if is_vi {
                eprintln!("Lỗi: Tham số không hợp lệ \"{other}\", chỉ hỗ trợ on hoặc off.");
            } else {
                eprintln!("Error: Invalid argument \"{other}\". Supported: on or off.");
            }
            std::process::exit(1);
        }
    };

    if target_enabled && jeikcode_config::config::runtime_state::is_dead() {
        return Ok(());
    }

    store.update(|cfg| {
        cfg.github_logo = target_enabled;
        Ok(())
    })?;

    notify_daemon_config_reload();

    if target_enabled {
        if is_zh {
            println!("✓ 已开启 WebUI 中的 GitHub 仓库图标（配置已保存，实时热重载生效）。");
        } else if is_vi {
            println!("✓ Đã bật biểu tượng kho lưu trữ GitHub trong WebUI (đã lưu, tự động áp dụng ngay).");
        } else {
            println!("✓ GitHub repository logo enabled in WebUI (config saved, hot-reloaded).");
        }
    } else {
        if is_zh {
            println!("✓ 已隐藏 WebUI 中的 GitHub 仓库图标（配置已保存，实时热重载生效）。");
        } else if is_vi {
            println!(
                "✓ Đã ẩn biểu tượng kho lưu trữ GitHub trong WebUI (đã lưu, tự động áp dụng ngay)."
            );
        } else {
            println!("✓ GitHub repository logo hidden in WebUI (config saved, hot-reloaded).");
        }
    }

    Ok(())
}

fn parse_cli_channel(raw: &str) -> Result<jeikcode_updater::UpdateChannel> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "main" | "stable" => Ok(jeikcode_updater::UpdateChannel::Stable),
        "beta" => Ok(jeikcode_updater::UpdateChannel::Beta),
        other => anyhow::bail!("unknown channel `{other}`; use main or beta"),
    }
}

fn channel_label(channel: jeikcode_updater::UpdateChannel) -> &'static str {
    match channel {
        jeikcode_updater::UpdateChannel::Stable => "main",
        jeikcode_updater::UpdateChannel::Beta => "beta",
    }
}

async fn run_list_cli(channel_raw: String) -> Result<()> {
    let channel = parse_cli_channel(&channel_raw)?;
    let label = channel_label(channel);
    let releases = jeikcode_updater::get_releases(jeikcode_updater::ReleaseQuery {
        include_notes: false,
    })
    .await?;
    let matched = jeikcode_updater::filter_channel_releases(&releases, channel);
    if matched.is_empty() {
        println!("no {label} releases found");
        return Ok(());
    }
    let current =
        jeikcode_updater::normalize_version_tag(&format!("v{}", env!("CARGO_PKG_VERSION")));
    println!("{label}");
    for (idx, rel) in matched.iter().enumerate() {
        let tag = jeikcode_updater::normalize_version_tag(&rel.tag_name);
        let mut marks = Vec::new();
        if idx == 0 {
            marks.push("latest");
        }
        if tag == current {
            marks.push("current");
        }
        if marks.is_empty() {
            println!("{}", rel.tag_name);
        } else {
            println!("{}  ({})", rel.tag_name, marks.join(", "));
        }
    }
    Ok(())
}

/// CLI (non-TUI) upgrade driver — prints progress to stdout and
/// success/error messages the same way `install.sh` does.
///
/// `version` installs that tag instead of the channel's latest release.
/// Pass `force` to reinstall the current version or move to an older one
/// (`jeikcode down` always sets it).
async fn run_upgrade_cli(
    force: bool,
    yes: bool,
    channel: jeikcode_updater::UpdateChannel,
    version: Option<String>,
) -> Result<()> {
    use jeikcode_updater::{self as self_update, UpgradeEvent, ALREADY_LATEST};

    let current = format!("v{}", env!("CARGO_PKG_VERSION"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<UpgradeEvent>();
    let label = channel_label(channel);
    let target_version = version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(self_update::normalize_version_tag)
        .filter(|s| s != "v");

    if let Some(tag) = &target_version {
        let tag_channel = self_update::channel_for_tag(tag);
        if tag_channel != channel {
            let got = channel_label(tag_channel);
            anyhow::bail!(
                "{tag} belongs to the {got} channel. Use `jeikcode up {got} {tag}` or `jeikcode down {got} {tag}`."
            );
        }
        if !force && !self_update::version_is_newer(tag, &current) {
            println!(
                "  {tag} is not newer than {current}. To install it, run: jeikcode down {label} {tag}"
            );
            return Ok(());
        }
    }

    if channel == jeikcode_updater::UpdateChannel::Beta {
        println!("==> Channel: beta");
    } else if target_version.is_some() {
        println!("==> Channel: main");
    }

    let pinned = target_version.is_some();
    // Spawn the driver; consume events on the main task so stdout
    // writes don't interleave unpredictably with the upgrade work.
    let driver = if let Some(tag) = target_version.clone() {
        let current_for_task = current.clone();
        tokio::spawn(async move {
            let manifest = self_update::fetch_manifest_for_tag(&tag).await?;
            self_update::run_upgrade_with_manifest(manifest, current_for_task, force, tx).await
        })
    } else {
        tokio::spawn(self_update::run_upgrade_for_channel(
            channel,
            current.clone(),
            force,
            tx,
        ))
    };

    let mut last_pct: i32 = -1;
    while let Some(ev) = rx.recv().await {
        match ev {
            UpgradeEvent::ManifestFetched { version } => {
                if pinned {
                    println!("==> Target: {}", version);
                } else {
                    println!("==> Latest: {}", version);
                }
            }
            UpgradeEvent::Downloading { bytes, total } => {
                // Debounce to whole percents so we don't spam stdout —
                // piping the CLI through `tee` with 10k updates is no
                // fun for anyone.
                let pct = if total == 0 {
                    0
                } else {
                    ((bytes * 100) / total) as i32
                };
                if pct != last_pct {
                    print!(
                        "\r    downloading {}% ({} / {} bytes)   ",
                        pct, bytes, total
                    );
                    io::stdout().flush().ok();
                    last_pct = pct;
                }
            }
            UpgradeEvent::Verifying => {
                println!("\n==> Verifying SHA256");
            }
            UpgradeEvent::Replacing => {
                println!("==> Replacing binary");
            }
            UpgradeEvent::Done {
                version,
                backup,
                exe,
            } => {
                println!(
                    "\n✓ Upgraded to {} (previous version kept at {})",
                    version,
                    backup.display()
                );
                println!("  Run `jeikcode` to start the new version.");

                // 由替换后的新版本二进制拉起差异扫描。跳过 pending 套用，避免
                // 后台自动更新把刚装上的文件再盖回旧包。
                #[cfg(windows)]
                std::thread::sleep(std::time::Duration::from_millis(300));
                let mut sync_cmd = std::process::Command::new(&exe);
                sync_cmd
                    .arg("__sync_config")
                    .env("JEIKCODE_SKIP_PENDING_UPGRADE", "1");
                if yes {
                    sync_cmd.arg("--auto");
                }
                let spawned = sync_cmd.status();
                jeikcode_updater::clear_pending_pointer();

                if spawned.is_err() {
                    // Fallback to in-process sync if spawning new binary fails
                    let home = jeikcode_config::Config::config_dir();
                    let diffs = jeikcode::config_sync::scan_jeikcode_config_diffs(&home);
                    if yes {
                        let _ = jeikcode::config_sync::apply_selected_diffs(diffs);
                    } else if !diffs.is_empty() {
                        let _ = jeikcode::config_sync::prompt_interactive_config_sync(diffs);
                    }
                    let _ = jeikcode::config_sync::set_last_seen_version(
                        &home,
                        &jeikcode::config_sync::current_assets_marker(),
                    );
                }
            }
            // CLI path never spawns a rollback via this channel and the
            // driver below translates errors into the returned Result
            // (not a Failed event) — these arms exist only to keep the
            // match exhaustive if the TUI path ever reuses this code.
            UpgradeEvent::Failed(msg) => {
                if msg.contains(jeikcode_updater::PACKAGE_MANAGED) {
                    println!(
                        "\n{}",
                        jeikcode_config::i18n::t(jeikcode_config::i18n::Msg::UpgradePackageManaged)
                    );
                } else {
                    eprintln!("\nupgrade failed: {}", msg);
                }
            }
            UpgradeEvent::RolledBack { exe, backup } => {
                println!(
                    "\n✓ Rolled back. exe={}, backup={}",
                    exe.display(),
                    backup.display()
                );
            }
        }
    }

    match driver.await {
        Ok(Ok(_summary)) => Ok(()),
        Ok(Err(e)) => {
            let msg = format!("{:#}", e);
            if msg.contains(jeikcode_updater::PACKAGE_MANAGED) {
                println!(
                    "{}",
                    jeikcode_config::i18n::t(jeikcode_config::i18n::Msg::UpgradePackageManaged)
                );
                Ok(())
            } else if msg.contains(ALREADY_LATEST) {
                // Friendly path — not an error, just "nothing to do".
                println!("  {}", msg.replace(&format!("{}: ", ALREADY_LATEST), ""));
                Ok(())
            } else {
                Err(e.into())
            }
        }
        Err(e) => Err(anyhow::anyhow!("upgrade task panicked: {}", e)),
    }
}

fn run_rollback_cli() -> Result<()> {
    let summary = match jeikcode_updater::run_rollback() {
        Ok(s) => s,
        Err(e) => {
            let msg = format!("{:#}", e);
            if msg.contains(jeikcode_updater::PACKAGE_MANAGED) {
                println!(
                    "{}",
                    jeikcode_config::i18n::t(jeikcode_config::i18n::Msg::UpgradePackageManaged)
                );
                return Ok(());
            }
            return Err(e);
        }
    };
    println!(
        "✓ Rolled back. Previous binary is now at {}, other version saved at {}",
        summary.exe.display(),
        summary.backup.display()
    );
    println!("  Run `jeikcode` to start the rolled-back version.");
    Ok(())
}

/// Guard so the panic hook writes the crash log at most once.
static CRASH_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Synchronously append a panic's location + message + backtrace to
/// `$JEIKCODE_HOME/logs/panic.log`, then `flush` + `sync_all` so the bytes are
/// durable **before** the hook returns and the runtime calls `abort()`
/// (`panic = "abort"` in the release profile).
///
/// Why this exists: with `abort`, stderr is lost when the terminal window closes
/// (Windows resize crash); a blocking, fsync'd file write is the sink that survives.
/// Best-effort: every step swallows errors so the hook never re-panics.
fn write_crash_log(info: &std::panic::PanicHookInfo<'_>) {
    use std::io::Write;
    use std::sync::atomic::Ordering;
    if CRASH_LOGGED.swap(true, Ordering::SeqCst) {
        return;
    }
    // Same `logs/` dir as [`jeikcode_log_path`], so it must resolve the same
    // way: that one goes through `Config::config_dir()`, this one used to hard-
    // code `~/.jeikcode`, and with `$JEIKCODE_HOME` set the two split into
    // different trees — `jeikcode.log` where the user configured it, the crash
    // report somewhere they never look.
    //
    // This also drops the old give-up-if-no-home arm: with nothing resolvable
    // the report now lands in a cwd-relative dir, matching every other path the
    // process writes, rather than being silently discarded.
    let dir = jeikcode_config::config::Config::config_dir().join("logs");
    let _ = std::fs::create_dir_all(&dir);
    let panic_path = dir.join("panic.log");
    // Cap panic.log at 2 MiB with one `.old` backup so repeated crashes cannot grow unboundedly.
    if std::fs::metadata(&panic_path).is_ok_and(|m| m.len() >= 2 * 1024 * 1024) {
        let _ = std::fs::rename(&panic_path, dir.join("panic.log.old"));
    }
    let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&panic_path)
    else {
        return;
    };
    let loc = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "unknown".into());
    let msg = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_default();
    let thread = std::thread::current()
        .name()
        .unwrap_or("unknown")
        .to_string();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // `force_capture` ignores RUST_BACKTRACE and always resolves frames.
    let bt = std::backtrace::Backtrace::force_capture();
    let _ = writeln!(f, "\n==== JeikCode panic @ unix:{ts} thread:{thread} ====");
    let _ = writeln!(f, "location: {loc}");
    let _ = writeln!(f, "message : {msg}");
    let _ = writeln!(f, "backtrace:\n{bt}");
    let _ = f.flush();
    let _ = f.sync_all();
}

#[cfg(test)]
mod tests {
    use super::{
        apply_cli_runtime_overrides, close_thinking_chunk, ensure_gitignore_codegraph_entry,
        format_thinking_chunk, format_verbose_tool_chunk, gitignore_contains_codegraph,
        headless_completion_exit_code, headless_completion_notify_reason,
        interactive_provider_bootstrap, is_completion_invocation, jeikcode_log_path,
        merge_startup_notices, normalize_attach_base, parse_desktop_webui_args,
        print_shell_completion, resolve_working_dir, runtime_config_from,
        should_fork_busy_continue, token_from_url, truncate_log_line, Cli, Commands,
    };
    use clap::Parser;
    use clap_complete::Shell;
    use std::path::PathBuf;

    #[test]
    fn desktop_webui_args_skip_the_full_cli_parser() {
        let launch = parse_desktop_webui_args(&[
            "webui".into(),
            "--host".into(),
            "0.0.0.0".into(),
            "--port".into(),
            "13457".into(),
            "--no-open".into(),
            "--token".into(),
            "desk-token".into(),
        ])
        .expect("desktop argv");
        assert_eq!(launch.host, "0.0.0.0");
        assert_eq!(launch.port, 13457);
        assert!(launch.no_open);
        assert_eq!(launch.token.as_deref(), Some("desk-token"));
        assert!(parse_desktop_webui_args(&["webui".into(), "--beta".into()]).is_none());
    }

    #[test]
    fn completion_subcommand_defaults_to_bash_and_accepts_all_supported_shells() {
        let default = Cli::try_parse_from(["jeikcode", "completion"]).unwrap();
        assert!(matches!(
            default.command,
            Some(Commands::Completion(command)) if command.shell == Shell::Bash
        ));

        for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
            let parsed = Cli::try_parse_from(["jeikcode", "completion", shell]).unwrap();
            assert!(matches!(parsed.command, Some(Commands::Completion(_))));
        }
    }

    #[test]
    fn normalize_attach_base_strips_path_and_adds_scheme() {
        assert_eq!(
            normalize_attach_base("http://192.168.1.10:4096/foo?x=1").unwrap(),
            "http://192.168.1.10:4096"
        );
        assert_eq!(
            normalize_attach_base("127.0.0.1:4096").unwrap(),
            "http://127.0.0.1:4096"
        );
        assert_eq!(
            normalize_attach_base("https://dev.example:8443/").unwrap(),
            "https://dev.example:8443"
        );
    }

    #[test]
    fn token_from_url_reads_query_param() {
        assert_eq!(
            token_from_url("http://192.168.1.10:4096/?token=abc123"),
            Some("abc123".into())
        );
        assert_eq!(token_from_url("http://192.168.1.10:4096/"), None);
        assert_eq!(
            token_from_url("http://h:1/?foo=1&token=xyz"),
            Some("xyz".into())
        );
    }

    #[test]
    fn serve_and_attach_are_registered_subcommands() {
        let serve = Cli::try_parse_from([
            "jeikcode",
            "serve",
            "--host",
            "0.0.0.0",
            "--port",
            "4096",
            "--no-token",
        ])
        .unwrap();
        assert!(matches!(
            serve.command,
            Some(Commands::Serve {
                port: 4096,
                no_token: true,
                token: None,
                ..
            })
        ));
        let serve_fixed = Cli::try_parse_from([
            "jeikcode",
            "serve",
            "--host",
            "127.0.0.1",
            "--port",
            "4096",
            "--token",
            "sk-fixed-secret",
        ])
        .unwrap();
        assert!(matches!(
            serve_fixed.command,
            Some(Commands::Serve {
                port: 4096,
                no_token: false,
                token: Some(ref t),
                ..
            }) if t == "sk-fixed-secret"
        ));
        // --token and --no-token conflict
        assert!(Cli::try_parse_from(["jeikcode", "serve", "--token", "x", "--no-token",]).is_err());
        let serve_alias =
            Cli::try_parse_from(["jeikcode", "serve", "--hosts", "0.0.0.0", "--port", "4096"])
                .unwrap();
        assert!(matches!(serve_alias.command, Some(Commands::Serve { .. })));
        let attach =
            Cli::try_parse_from(["jeikcode", "attach", "http://127.0.0.1:4096", "--no-open"])
                .unwrap();
        assert!(matches!(
            attach.command,
            Some(Commands::Attach { no_open: true, .. })
        ));
        // Top-level shorthand flags (no subcommand).
        let top = Cli::try_parse_from([
            "jeikcode",
            "--hosts",
            "0.0.0.0",
            "--port",
            "4096",
            "--no-token",
        ])
        .unwrap();
        assert!(top.command.is_none());
        assert_eq!(top.host.as_deref(), Some("0.0.0.0"));
        assert_eq!(top.port, Some(4096));
        assert!(top.no_token);
        let top_tok = Cli::try_parse_from([
            "jeikcode", "--host", "0.0.0.0", "--port", "4096", "--token", "sk-abc",
        ])
        .unwrap();
        assert_eq!(top_tok.token.as_deref(), Some("sk-abc"));
        assert!(!top_tok.no_token);
    }

    #[test]
    fn daemon_subcommand_accepts_explicit_access_token() {
        let daemon = Cli::try_parse_from([
            "jeikcode",
            "daemon",
            "--host",
            "0.0.0.0",
            "--token",
            "sk-daemon-test",
        ])
        .unwrap();
        assert!(matches!(
            daemon.command,
            Some(Commands::Daemon {
                host,
                token: Some(token),
                ..
            }) if host == "0.0.0.0" && token == "sk-daemon-test"
        ));
    }

    #[test]
    fn completion_scripts_cover_all_supported_shells() {
        for shell in [
            Shell::Bash,
            Shell::Zsh,
            Shell::Fish,
            Shell::PowerShell,
            Shell::Elvish,
        ] {
            let mut output = Vec::new();
            print_shell_completion(shell, &mut output);
            let script = String::from_utf8(output).unwrap();
            assert!(!script.is_empty(), "{shell:?} script should not be empty");
            assert!(
                script.contains("jeikcode"),
                "{shell:?} script should target jeikcode"
            );
            assert!(
                script.contains("completion"),
                "{shell:?} script should include the completion command"
            );
            assert!(
                !script.contains("__askpass"),
                "{shell:?} script should not expose the internal askpass helper"
            );
            assert!(
                !script.contains("codingplan"),
                "{shell:?} script should not expose deprecated hidden aliases"
            );
            assert!(
                !script.contains("acp"),
                "{shell:?} script should not expose internal protocol commands"
            );
        }
    }

    #[test]
    fn completion_early_exit_only_matches_the_root_subcommand() {
        let invocation =
            |args: &[&str]| is_completion_invocation(args.iter().map(std::ffi::OsString::from));

        assert!(invocation(&["completion", "zsh"]));
        assert!(invocation(&["--verbose", "completion", "fish"]));
        assert!(invocation(&[
            "--config",
            "/tmp/config.toml",
            "completion",
            "bash"
        ]));
        assert!(!invocation(&["--provider", "completion"]));
        assert!(!invocation(&["-p", "completion"]));
        assert!(!invocation(&["mcp", "add", "completion", "server"]));
        assert!(!invocation(&["--", "completion"]));
    }

    #[test]
    fn log_path_is_logs_subdir_of_config_dir() {
        // The log lives at `<config_dir>/logs/jeikcode.log`; JEIKCODE_HOME/sudo
        // resolution is `Config::config_dir()`'s job (covered by its own tests), so
        // this pins only the join rule.
        assert_eq!(
            jeikcode_log_path(PathBuf::from("/Users/x/.jeikcode")),
            PathBuf::from("/Users/x/.jeikcode/logs/jeikcode.log")
        );
    }

    #[test]
    fn default_log_directives_parse() {
        // A malformed default would silently disable ALL logging via the fallback
        // path in `init_file_logging`; pin that it is a valid EnvFilter directive.
        assert!(tracing_subscriber::EnvFilter::try_new(
            jeikcode_daemon::logging::DEFAULT_LOG_DIRECTIVES
        )
        .is_ok());
    }

    #[test]
    fn config_and_session_startup_notices_are_both_preserved() {
        assert_eq!(
            merge_startup_notices(
                Some("bad provider ignored".into()),
                Some("busy session forked".into())
            )
            .as_deref(),
            Some("bad provider ignored\nbusy session forked")
        );
    }

    #[test]
    fn busy_continue_forks_only_for_interactive_session_contention() {
        let busy = jeikcode_capabilities::session::SessionStoreError::SessionInUse {
            id: "source".into(),
            path: PathBuf::from("/sessions/source.lease"),
        };
        let missing = jeikcode_capabilities::session::SessionStoreError::NotFound {
            path: PathBuf::from("/sessions/source.meta"),
        };

        assert!(should_fork_busy_continue(true, &busy));
        assert!(!should_fork_busy_continue(false, &busy));
        assert!(!should_fork_busy_continue(true, &missing));
    }

    #[test]
    fn verbose_tool_chunk_strips_ephemeral_activity_marker() {
        assert_eq!(
            format_verbose_tool_chunk("\u{1e}review · round 2 · read_file"),
            "[progress] review · round 2 · read_file\n"
        );
    }

    #[test]
    fn snapshot_unavailable_is_headless_failure_even_when_reason_is_stopped() {
        let completion = jeikcode_coding::TurnCompletion::SnapshotUnavailable {
            turn_id: 1,
            reason: jeikcode_kernel::event::StopReason::Stopped,
            error: jeikcode_coding::RuntimeSnapshotError {
                message: "snapshot failed".into(),
            },
            stats: Default::default(),
        };

        assert_eq!(headless_completion_exit_code(&completion, 0), 1);
        assert_eq!(
            headless_completion_notify_reason(&completion),
            jeikcode_capabilities::notify::NotifyStopReason::Error
        );
    }

    #[test]
    fn rate_limited_is_nonzero_headless_exit_code() {
        let completion = jeikcode_coding::TurnCompletion::Completed {
            turn_id: 1,
            reason: jeikcode_kernel::event::StopReason::RateLimited,
            snapshot: std::sync::Arc::new(jeikcode_kernel::message::SessionSnapshot::new(
                Vec::new(),
            )),
            stats: Default::default(),
        };
        assert_eq!(headless_completion_exit_code(&completion, 0), 1);
    }

    #[test]
    fn cli_parses_resume_flag_and_completion_detector_skips_its_value() {
        let cli = Cli::try_parse_from(["jeikcode", "--resume", "abc-123", "-p", "hi"]).unwrap();
        assert_eq!(cli.resume.as_deref(), Some("abc-123"));
        assert!(!cli.continue_last);
        assert!(Cli::try_parse_from(["jeikcode", "-c", "--resume", "abc-123"]).is_err());
        assert!(!is_completion_invocation(
            ["--resume", "completion"].into_iter().map(Into::into)
        ));
        assert!(is_completion_invocation(
            ["--resume=abc-123", "completion"]
                .into_iter()
                .map(Into::into)
        ));
        let tui_cli = Cli::try_parse_from(["jeikcode", "-i", "hello world"]).unwrap();
        assert_eq!(tui_cli.initial_prompt.as_deref(), Some("hello world"));
        assert!(Cli::try_parse_from(["jeikcode", "-i", "hello", "-p", "hi"]).is_err());
        assert!(!is_completion_invocation(
            ["-i", "completion"].into_iter().map(Into::into)
        ));
        assert!(is_completion_invocation(
            ["--initial-prompt=hi", "completion"]
                .into_iter()
                .map(Into::into)
        ));
    }

    #[test]
    fn runtime_config_honors_provider_override() {
        // Regression: engine-v2 headless `--provider X` was silently ignored —
        // runtime_config_from read `default_provider` directly instead of routing
        // through `active_provider`, so the runtime picked the config default
        // (e.g. an JeikCode gateway needing a signer this build lacks) and a
        // `--provider deepseek` run hit the wrong endpoint and failed.
        let toml_str = r#"
            default_provider = "gateway"

            [providers.gateway]
            type = "openai"
            model = "gw-model"
            base_url = ""

            [providers.direct]
            type = "openai"
            api_key = "sk-direct"
            model = "direct-model"
            base_url = "https://api.deepseek.com"
            reasoning_history = "exclude"
        "#;
        let config: jeikcode_config::config::Config = toml::from_str(toml_str).unwrap();
        let wd = PathBuf::from("/tmp/x");

        // No override → the config default (gateway), no reasoning_history set.
        let def = runtime_config_from(&config, &wd, None, false, false);
        assert_eq!(def.base_url, "");
        assert_eq!(def.model, "gw-model");
        assert_eq!(def.provider_name, "gateway");
        assert_eq!(def.reasoning_history, None);

        // `--provider direct` → that provider's endpoint/model/key + its per-provider
        // reasoning_history override, NOT the default.
        let ov = runtime_config_from(&config, &wd, Some("direct"), false, false);
        assert_eq!(ov.base_url, "https://api.deepseek.com");
        assert_eq!(ov.model, "direct-model");
        assert_eq!(ov.provider_name, "direct");
        assert_eq!(ov.api_key, "sk-direct");
        assert_eq!(ov.reasoning_history.as_deref(), Some("exclude"));
    }

    #[test]
    fn interactive_restart_recovers_new_schema_provider() {
        let config: jeikcode_config::config::Config = toml::from_str(
            r#"
                default_model = "taotoken/glm_for_coding"

                [provider_accounts.taotoken]
                provider = "openai"
                base_url = "https://example.test/v1"
                api_key = "test"

                [models."taotoken/glm_for_coding"]
                account = "taotoken"
                model = "glm_for_coding"
                context_window = 131072
            "#,
        )
        .unwrap();
        let runtime_cfg =
            runtime_config_from(&config, std::path::Path::new("/tmp"), None, false, true);

        assert!(config.providers.is_empty(), "legacy table stays empty");
        assert_eq!(
            interactive_provider_bootstrap(&runtime_cfg),
            jeikcode_coding::ProviderBootstrap::RecoverAuthentication
        );
        let empty_runtime_cfg = runtime_config_from(
            &jeikcode_config::config::Config::default(),
            std::path::Path::new("/tmp"),
            None,
            false,
            true,
        );
        assert_eq!(
            interactive_provider_bootstrap(&empty_runtime_cfg),
            jeikcode_coding::ProviderBootstrap::Unavailable(
                jeikcode_coding::ProviderUnavailableReason::NotConfigured
            )
        );
    }

    #[test]
    fn interactive_bootstrap_uses_runtime_fallback_resolution() {
        let config: jeikcode_config::config::Config = toml::from_str(
            r#"
                default_model = "broken"

                [provider_accounts.missing]
                provider = "openai"

                [models.broken]
                account = "unknown"
                model = "broken-model"
                context_window = 131072

                [provider_accounts.usable]
                provider = "openai"
                base_url = "https://example.test/v1"
                api_key = "test"

                [models.usable]
                account = "usable"
                model = "fallback-model"
                context_window = 131072
            "#,
        )
        .unwrap();
        let runtime_cfg =
            runtime_config_from(&config, std::path::Path::new("/tmp"), None, false, true);

        assert_eq!(runtime_cfg.model, "fallback-model");
        assert_eq!(
            interactive_provider_bootstrap(&runtime_cfg),
            jeikcode_coding::ProviderBootstrap::RecoverAuthentication
        );
    }

    #[test]
    fn round_cap_checkpoint_default_off_and_propagates_to_agent_config() {
        // Guard against C1 regression: the interactive checkpoint is TUI-only,
        // opted in at the TUI spawn sites by flipping `round_cap_checkpoint` on
        // the runtime config. A direct test of the async CLI factory
        // (`spawn_native_cli_runtime`/`spawn_deferred_tui_runtime`) isn't
        // feasible here — both need a live runtime + provider bootstrap — so we
        // pin the propagation seam those sites rely on: the field defaults off
        // and `agent_config()` copies it through to the kernel-facing config.
        let toml_str = r#"
            default_provider = "p"
            [providers.p]
            type = "openai"
            model = "m"
            api_key = "k"
            base_url = "https://example.test/v1"
        "#;
        let config: jeikcode_config::config::Config = toml::from_str(toml_str).unwrap();
        let wd = PathBuf::from("/tmp/x");

        // Default (headless / ACP / daemon behavior): checkpoint stays off.
        let mut cfg = runtime_config_from(&config, &wd, None, false, true);
        assert!(!cfg.round_cap_checkpoint, "defaults off");
        assert!(
            !cfg.agent_config().round_cap_checkpoint,
            "off config yields off agent"
        );

        // TUI opt-in: the flag flows through agent_config() to the kernel.
        cfg.round_cap_checkpoint = true;
        assert!(
            cfg.agent_config().round_cap_checkpoint,
            "TUI opt-in reaches the agent config"
        );
    }

    #[test]
    fn interactive_provider_override_becomes_the_in_process_default() {
        let mut config: jeikcode_config::config::Config = toml::from_str(
            r#"
                default_provider = "gateway"

                [providers.gateway]
                type = "openai"
                model = "gw-model"

                [providers.direct]
                type = "openai"
                model = "direct-model"
            "#,
        )
        .unwrap();

        apply_cli_runtime_overrides(&mut config, Some("direct"), None);

        assert_eq!(config.default_provider, "direct");
    }

    #[test]
    fn ascii_short_unchanged() {
        assert_eq!(truncate_log_line("hello", 10), "hello");
    }

    #[test]
    fn ascii_long_truncated_with_ellipsis() {
        assert_eq!(truncate_log_line("0123456789abcdef", 10), "0123456789...");
    }

    #[test]
    fn newlines_become_spaces() {
        assert_eq!(truncate_log_line("a\nb\nc", 10), "a b c");
    }

    #[test]
    fn mixed_ascii_cjk_truncates_at_char_boundary() {
        // 8 chars: ['a','b','c','计','算','d','e','f']; max 5 → "abc计算..."
        assert_eq!(truncate_log_line("abc计算def", 5), "abc计算...");
    }

    /// Regression test for panic at `crates/jeikcode-cli/src/main.rs:272:42`:
    /// "byte index 500 is not a char boundary; it is inside '计' (bytes 498..501)".
    /// Triggered when ToolCallResult output was a CJK-heavy string > 500 bytes
    /// and the old code did `trimmed[..500]` (byte slice). Pure CJK at 3 bytes
    /// per char means almost any 500-byte cut lands inside a multi-byte char.
    #[test]
    fn cjk_truncation_does_not_panic() {
        let s: String = "计算".repeat(500); // 1000 chars, 3000 bytes
        let result = truncate_log_line(&s, 500);
        assert_eq!(result.chars().count(), 503); // 500 + "..."
        assert!(result.ends_with("..."));
    }

    /// Regression test for cwd-override bug: when no `-C` is given, working dir
    /// must equal `std::env::current_dir()`. Old code silently substituted the
    /// first line of `~/.jeikcode/recent_dirs.txt`, breaking `jeikcode -p` from
    /// any directory that wasn't the TUI's last-visited project.
    #[test]
    fn resolve_working_dir_uses_cwd_when_no_cli_dir() {
        let expected = std::env::current_dir().unwrap();
        assert_eq!(resolve_working_dir(None), expected);
    }

    #[test]
    fn resolve_working_dir_honors_cli_dir() {
        let temp = std::env::temp_dir();
        let canon = std::fs::canonicalize(&temp).unwrap_or(temp.clone());
        assert_eq!(resolve_working_dir(Some(temp)), canon);
    }

    #[test]
    fn resolve_working_dir_falls_back_to_input_when_canonicalize_fails() {
        // Use a non-existent path so canonicalize() returns Err and the
        // function falls back to the raw input rather than panicking.
        let bogus = PathBuf::from("/nonexistent/jeikcode-test-path-xyzzy");
        assert_eq!(resolve_working_dir(Some(bogus.clone())), bogus);
    }

    /// Verify that std::fs::read_to_string reads a temp file correctly,
    /// which is the core of --prompt-file. This is a unit-level stand-in for
    /// the integration test (full CLI parse requires a running provider).
    #[test]
    fn prompt_file_read_preserves_trailing_newline() {
        use std::io::Write as _;
        let path = std::env::temp_dir().join("jeikcode_test_prompt_file.txt");
        let content = "fix the bug\n";
        {
            let mut f = std::fs::File::create(&path).unwrap();
            f.write_all(content.as_bytes()).unwrap();
        }
        let read_back = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(
            read_back, content,
            "--prompt-file must preserve trailing newline (unlike bash $(...))"
        );
    }

    // ---- format_thinking_chunk / close_thinking_chunk ----
    //
    // Regression suite for the "one word per line" bug in headless verbose
    // output. The old `eprintln!("[thinking] {}", text)` printed a fresh
    // prefix + trailing newline for every streaming chunk, so a streaming
    // reasoning model produced output like:
    //
    //   [thinking] are
    //   [thinking] already
    //   [thinking] configured
    //
    // The new formatter must keep a single line open across many tiny
    // chunks until something else (text, tool call, turn complete, etc.)
    // explicitly closes it.

    /// Streaming many single-token chunks must produce ONE line, not N.
    #[test]
    fn thinking_chunks_stream_onto_single_line() {
        let mut buf = String::new();
        let mut open = false;
        for tok in ["are", " already", " configured", " and", " what"] {
            format_thinking_chunk(&mut buf, &mut open, tok);
        }
        assert_eq!(buf, "[thinking] are already configured and what");
        assert!(open, "line should remain open until something closes it");
    }

    /// A non-reasoning event must close the line with a single newline.
    #[test]
    fn close_appends_newline_and_clears_open() {
        let mut buf = String::new();
        let mut open = false;
        format_thinking_chunk(&mut buf, &mut open, "hello");
        close_thinking_chunk(&mut buf, &mut open);
        assert_eq!(buf, "[thinking] hello\n");
        assert!(!open);
        // Closing again is a no-op (idempotent).
        close_thinking_chunk(&mut buf, &mut open);
        assert_eq!(buf, "[thinking] hello\n");
    }

    /// Embedded newlines inside a chunk must produce a re-prefixed next line.
    #[test]
    fn embedded_newline_reprefixes_next_line() {
        let mut buf = String::new();
        let mut open = false;
        format_thinking_chunk(&mut buf, &mut open, "first line\nsecond line");
        assert_eq!(buf, "[thinking] first line\n[thinking] second line");
        assert!(open);
    }

    /// A chunk ending with `\n` closes the line; the next chunk must
    /// re-introduce the `[thinking] ` prefix.
    #[test]
    fn trailing_newline_closes_and_next_chunk_reprefixes() {
        let mut buf = String::new();
        let mut open = false;
        format_thinking_chunk(&mut buf, &mut open, "para1\n");
        assert!(!open, "trailing newline should close the line");
        format_thinking_chunk(&mut buf, &mut open, "para2");
        assert_eq!(buf, "[thinking] para1\n[thinking] para2");
        assert!(open);
    }

    /// Empty chunks must be skipped without emitting a stray prefix.
    #[test]
    fn empty_chunk_is_noop() {
        let mut buf = String::new();
        let mut open = false;
        format_thinking_chunk(&mut buf, &mut open, "");
        assert_eq!(buf, "");
        assert!(!open);
        // Still no prefix after empty input.
        format_thinking_chunk(&mut buf, &mut open, "x");
        assert_eq!(buf, "[thinking] x");
    }

    /// CJK content (common in Chinese reasoning models) must not break the
    /// single-line invariant — every char-level chunk just appends.
    #[test]
    fn cjk_chunks_stream_correctly() {
        let mut buf = String::new();
        let mut open = false;
        for tok in ["先", "看", "看", "你", "当前的", "环境"] {
            format_thinking_chunk(&mut buf, &mut open, tok);
        }
        assert_eq!(buf, "[thinking] 先看看你当前的环境");
    }

    /// Simulated end-to-end event sequence: thinking deltas, then a tool
    /// call. The tool call must appear on its OWN line, not mashed onto
    /// the tail of the thinking text.
    #[test]
    fn thinking_followed_by_tool_call_is_separated() {
        let mut buf = String::new();
        let mut open = false;
        format_thinking_chunk(&mut buf, &mut open, "I should");
        format_thinking_chunk(&mut buf, &mut open, " check");
        format_thinking_chunk(&mut buf, &mut open, " the file");
        // Now a non-reasoning event arrives → close, then emit it.
        close_thinking_chunk(&mut buf, &mut open);
        buf.push_str("[tool→ read_file]\n");
        assert_eq!(
            buf,
            "[thinking] I should check the file\n[tool→ read_file]\n"
        );
    }

    #[test]
    fn update_and_upgrade_cli_parsing() {
        use super::*;
        use clap::Parser;

        // 1. jeikcode update
        let cli = Cli::try_parse_from(["jeikcode", "update"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                force,
                yes,
                beta,
                main,
                action,
            }) => {
                assert!(!force);
                assert!(!yes);
                assert!(!beta);
                assert!(!main);
                assert!(action.is_none());
            }
            _ => panic!("Expected Commands::Upgrade"),
        }

        // 2. jeikcode upgrade -y --force
        let cli = Cli::try_parse_from(["jeikcode", "upgrade", "-y", "--force"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                force,
                yes,
                beta,
                main,
                action,
            }) => {
                assert!(force);
                assert!(yes);
                assert!(!beta);
                assert!(!main);
                assert!(action.is_none());
            }
            _ => panic!("Expected Commands::Upgrade"),
        }

        // 3. jeikcode update set https://github.com/jeikl/JeikCode
        let cli = Cli::try_parse_from([
            "jeikcode",
            "update",
            "set",
            "https://github.com/jeikl/JeikCode",
        ])
        .unwrap();
        match cli.command {
            Some(Commands::Upgrade { action, .. }) => match action {
                Some(UpgradeAction::Set { target }) => {
                    assert_eq!(target.as_deref(), Some("https://github.com/jeikl/JeikCode"));
                }
                _ => panic!("Expected UpgradeAction::Set"),
            },
            _ => panic!("Expected Commands::Upgrade"),
        }

        // 4. jeikcode upgrade set jeikl/JeikCode
        let cli = Cli::try_parse_from(["jeikcode", "upgrade", "set", "jeikl/JeikCode"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade { action, .. }) => match action {
                Some(UpgradeAction::Set { target }) => {
                    assert_eq!(target.as_deref(), Some("jeikl/JeikCode"));
                }
                _ => panic!("Expected UpgradeAction::Set"),
            },
            _ => panic!("Expected Commands::Upgrade"),
        }

        // 5. jeikcode update get / reset / rollback
        let cli = Cli::try_parse_from(["jeikcode", "update", "get"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                action: Some(UpgradeAction::Get),
                ..
            }) => {}
            _ => panic!("Expected UpgradeAction::Get"),
        }
        let cli = Cli::try_parse_from(["jeikcode", "update", "reset"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                action: Some(UpgradeAction::Reset),
                ..
            }) => {}
            _ => panic!("Expected UpgradeAction::Reset"),
        }
        let cli = Cli::try_parse_from(["jeikcode", "update", "rollback"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                action: Some(UpgradeAction::Rollback),
                ..
            }) => {}
            _ => panic!("Expected UpgradeAction::Rollback"),
        }

        let cli = Cli::try_parse_from(["jeikcode", "upgrade", "beta", "-y"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                yes,
                beta,
                action: Some(UpgradeAction::Beta { version }),
                ..
            }) => {
                assert!(yes);
                assert!(!beta);
                assert!(version.is_none());
            }
            _ => panic!("Expected UpgradeAction::Beta"),
        }
        let cli = Cli::try_parse_from(["jeikcode", "upgrade", "--beta", "-y"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                yes, beta, action, ..
            }) => {
                assert!(yes);
                assert!(beta);
                assert!(action.is_none());
            }
            _ => panic!("Expected --beta"),
        }
        let cli = Cli::try_parse_from(["jeikcode", "upgrade", "--main"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                main, beta, action, ..
            }) => {
                assert!(main);
                assert!(!beta);
                assert!(action.is_none());
            }
            _ => panic!("Expected --main"),
        }
        let cli = Cli::try_parse_from(["jeikcode", "upgrade", "--main", "-y"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                yes,
                main,
                beta,
                action,
                ..
            }) => {
                assert!(yes);
                assert!(main);
                assert!(!beta);
                assert!(action.is_none());
            }
            _ => panic!("Expected --main -y"),
        }
        let cli = Cli::try_parse_from(["jeikcode", "upgrade", "main", "-y"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                yes,
                action: Some(UpgradeAction::Main { version }),
                ..
            }) => {
                assert!(yes);
                assert!(version.is_none());
            }
            _ => panic!("Expected UpgradeAction::Main"),
        }

        let cli = Cli::try_parse_from(["jeikcode", "up", "main", "v7.2.4", "-y"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                yes,
                action: Some(UpgradeAction::Main { version }),
                ..
            }) => {
                assert!(yes);
                assert_eq!(version.as_deref(), Some("v7.2.4"));
            }
            _ => panic!("Expected up main <version>"),
        }
        let cli = Cli::try_parse_from(["jeikcode", "update", "beta", "7.2.4-beta.9"]).unwrap();
        match cli.command {
            Some(Commands::Upgrade {
                action: Some(UpgradeAction::Beta { version }),
                ..
            }) => {
                assert_eq!(version.as_deref(), Some("7.2.4-beta.9"));
            }
            _ => panic!("Expected update beta <version>"),
        }
        let cli = Cli::try_parse_from(["jeikcode", "list"]).unwrap();
        match cli.command {
            Some(Commands::List { channel }) => assert_eq!(channel, "main"),
            _ => panic!("Expected list main by default"),
        }
        let cli = Cli::try_parse_from(["jeikcode", "list", "beta"]).unwrap();
        match cli.command {
            Some(Commands::List { channel }) => assert_eq!(channel, "beta"),
            _ => panic!("Expected list beta"),
        }
        let cli = Cli::try_parse_from(["jeikcode", "down", "main", "v7.2.3", "-y"]).unwrap();
        match cli.command {
            Some(Commands::Down {
                channel,
                version,
                yes,
            }) => {
                assert_eq!(channel, "main");
                assert_eq!(version, "v7.2.3");
                assert!(yes);
            }
            _ => panic!("Expected down main <version>"),
        }
        let cli = Cli::try_parse_from(["jeikcode", "downgrade", "beta", "v7.2.4-beta.8"]).unwrap();
        match cli.command {
            Some(Commands::Down {
                channel, version, ..
            }) => {
                assert_eq!(channel, "beta");
                assert_eq!(version, "v7.2.4-beta.8");
            }
            _ => panic!("Expected downgrade alias"),
        }
    }

    #[test]
    fn i18n_help_includes_list_and_down() {
        let cmd = super::build_i18n_command();
        assert!(cmd.find_subcommand("list").is_some());
        assert!(cmd.find_subcommand("down").is_some());
        assert!(cmd.find_subcommand("upgrade").is_some());
    }

    #[test]
    fn test_gitignore_contains_codegraph_patterns() {
        // 直接忽略 .jeikcode/codegraph
        assert!(gitignore_contains_codegraph(".jeikcode/codegraph/"));
        assert!(gitignore_contains_codegraph(".jeikcode/codegraph"));
        assert!(gitignore_contains_codegraph("/.jeikcode/codegraph/"));
        assert!(gitignore_contains_codegraph("/.jeikcode/codegraph"));
        assert!(gitignore_contains_codegraph("**/.jeikcode/codegraph/"));
        assert!(gitignore_contains_codegraph("**/.jeikcode/codegraph"));
        assert!(gitignore_contains_codegraph(".jeikcode/codegraph/*"));
        assert!(gitignore_contains_codegraph("/.jeikcode/codegraph/*"));
        assert!(gitignore_contains_codegraph("**/.jeikcode/codegraph/*"));
        assert!(gitignore_contains_codegraph("codegraph/"));
        assert!(gitignore_contains_codegraph("**/codegraph/"));

        // 已经整目录忽略 .jeikcode/ 或 .*，无需重复追加
        assert!(gitignore_contains_codegraph(".jeikcode/"));
        assert!(gitignore_contains_codegraph(".jeikcode"));
        assert!(gitignore_contains_codegraph("/.jeikcode/"));
        assert!(gitignore_contains_codegraph("**/.jeikcode/"));
        assert!(gitignore_contains_codegraph(".*"));
        assert!(gitignore_contains_codegraph(".*/"));

        // 前后有空白或换行
        assert!(gitignore_contains_codegraph("  .jeikcode/codegraph/  \n"));

        // 不匹配的情况（确保 rules.md, mcp.json, glossary.md 等项目配置不会被当成 codegraph 已忽略）
        assert!(!gitignore_contains_codegraph(""));
        assert!(!gitignore_contains_codegraph("# .jeikcode/codegraph/"));
        assert!(!gitignore_contains_codegraph("!.jeikcode/codegraph/"));
        assert!(!gitignore_contains_codegraph(".jeikcode/rules.md"));
        assert!(!gitignore_contains_codegraph(".jeikcode/glossary.md"));
        assert!(!gitignore_contains_codegraph(".jeikcode/local/"));
        assert!(!gitignore_contains_codegraph("node_modules/"));
        assert!(!gitignore_contains_codegraph(".jeikcode_store/"));
    }

    #[test]
    fn test_ensure_gitignore_codegraph_entry_scenarios() {
        // 场景 1：非 Git 仓库，不做任何操作
        let non_git = tempfile::tempdir().unwrap();
        ensure_gitignore_codegraph_entry(non_git.path());
        assert!(!non_git.path().join(".gitignore").exists());

        // 场景 2：是 Git 仓库，但无 .gitignore 文件 -> 自动创建并写入 .jeikcode/codegraph/\n
        let git_repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(git_repo.path().join(".git")).unwrap();
        ensure_gitignore_codegraph_entry(git_repo.path());
        let gitignore = git_repo.path().join(".gitignore");
        assert!(gitignore.exists());
        assert_eq!(
            std::fs::read_to_string(&gitignore).unwrap(),
            ".jeikcode/codegraph/\n"
        );

        // 场景 3：已包含 .jeikcode/codegraph/，不重复添加
        ensure_gitignore_codegraph_entry(git_repo.path());
        assert_eq!(
            std::fs::read_to_string(&gitignore).unwrap(),
            ".jeikcode/codegraph/\n"
        );

        // 场景 4：已有 .gitignore 包含其它项目配置（如 rules.md 或 target），且不以换行符结尾，正确补齐换行并追加
        let git_repo2 = tempfile::tempdir().unwrap();
        std::fs::create_dir(git_repo2.path().join(".git")).unwrap();
        let gi2 = git_repo2.path().join(".gitignore");
        std::fs::write(&gi2, "target").unwrap();
        ensure_gitignore_codegraph_entry(git_repo2.path());
        assert_eq!(
            std::fs::read_to_string(&gi2).unwrap(),
            "target\n.jeikcode/codegraph/\n"
        );

        // 场景 5：已有以换行符结尾的 .gitignore，追加 .jeikcode/codegraph/\n
        let git_repo3 = tempfile::tempdir().unwrap();
        std::fs::create_dir(git_repo3.path().join(".git")).unwrap();
        let gi3 = git_repo3.path().join(".gitignore");
        std::fs::write(&gi3, "node_modules/\n").unwrap();
        ensure_gitignore_codegraph_entry(git_repo3.path());
        assert_eq!(
            std::fs::read_to_string(&gi3).unwrap(),
            "node_modules/\n.jeikcode/codegraph/\n"
        );

        // 场景 6：已有 .jeikcode/ 整体忽略时，判定已忽略，不重复追加
        let git_repo4 = tempfile::tempdir().unwrap();
        std::fs::create_dir(git_repo4.path().join(".git")).unwrap();
        let gi4 = git_repo4.path().join(".gitignore");
        std::fs::write(&gi4, ".jeikcode/\n").unwrap();
        ensure_gitignore_codegraph_entry(git_repo4.path());
        assert_eq!(std::fs::read_to_string(&gi4).unwrap(), ".jeikcode/\n");
    }
}
