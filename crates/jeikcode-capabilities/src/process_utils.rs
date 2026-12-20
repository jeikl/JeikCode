//! Platform-specific process utilities (console-window suppression, shell-command
//! construction, UTF-8 locale, admin check). Consumed here plus by the CLI/TUI drivers.
//!
//! On Windows, a GUI / **console-less** parent (the jeikcode-daemon behind
//! clawbot/OpenClaw) that spawns a console program (cmd.exe, git, a language
//! server, …) makes Windows allocate a *fresh* console window for the
//! child — it flashes on the desktop every turn. A TUI parent does NOT show
//! this because the child inherits the TUI's existing console. `CREATE_NO_WINDOW`
//! tells Windows not to allocate one at all, fixing the daemon case without
//! affecting the TUI.
//!
//! NOTE: `creation_flags` is set-only — std cannot read it back — so this flag
//! is not unit-testable off Windows; coverage here is structural (the spawn path
//! routes through this helper) and the behavior must be verified on a Windows build.

/// Apply `CREATE_NO_WINDOW` to a `tokio::process::Command` on Windows; no-op
/// elsewhere. `tokio`'s `creation_flags` is an inherent method on Windows, so
/// (unlike the `_sync` std variant) no `CommandExt` import is needed.
#[cfg(target_os = "windows")]
pub fn suppress_console_window(cmd: &mut tokio::process::Command) {
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

/// Unix `setsid` + `TIOCNOTTY` equivalent: the child must not inherit or allocate
/// an interactive console window. On Windows 11, `CREATE_NEW_CONSOLE` forces
/// the OS console host (Windows Terminal / conhost) to spawn a visible console window,
/// flashing black CMD boxes every turn.
///
/// Using `CREATE_NO_WINDOW` ensures no console window is created, while standard
/// handles are safely redirected through piped/null stdio.
#[cfg(target_os = "windows")]
pub fn detach_from_console(cmd: &mut tokio::process::Command) {
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
pub fn detach_from_console(_cmd: &mut tokio::process::Command) {}

#[cfg(not(target_os = "windows"))]
pub fn suppress_console_window(_cmd: &mut tokio::process::Command) {}

/// Apply `CREATE_NO_WINDOW` to a `std::process::Command` on Windows; no-op
/// elsewhere. The std `creation_flags` requires `CommandExt` in scope.
#[cfg(target_os = "windows")]
pub fn suppress_console_window_sync(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
pub fn suppress_console_window_sync(_cmd: &mut std::process::Command) {}

/// RAII owner of a Windows Job Object configured with
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Every process assigned to the job —
/// and every process THOSE spawn — dies when either [`JobHandle::terminate`]
/// runs or the last handle to the job closes (this guard dropping, INCLUDING
/// when the jeikcode process itself is killed and the OS closes its handles).
///
/// Why: on Windows the Bash tool's only cleanup is `kill_on_drop`, which
/// terminates the direct child (`cmd.exe` / Git Bash) but NOT its descendants.
/// A timed-out `mvn compile` orphans the `java` compiler JVM (and pipeline
/// sub-shells / busybox applets); the JVM keeps burning CPU and holds `target/`
/// locks, so the next compile is slower and also times out → a runaway that
/// pins the machine. The job makes the whole tree reapable in one call and,
/// via kill-on-close, guarantees nothing survives jeikcode itself.
#[cfg(target_os = "windows")]
pub struct JobHandle(windows_sys::Win32::Foundation::HANDLE);

// The HANDLE is an opaque kernel handle; safe to move/share across the threads
// of tokio's multithreaded runtime.
#[cfg(target_os = "windows")]
unsafe impl Send for JobHandle {}
#[cfg(target_os = "windows")]
unsafe impl Sync for JobHandle {}

#[cfg(target_os = "windows")]
impl JobHandle {
    /// Terminate every process in the job (children and grandchildren).
    /// Idempotent — a job whose processes already exited terminates to a no-op.
    pub fn terminate(&self) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        if !self.0.is_null() {
            // Exit code 1: the tree was force-killed, not a clean exit.
            unsafe { TerminateJobObject(self.0, 1) };
        }
    }

    /// Clear KILL_ON_JOB_CLOSE before the guard is dropped so a normally-exited
    /// foreground command's surviving descendants are not killed by CloseHandle.
    pub fn disarm_kill_on_close(&self) {
        use windows_sys::Win32::System::JobObjects::{
            JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_PRIORITY_CLASS,
        };
        use windows_sys::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;
        if self.0.is_null() {
            return;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PRIORITY_CLASS;
        info.BasicLimitInformation.PriorityClass = BELOW_NORMAL_PRIORITY_CLASS;
        unsafe {
            SetInformationJobObject(
                self.0,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for JobHandle {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        if !self.0.is_null() {
            // KILL_ON_JOB_CLOSE: closing the last handle terminates whatever is
            // still in the job — reaping the tree on cancel (the wait future is
            // dropped) or on an jeikcode crash/kill.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// Assign `child` (and everything it later spawns) to a fresh kill-on-close Job
/// Object; return the guard to hold for the child's lifetime. `None` if any
/// Win32 call fails — the caller then relies on the pre-existing direct-child
/// `kill_on_drop`, which is no worse than before.
///
/// Tiny race: a grandchild spawned in the microseconds between `CreateProcess`
/// (inside `spawn`) and `AssignProcessToJobObject` here escapes the job. In
/// practice the shell takes milliseconds to initialise before it spawns
/// `mvn`/pipeline children, so assigning immediately after spawn captures them.
/// Fully closing the window would need `CREATE_SUSPENDED` + `ResumeThread`,
/// which tokio's `Child` doesn't expose.
#[cfg(target_os = "windows")]
pub fn assign_child_to_kill_on_close_job(child: &tokio::process::Child) -> Option<JobHandle> {
    assign_child_to_job(child, true)
}

/// Assign `child` to a Job Object so [`JobHandle::terminate`] can reap the tree.
/// MCP stdio always uses `kill_on_close` so the tree dies with JeikCode.
#[cfg(target_os = "windows")]
pub fn assign_child_to_job(
    child: &tokio::process::Child,
    kill_on_close: bool,
) -> Option<JobHandle> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PRIORITY_CLASS,
    };
    use windows_sys::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;

    let proc_handle = child.raw_handle()? as HANDLE;
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        let mut limit_flags = JOB_OBJECT_LIMIT_PRIORITY_CLASS;
        if kill_on_close {
            limit_flags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        }
        info.BasicLimitInformation.LimitFlags = limit_flags;
        // 降低作业对象进程优先级，防止重度编译或高耗能脚本抢占 Windows 核心资源导致系统界面和网络通信卡死
        info.BasicLimitInformation.PriorityClass = BELOW_NORMAL_PRIORITY_CLASS;
        let set_ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if set_ok == 0 || AssignProcessToJobObject(job, proc_handle) == 0 {
            CloseHandle(job);
            return None;
        }
        Some(JobHandle(job))
    }
}

/// Sum of user+kernel time in 100ns units for every process in the job, or
/// `None` if the query fails (caller treats that as unknown busy).
#[cfg(target_os = "windows")]
impl JobHandle {
    pub fn cpu_100ns(&self) -> Option<u64> {
        use windows_sys::Win32::System::JobObjects::{
            JobObjectBasicAccountingInformation, QueryInformationJobObject,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        };
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        let mut ret = 0u32;
        let ok = unsafe {
            QueryInformationJobObject(
                self.0,
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as *mut core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                &mut ret,
            )
        };
        if ok == 0 {
            return None;
        }
        Some((info.TotalUserTime as u64).saturating_add(info.TotalKernelTime as u64))
    }

    /// `(cpu_100ns, read+write transfer bytes)` for the whole job.
    pub fn cpu_and_io(&self) -> Option<(u64, u64)> {
        use windows_sys::Win32::System::JobObjects::{
            JobObjectBasicAndIoAccountingInformation, QueryInformationJobObject,
            JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION,
        };
        let mut info: JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        let mut ret = 0u32;
        let ok = unsafe {
            QueryInformationJobObject(
                self.0,
                JobObjectBasicAndIoAccountingInformation,
                &mut info as *mut _ as *mut core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION>() as u32,
                &mut ret,
            )
        };
        if ok == 0 {
            return self.cpu_100ns().map(|c| (c, 0));
        }
        let cpu = (info.BasicInfo.TotalUserTime as u64)
            .saturating_add(info.BasicInfo.TotalKernelTime as u64);
        let io = info
            .IoInfo
            .ReadTransferCount
            .saturating_add(info.IoInfo.WriteTransferCount)
            .saturating_add(info.IoInfo.OtherTransferCount);
        Some((cpu, io))
    }

    /// Enumerate live process IDs currently assigned to this Job.
    pub fn process_ids(&self) -> Vec<u32> {
        use windows_sys::Win32::System::JobObjects::{
            JobObjectBasicProcessIdList, QueryInformationJobObject, JOBOBJECT_BASIC_PROCESS_ID_LIST,
        };
        if self.0.is_null() {
            return Vec::new();
        }
        const CAPACITY: usize = 512;
        let header = std::mem::size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
        let total = header + CAPACITY.saturating_sub(1) * std::mem::size_of::<usize>();
        // Allocate in usize words so the buffer satisfies the struct's alignment.
        let words = total.div_ceil(std::mem::size_of::<usize>());
        let mut storage = vec![0usize; words];
        let storage_bytes = storage.len() * std::mem::size_of::<usize>();
        let mut ret = 0u32;
        let ok = unsafe {
            QueryInformationJobObject(
                self.0,
                JobObjectBasicProcessIdList,
                storage.as_mut_ptr() as *mut core::ffi::c_void,
                storage_bytes as u32,
                &mut ret,
            )
        };
        if ok == 0 {
            return Vec::new();
        }
        let count = unsafe {
            (*(storage.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST)).NumberOfProcessIdsInList
                as usize
        }
        .min(CAPACITY);
        let offset = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList);
        let base = storage.as_ptr() as *const u8;
        (0..count)
            .filter_map(|i| {
                let pid = unsafe {
                    base.add(offset + i * std::mem::size_of::<usize>())
                        .cast::<usize>()
                        .read_unaligned()
                } as u32;
                (pid > 0).then_some(pid)
            })
            .collect()
    }

    /// Kill only known build/console helper processes in this Job (telemetry,
    /// debug-symbol servers, console hosts) while preserving real user descendants.
    pub fn terminate_background_helpers(&self) {
        let ids = self.process_ids();
        let has_real_workload = ids.iter().any(|pid| !is_background_helper_process(*pid));
        for pid in ids {
            let Some(name) = process_image_name(pid) else {
                continue;
            };
            if !is_background_helper_image_name(&name) {
                continue;
            }
            // The hidden console host is shared by every console child of this
            // shell. Killing it while a real descendant is still attached makes
            // Windows PowerShell fail in ConsoleControl with Win32Exception /
            // 0xC0000142 popups. Let conhost exit naturally with its last client
            // (or via TerminateJobObject when the job is actually being torn down).
            if has_real_workload && is_console_host_image(&name) {
                continue;
            }
            terminate_process_by_pid(pid);
        }
    }

    /// True when every remaining job member is a non-workload helper process.
    pub fn only_background_helpers_remain(&self) -> bool {
        let ids = self.process_ids();
        !ids.is_empty() && ids.iter().all(|pid| is_background_helper_process(*pid))
    }

    /// 查询作业对象内当前仍在运行的活动进程数量。
    pub fn active_processes(&self) -> Option<u32> {
        use windows_sys::Win32::System::JobObjects::{
            JobObjectBasicAccountingInformation, QueryInformationJobObject,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        };
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        let mut ret = 0u32;
        let ok = unsafe {
            QueryInformationJobObject(
                self.0,
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as *mut core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                &mut ret,
            )
        };
        if ok == 0 {
            return None;
        }
        Some(info.ActiveProcesses)
    }
}

/// Process basenames spawned by compilers/toolchains (or Windows console
/// infrastructure) that are not the user's workload. They may outlive the
/// command shell inside a Windows Job (e.g. MSVC `vctip.exe` telemetry or
/// `mspdbsrv.exe`) and must not keep a background task marked running or
/// survive as an orphan after normal command exit.
pub fn is_console_host_image(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "conhost.exe" | "openconsole.exe")
}

pub fn is_background_helper_image_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "vctip.exe" | "mspdbsrv.exe") || is_console_host_image(name)
}

#[cfg(target_os = "windows")]
fn process_image_name(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut len) };
    unsafe { CloseHandle(handle) };
    if ok == 0 || len == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&buffer[..len as usize]);
    path.rsplit(['\\', '/']).next().map(|s| s.to_string())
}

#[cfg(target_os = "windows")]
pub fn is_background_helper_process(pid: u32) -> bool {
    process_image_name(pid).is_some_and(|name| is_background_helper_image_name(&name))
}

#[cfg(not(target_os = "windows"))]
pub fn is_background_helper_process(_pid: u32) -> bool {
    false
}

#[cfg(target_os = "windows")]
fn terminate_process_by_pid(pid: u32) -> bool {
    terminate_process_by_pid_and_wait(pid, 0)
}

#[cfg(target_os = "windows")]
fn terminate_process_by_pid_and_wait(pid: u32, wait_ms: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_TERMINATE,
    };
    if pid == 0 {
        return false;
    }
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let ok = unsafe { TerminateProcess(handle, 1) };
    if ok != 0 && wait_ms > 0 {
        unsafe {
            WaitForSingleObject(handle, wait_ms);
        }
    }
    unsafe { CloseHandle(handle) };
    ok != 0
}

/// 操作系统级单进程存活探针（仅供日志 LRU 免疫与重启残留核验）。
pub fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        const STILL_ACTIVE: u32 = 259;
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return false;
        }
        let mut code: u32 = 0;
        let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
        unsafe { CloseHandle(handle) };
        ok != 0 && code == STILL_ACTIVE
    }
    #[cfg(unix)]
    {
        if pid > i32::MAX as u32 {
            return false;
        }
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(e) if e == libc::EPERM
        )
    }
    #[cfg(not(any(target_os = "windows", unix)))]
    {
        let _ = pid;
        false
    }
}

/// Unix 进程组存活探针（`killpg(pgid, 0)`）。
#[cfg(unix)]
pub fn pgroup_is_alive(pgid: u32) -> bool {
    if pgid == 0 || pgid > i32::MAX as u32 {
        return false;
    }
    let rc = unsafe { libc::killpg(pgid as libc::pid_t, 0) };
    if rc == 0 {
        return true;
    }
    matches!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(e) if e == libc::EPERM
    )
}

/// Best-effort fallback tree-kill for the rare case the Job Object couldn't be
/// created/assigned (so [`assign_child_to_kill_on_close_job`] returned `None`).
/// `taskkill /T` walks the live parent→child tree and force-kills all of it —
/// a defense-in-depth net so a job-setup failure still doesn't orphan a runaway
/// `mvn`/`java`. Fire-and-forget: spawned console-suppressed and not awaited (on
/// Windows a dropped `Child` handle leaves no zombie).
#[cfg(target_os = "windows")]
pub fn taskkill_tree(pid: u32) {
    let mut cmd = std::process::Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
    suppress_console_window_sync(&mut cmd);
    let _ = cmd.spawn();
}

/// Force-kill a shell's whole descendant tree on Windows: terminate the Job
/// Object if it was set up, else fall back to `taskkill /T` rooted at `pid`
/// (the direct child). The single entry point every Bash spawn path calls, so
/// their Windows cleanup can't drift apart. `pid` is `None` only if the child
/// was already reaped (nothing to kill).
#[cfg(target_os = "windows")]
pub fn kill_windows_tree(job: &Option<JobHandle>, pid: Option<u32>) {
    kill_windows_tree_ref(job.as_ref(), pid);
}

#[cfg(target_os = "windows")]
pub fn kill_windows_tree_ref(job: Option<&JobHandle>, pid: Option<u32>) {
    match job {
        Some(job) => {
            if let Some(root_pid) = pid {
                // Terminate console/workload descendants before the root shell.
                // Killing bash first tears down its hidden console; a PowerShell
                // child still in ConsoleControl startup then aborts with
                // Win32Exception / 0xC0000142 and raises a Windows error popup.
                for member in job.process_ids() {
                    if member == root_pid {
                        continue;
                    }
                    let Some(name) = process_image_name(member) else {
                        continue;
                    };
                    if is_console_host_image(&name) {
                        continue;
                    }
                    terminate_process_by_pid_and_wait(member, 100);
                }
                terminate_process_by_pid_and_wait(root_pid, 100);
            }
            job.terminate();
        }
        None => {
            if let Some(pid) = pid {
                taskkill_tree(pid);
            }
        }
    }
}

/// Build a shell command that runs `command` through the platform shell.
///
/// - Windows: `cmd.exe /C <command>` — the command string is passed via
///   `raw_arg` so cmd.exe receives it **verbatim**. Using the normal `.arg()`
///   would apply std's `CommandLineToArgvW` quoting, which cmd.exe does NOT
///   follow — embedded quotes / `%VAR%` / `^` etc. would be mangled. This
///   mirrors the spawn in `tool/bash.rs` (and `auth/oauth.rs`).
/// - Other: `sh -c <command>`.
///
/// Caller still chains env/stdio/`kill_on_drop` and `suppress_console_window`
/// as needed; this only fixes the program + command-string wiring.
#[cfg(target_os = "windows")]
pub fn shell_command(command: &str) -> tokio::process::Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = tokio::process::Command::new("cmd.exe");
    cmd.arg("/C");
    cmd.as_std_mut().raw_arg(command);
    cmd
}

/// See the Windows variant above.
#[cfg(not(target_os = "windows"))]
pub fn shell_command(command: &str) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c").arg(command);
    #[cfg(unix)]
    apply_utf8_locale_env(&mut cmd);
    cmd
}

/// Detect whether the current process is running with administrator/root
/// privileges.
///
/// - Windows: calls `CheckTokenMembership(NULL, BUILTIN\Administrators)`
///   which correctly handles UAC split-token (returns `false` when NOT
///   elevated). This is the recommended replacement for the deprecated
///   `IsUserAnAdmin()`.
/// - Unix: checks `geteuid() == 0` (root).
/// - Other platforms: returns `false` (safe default — a missed warning is
///   preferable to a false alarm).
#[cfg(target_os = "windows")]
pub fn is_running_as_admin() -> bool {
    use windows_sys::Win32::Security::{
        AllocateAndInitializeSid, CheckTokenMembership, FreeSid, PSID, SECURITY_NT_AUTHORITY,
        SID_IDENTIFIER_AUTHORITY,
    };

    unsafe {
        let mut sid: PSID = std::ptr::null_mut();
        let authority: SID_IDENTIFIER_AUTHORITY = SECURITY_NT_AUTHORITY;

        // S-1-5-32-544: BUILTIN\Administrators group.
        // Uses literal RIDs 32 (SECURITY_BUILTIN_DOMAIN_RID) and 544
        // (DOMAIN_ALIAS_RID_ADMINS) to avoid pulling in the
        // Win32_System_SystemServices feature flag.
        let result = AllocateAndInitializeSid(
            &authority, 2,   // nSubAuthorityCount
            32,  // SECURITY_BUILTIN_DOMAIN_RID
            544, // DOMAIN_ALIAS_RID_ADMINS
            0, 0, 0, 0, 0, 0, &mut sid,
        );

        if result == 0 {
            return false;
        }

        let mut is_member: i32 = 0;
        // NULL token handle = current thread's effective token
        if CheckTokenMembership(std::ptr::null_mut(), sid, &mut is_member) == 0 {
            FreeSid(sid);
            return false;
        }

        FreeSid(sid);

        is_member != 0
    }
}

#[cfg(unix)]
pub fn is_running_as_admin() -> bool {
    unsafe { libc::geteuid() == 0 }
}

#[cfg(not(any(target_os = "windows", unix)))]
pub fn is_running_as_admin() -> bool {
    false
}

#[cfg(test)]
pub(crate) struct EnvVarGuard {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl EnvVarGuard {
    pub(crate) fn new(keys: &[&'static str]) -> Self {
        use std::sync::{Mutex, OnceLock};

        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let lock = LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();
        let saved = keys
            .iter()
            .map(|&key| (key, std::env::var_os(key)))
            .collect();
        Self { saved, _lock: lock }
    }
}

#[cfg(test)]
impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        for (key, value) in &self.saved {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

#[cfg(target_os = "macos")]
const UTF8_CTYPE_FALLBACK: &str = "UTF-8";
#[cfg(target_os = "macos")]
const UTF8_LANG_FALLBACK: &str = "en_US.UTF-8";
#[cfg(target_os = "macos")]
const ALLOW_BARE_UTF8_CTYPE: bool = true;
#[cfg(all(unix, not(target_os = "macos")))]
const UTF8_CTYPE_FALLBACK: &str = "C.UTF-8";
#[cfg(all(unix, not(target_os = "macos")))]
const UTF8_LANG_FALLBACK: &str = "C.UTF-8";
#[cfg(all(unix, not(target_os = "macos")))]
const ALLOW_BARE_UTF8_CTYPE: bool = false;

#[cfg(unix)]
fn is_c_locale(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case("C") || trimmed.eq_ignore_ascii_case("POSIX")
}

#[cfg(unix)]
fn is_utf8_locale(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower.contains("utf-8") || lower.contains("utf8")
}

#[cfg(unix)]
fn is_bare_utf8_locale(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower == "utf-8" || lower == "utf8"
}

#[cfg(unix)]
pub(crate) fn normalize_utf8_locale_env(env: &mut std::collections::BTreeMap<String, String>) {
    let lc_all = env.get("LC_ALL").map(String::as_str);
    if lc_all.is_some_and(|value| is_utf8_locale(value) && !is_bare_utf8_locale(value)) {
        return;
    }
    if lc_all.is_some_and(|value| is_c_locale(value) || is_bare_utf8_locale(value)) {
        env.remove("LC_ALL");
    }

    let has_utf8_ctype = env.get("LC_CTYPE").is_some_and(|value| {
        is_utf8_locale(value) && (ALLOW_BARE_UTF8_CTYPE || !is_bare_utf8_locale(value))
    });
    if !has_utf8_ctype {
        env.insert("LC_CTYPE".to_string(), UTF8_CTYPE_FALLBACK.to_string());
    }

    let should_patch_lang = env
        .get("LANG")
        .map(|value| is_c_locale(value) || is_bare_utf8_locale(value))
        .unwrap_or(true);
    if should_patch_lang {
        env.insert("LANG".to_string(), UTF8_LANG_FALLBACK.to_string());
    }
}

#[cfg(unix)]
fn normalized_locale_env_from_process() -> std::collections::BTreeMap<String, String> {
    let mut env = std::collections::BTreeMap::new();
    for key in ["LC_ALL", "LC_CTYPE", "LANG"] {
        if let Some(value) = std::env::var_os(key) {
            env.insert(key.to_string(), value.into_string().unwrap_or_default());
        }
    }
    normalize_utf8_locale_env(&mut env);
    env
}

/// Dynamically captures the complete login/interactive shell environment on Unix systems.
/// This behaves identically to logging in via SSH, automatically evaluating:
/// - /etc/profile
/// - ~/.profile
/// - ~/.bash_profile / ~/.zprofile
/// - ~/.bashrc / ~/.zshrc
/// - Any custom CLI installers, conda, pyenv, cargo, or custom virtualenv paths.
#[cfg(unix)]
fn run_login_env_probe(
    shell: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const MAX_PROBE_BYTES: usize = 2 * 1024 * 1024;

    let mut cmd = Command::new(shell);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // 新建独立会话与进程组（pgid == pid），既脱离 /dev/tty 防止交互阻塞，也便于超时时整组强杀清理
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    let mut child = cmd.spawn().ok()?;
    let pgid = child.id() as libc::pid_t;
    let mut stdout = child.stdout.take()?;

    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let take = n.min(MAX_PROBE_BYTES.saturating_sub(buf.len()));
                    buf.extend_from_slice(&chunk[..take]);
                    if buf.len() >= MAX_PROBE_BYTES {
                        break;
                    }
                }
            }
        }
        let _ = tx.send(buf);
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // 若 .zshrc/.bashrc 拉起了继承 stdout 的后台子进程，子 shell 已退出但管道不会 EOF；短等后整组强杀放行
                let bytes = match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(bytes) => Some(bytes),
                    Err(_) => {
                        unsafe { libc::killpg(pgid, libc::SIGKILL) };
                        rx.recv_timeout(Duration::from_millis(200)).ok()
                    }
                };
                return status.success().then_some(bytes).flatten();
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    unsafe { libc::killpg(pgid, libc::SIGKILL) };
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                unsafe { libc::killpg(pgid, libc::SIGKILL) };
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(unix)]
pub(crate) fn capture_login_shell_env() -> Option<std::collections::HashMap<String, String>> {
    use std::collections::HashMap;
    use std::time::Duration;

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());
    let shell_name = std::path::Path::new(&shell)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");

    // Never pass `-i` (interactive) here. In interactive mode, shells (notably zsh on macOS)
    // initialize job control and usurp the terminal foreground process group via tcsetpgrp(),
    // leaving the parent process in the background where subsequent reads on stdin fail with EIO.
    // Instead, evaluate login profiles with `-l` and source user rc files non-interactively.
    let script = if shell_name == "zsh" {
        "[ -f ~/.zshrc ] && . ~/.zshrc >/dev/null 2>&1; env"
    } else if shell_name == "bash" {
        "[ -f ~/.bashrc ] && . ~/.bashrc >/dev/null 2>&1; env"
    } else if shell_name == "fish" {
        "env"
    } else {
        "[ -f ~/.profile ] && . ~/.profile >/dev/null 2>&1; env"
    };

    // 硬限时探测，避免用户 rc 脚本阻塞或后台子进程占用管道导致 OnceLock 永久锁死全部 BashTool
    let raw_stdout = run_login_env_probe(&shell, &["-l", "-c", script], Duration::from_secs(3))
        .or_else(|| run_login_env_probe(&shell, &["-l", "-c", "env"], Duration::from_secs(2)))?;

    let stdout = String::from_utf8_lossy(&raw_stdout);
    let mut map = HashMap::new();
    for line in stdout.lines() {
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            if !k.is_empty() && !k.starts_with('_') {
                map.insert(k.to_string(), v.to_string());
            }
        }
    }

    if map.is_empty() {
        None
    } else {
        Some(map)
    }
}

/// Global lazy-cached login shell environment snapshot.
#[cfg(unix)]
static LOGIN_SHELL_ENV: std::sync::OnceLock<Option<std::collections::HashMap<String, String>>> =
    std::sync::OnceLock::new();

#[cfg(unix)]
pub(crate) fn get_login_shell_env() -> Option<&'static std::collections::HashMap<String, String>> {
    LOGIN_SHELL_ENV
        .get_or_init(capture_login_shell_env)
        .as_ref()
}

/// Windows App Execution Alias stubs (`%LOCALAPPDATA%\Microsoft\WindowsApps\*.exe`).
/// `python3.exe` here is a 0-byte reparse point that opens the Store (exit 49)
/// instead of a real interpreter — same class of trap as `WindowsApps\bash.exe`.
pub(crate) fn is_windows_apps_alias(path: &std::path::Path) -> bool {
    let s = path
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('/', "\\");
    s.contains(r"\windowsapps\")
}

/// Locate a real CPython `python.exe` on Windows, skipping Store aliases.
/// Cached per-process (a few `where` + `stat`s).
#[cfg(windows)]
pub(crate) fn detect_windows_python() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    use std::sync::OnceLock;
    static CACHED: OnceLock<Option<PathBuf>> = OnceLock::new();
    CACHED.get_or_init(detect_windows_python_uncached).clone()
}

#[cfg(windows)]
fn detect_windows_python_uncached() -> Option<std::path::PathBuf> {
    use std::path::Path;

    for name in ["python", "python3"] {
        for p in where_exes(name) {
            if p.is_file() && !is_windows_apps_alias(&p) {
                return Some(p);
            }
        }
    }
    for p in where_exes("py") {
        if is_windows_apps_alias(&p) {
            continue;
        }
        if let Some(real) = py_launcher_executable(&p) {
            return Some(real);
        }
    }
    scan_common_python_installs()
        .into_iter()
        .find(|p| p.is_file() && !is_windows_apps_alias(Path::new(p)))
}

#[cfg(windows)]
fn where_exes(name: &str) -> Vec<std::path::PathBuf> {
    let mut cmd = std::process::Command::new("where");
    cmd.arg(name);
    suppress_console_window_sync(&mut cmd);
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| std::path::PathBuf::from(l.trim()))
        .filter(|p| !p.as_os_str().is_empty())
        .collect()
}

#[cfg(windows)]
fn py_launcher_executable(py_exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut cmd = std::process::Command::new(py_exe);
    cmd.args(["-3", "-c", "import sys; print(sys.executable)"]);
    suppress_console_window_sync(&mut cmd);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let exe = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if exe.is_empty() {
        return None;
    }
    let p = std::path::PathBuf::from(exe);
    if p.is_file() && !is_windows_apps_alias(&p) {
        Some(p)
    } else {
        None
    }
}

#[cfg(windows)]
fn scan_common_python_installs() -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;
    let mut found = Vec::new();
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(local) = dirs::data_local_dir() {
        roots.push(local.join("Programs").join("Python"));
    }
    if let Ok(pf) = std::env::var("ProgramFiles") {
        roots.push(PathBuf::from(pf).join("Python"));
    }
    for letter in b'C'..=b'G' {
        let drive = format!("{}:", letter as char);
        roots.push(PathBuf::from(format!(r"{drive}\Python")));
        roots.push(PathBuf::from(format!(r"{drive}\Program Files\Python")));
    }
    for root in roots {
        let direct = root.join("python.exe");
        if direct.is_file() {
            found.push(direct);
        }
        let Ok(rd) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut vers: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        vers.sort();
        vers.reverse();
        for v in vers {
            let exe = v.join("python.exe");
            if exe.is_file() {
                found.push(exe);
            }
        }
    }
    found
}

/// Cung cấp `python3` cho Git Bash/CMD mà không di chuyển executable Python.
/// Launcher của venv phải ở cạnh metadata; không copy, hardlink hay symlink
/// sang thư mục tạm. Caller native vẫn gọi executable thật qua head rewrite.
/// Bash: `"$@"` giữ nguyên argv sau khi shell phân tích cú pháp.
/// cmd: chỉ hỗ trợ quoting chuẩn của cmd với delayed expansion tắt ở caller;
/// `%VAR%` vẫn được caller mở rộng, không dùng CALL (phân tích lại lần hai).
/// Dấu quote nhúng tuân theo quy tắc argv của Python/Windows; ký tự điều khiển
/// shell phải nằm trong quote. Không bảo đảm argv tùy ý qua PowerShell -> .cmd;
/// PowerShell phải gọi đường dẫn Python thật qua cơ chế rewrite đầu lệnh.
#[cfg(windows)]
fn python3_shim_dir(real_python: &std::path::Path) -> Option<std::path::PathBuf> {
    let name = real_python
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if name.eq_ignore_ascii_case("python3.exe") {
        return real_python.parent().map(|p| p.to_path_buf());
    }
    let bash_path = real_python
        .to_str()?
        .replace('\\', "/")
        .replace('\'', "'\\''");
    let bash = format!("#!/bin/sh\nexec '{bash_path}' \"$@\"\n");
    // Nhân đôi % trong đường dẫn literal; tắt delayed expansion trong wrapper.
    // Caller cũng phải tắt nó để ! không bị mất trước khi wrapper chạy.
    let cmd_path = real_python.to_str()?.replace('%', "%%");
    let batch = format!(
        "@echo off\r\nsetlocal DisableDelayedExpansion\r\n\"{cmd_path}\" %*\r\nexit /b %errorlevel%\r\n"
    );
    // Phiên bản và nội dung tách biệt wrapper cũ từng được ghi trực tiếp.
    // Không xóa/thay file sai nội dung: từ chối để tránh đua với reader/writer.
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    ("atomic-v2", real_python, &bash, &batch).hash(&mut hash);
    let dir = std::env::temp_dir()
        .join("jeikcode-python-forwarders")
        .join(format!("v2-{:016x}", hash.finish()));
    std::fs::create_dir_all(&dir).ok()?;
    for (name, contents) in [("python3", bash), ("python3.cmd", batch)] {
        publish_python_wrapper(&dir.join(name), contents.as_bytes()).ok()?;
    }
    Some(dir)
}

// Tempfile cùng thư mục, ghi và flush hoàn chỉnh trước khi công bố không ghi đè.
// Windows không rename đè target đang tồn tại; writer thua chỉ xác nhận nội dung.
#[cfg(any(windows, test))]
fn publish_python_wrapper(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Write};
    let verify = || {
        if std::fs::read(path)? == contents {
            Ok(())
        } else {
            Err(Error::new(
                ErrorKind::InvalidData,
                "unexpected Python wrapper contents",
            ))
        }
    };
    match std::fs::read(path) {
        Ok(existing) if existing == contents => return Ok(()),
        Ok(_) => {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "unexpected Python wrapper contents",
            ))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut temporary =
        tempfile::NamedTempFile::new_in(path.parent().ok_or_else(|| {
            Error::new(ErrorKind::InvalidInput, "wrapper has no parent directory")
        })?)?;
    temporary.write_all(contents)?;
    temporary.flush()?;
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => verify(),
        Err(e) => Err(e.error),
    }
}

/// Replace command-position `python3` / `python3.exe` with the real interpreter
/// path. Windows App Execution Aliases (`python3` → Store stub) take precedence
/// over PATH for `CreateProcess`, so PATH-prepending alone is not enough.
pub(crate) fn rewrite_python3_heads(command: &str, real_python: &std::path::Path) -> String {
    let quoted = {
        let s = real_python.to_string_lossy().replace('\\', "/");
        if s.chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\''))
        {
            format!("\"{}\"", s.replace('"', "\\\""))
        } else {
            s
        }
    };
    let mut out = String::with_capacity(command.len() + quoted.len());
    let mut i = 0usize;
    let n = command.len();
    let mut cmd_start = true;
    let mut in_single = false;
    let mut in_double = false;
    while i < n {
        let c = command[i..].chars().next().unwrap();
        let clen = c.len_utf8();
        if in_single {
            out.push(c);
            if c == '\'' {
                in_single = false;
            }
            i += clen;
            continue;
        }
        if in_double {
            out.push(c);
            if c == '"' {
                in_double = false;
            }
            i += clen;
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
            ';' | '\n' | '(' | '{' => {
                out.push(c);
                cmd_start = true;
            }
            '|' | '&' => {
                out.push(c);
                cmd_start = true;
            }
            _ if c.is_whitespace() => out.push(c),
            _ => {
                if cmd_start {
                    if let Some(consumed) = match_python3_head(&command[i..]) {
                        out.push_str(&quoted);
                        i += consumed;
                        cmd_start = false;
                        continue;
                    }
                }
                out.push(c);
                cmd_start = false;
            }
        }
        i += clen;
    }
    out
}

#[cfg(windows)]
pub(crate) fn rewrite_python3_for_windows_shell(command: &str) -> String {
    match detect_windows_python() {
        Some(py) => rewrite_python3_heads(command, &py),
        None => command.to_string(),
    }
}

fn match_tool_head(s: &str, names: &[&str]) -> Option<usize> {
    let lower = s.to_ascii_lowercase();
    for cand in names {
        if lower.starts_with(cand) {
            let after = &s[cand.len()..];
            if after.is_empty()
                || after.starts_with(|c: char| {
                    c.is_whitespace() || matches!(c, ';' | '|' | '&' | ')' | '}' | '`')
                })
            {
                return Some(cand.len());
            }
        }
    }
    None
}

fn match_python3_head(s: &str) -> Option<usize> {
    match_tool_head(s, &["python3.exe", "python3"])
}

/// Linux models emit `rg`; Windows Git Bash ships GNU grep, not ripgrep.
/// When `rg` is absent, rewrite command-position `rg` to `grep -E` so pipes like
/// `git diff | rg -n pat` still work. `rg-only` flags (`--glob`) may still fail;
/// the cwd/platform hint on error covers that residual.
pub(crate) fn rewrite_rg_if_missing(command: &str) -> String {
    if rg_on_path() {
        return command.to_string();
    }
    rewrite_tool_heads(command, &["rg.exe", "rg"], "grep -E")
}

/// Rewrite unquoted Windows drive/UNC tokens `C:\foo` / `\\server\share` to
/// forward slashes so Git Bash does not eat `\U`/`\t` as escapes.
/// Quoted strings, regex `\n`, and `origin\main` are left alone.
pub(crate) fn rewrite_unquoted_windows_paths(command: &str) -> String {
    let normalized = command.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut i = 0usize;
    let n = normalized.len();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut token_start = true;
    while i < n {
        let c = normalized[i..].chars().next().unwrap();
        let clen = c.len_utf8();
        if in_single {
            out.push(c);
            if c == '\'' {
                in_single = false;
            }
            i += clen;
            continue;
        }
        if escaped {
            out.push(c);
            escaped = false;
            i += clen;
            continue;
        }
        if c == '\\' && in_double {
            out.push(c);
            escaped = true;
            i += clen;
            continue;
        }
        if in_double {
            out.push(c);
            if c == '"' {
                in_double = false;
            }
            i += clen;
            continue;
        }
        match c {
            _ if c.is_whitespace()
                || matches!(
                    c,
                    ';' | '|' | '&' | '(' | ')' | '{' | '}' | '<' | '>' | '\n'
                ) =>
            {
                out.push(c);
                token_start = true;
                i += clen;
            }
            _ if token_start => {
                if let Some((token, consumed)) = take_windows_path_token(&normalized[i..]) {
                    out.push_str(&token.replace('\\', "/"));
                    i += consumed;
                    token_start = false;
                } else {
                    if c == '\\' {
                        escaped = true;
                    }
                    out.push(c);
                    token_start = false;
                    i += clen;
                }
            }
            '\\' => {
                out.push(c);
                escaped = true;
                token_start = false;
                i += clen;
            }
            '\'' => {
                in_single = true;
                token_start = false;
                out.push(c);
                i += clen;
            }
            '"' => {
                in_double = true;
                token_start = false;
                out.push(c);
                i += clen;
            }
            _ => {
                out.push(c);
                token_start = false;
                i += clen;
            }
        }
    }
    out
}

fn take_windows_path_token(s: &str) -> Option<(String, usize)> {
    let drive = {
        let mut ch = s.chars();
        let letter = ch.next()?;
        letter.is_ascii_alphabetic() && ch.next() == Some(':') && ch.next() == Some('\\')
    };
    let unc = {
        let b = s.as_bytes();
        b.len() >= 3
            && b[0] == b'\\'
            && b[1] == b'\\'
            && (b[2].is_ascii_alphanumeric() || b[2] == b'.' || b[2] == b'-')
    };
    if !drive && !unc {
        return None;
    }
    let mut end = 0usize;
    for (idx, c) in s.char_indices() {
        if c.is_whitespace()
            || matches!(
                c,
                ';' | '|' | '&' | '(' | ')' | '{' | '}' | '<' | '>' | '\'' | '"'
            )
        {
            break;
        }
        end = idx + c.len_utf8();
    }
    if end == 0 {
        return None;
    }
    Some((s[..end].to_string(), end))
}

/// 跨平台自动转义双引号内包含的孤立反引号（`），阻断 Bash 命令替换引发的
/// `unexpected EOF while looking for matching ``'` 致命语法错误。
///
/// 在 POSIX Bash 规范中，双引号 `"..."` 内部单引号失去保护作用，而反引号仍会强制触发命令替换。
/// 当内联脚本（如 `python -c "..."` 或 `node -e "..."`）包含 Markdown 围栏或正则反引号时，
/// 必须在双引号内将未转义的反引号安全转义为 \`，让子进程接收原样字面量。
pub(crate) fn escape_unquoted_backticks_in_inline_script(cmd: &str) -> Option<String> {
    if !cmd.contains('`') {
        return None;
    }
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut changed = false;
    let mut out = String::with_capacity(cmd.len() + 8);

    let chars: Vec<char> = cmd.chars().collect();
    let n = chars.len();
    let mut i = 0;
    while i < n {
        let ch = chars[i];
        if escaped {
            out.push(ch);
            escaped = false;
            i += 1;
            continue;
        }
        if ch == '\\' && !in_single {
            out.push('\\');
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            out.push('"');
            i += 1;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            out.push('\'');
            i += 1;
            continue;
        }
        // 当处于双引号包裹内，遇到孤立的反引号（`）时，Bash 会将其解析为命令替换触发点
        // 将其转义为 \`，让 Bash 将其视为普通字面量传给子程序（如 python -c / node -e）
        if in_double && ch == '`' {
            out.push('\\');
            out.push('`');
            changed = true;
            i += 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    if changed {
        Some(out)
    } else {
        None
    }
}

/// 跨语言常见内联脚本解释器与编译器清单（支持小写比较，允许路径前缀与 .exe 后缀）
pub(crate) const INLINE_INTERPRETERS: &[&str] = &[
    // Python 生态
    "python",
    "python3",
    "py",
    "ipython",
    // JavaScript / TypeScript / Vue / 前端生态
    "node",
    "bun",
    "deno",
    "ts-node",
    "npx",
    // C / C++ 编译与即时解释
    "gcc",
    "clang",
    "g++",
    "clang++",
    "c++",
    "tcc",
    "cling",
    // Java 生态 (单文件源码运行 / JShell 评估)
    "java",
    "jshell",
    "javac",
    // C# / .NET 生态
    "dotnet-script",
    "csi",
    "dotnet",
    // Rust 与 Go
    "rustc",
    "cargo-eval",
    "cargo",
    "go",
    // 其他常用系统与脚本语言
    "ruby",
    "perl",
    "php",
    "lua",
    "rscript",
    "julia",
    "bash",
    "sh",
    "zsh",
];

/// 跨语言常见内联执行/求值参数标志
pub(crate) const INLINE_FLAGS: &[&str] = &[
    "-c", "-e", "--eval", "eval", "-r", "-p", "--print", "-run", "<<<", "--source",
];

/// 判断单词是否属于支持的内联解释器
fn is_matching_interpreter(word: &str) -> bool {
    let clean = word
        .trim_matches(|c: char| c == '"' || c == '\'' || c == '`')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(word)
        .strip_suffix(".exe")
        .unwrap_or(word)
        .to_ascii_lowercase();
    INLINE_INTERPRETERS.iter().any(|&item| item == clean)
}

/// 跨语言自动修复脚本解释器（Python, Node.js, C/C++, C#, Rust, Go, Vue 等）内联单引号参数中的 `\'` 转义。
///
/// 在 POSIX Bash 规范中，单引号 `'...'` 内部不允许使用 `\` 转义自身。
/// 当模型在单引号内编写包含单引号（如 Python 字符串、C/Rust 字符字面量 `'c'`、Node/Vue 模板属性等）的代码并写成 `\'` 时，
/// Bash 会在 `\'` 处提前闭合单引号，导致严重的语法解析失败。
/// 本函数智能识别各类语言解释器与内联执行器的单引号参数区域，将单引号区域内非法出现的 `\'` 自动重写为 POSIX Bash 标准的 `'\'''`。
pub(crate) fn heal_inline_script_single_quotes(cmd: &str) -> Option<String> {
    if !cmd.contains(r"\'") {
        return None;
    }

    let mut out = String::with_capacity(cmd.len() + 16);
    let mut changed = false;
    let chars: Vec<char> = cmd.chars().collect();
    let n = chars.len();
    let mut i = 0;

    let mut in_inline_single = false;
    let mut last_word = String::new();
    let mut saw_flag = false;

    while i < n {
        let ch = chars[i];

        if in_inline_single {
            // 在内联单引号脚本中遇到 \'，在 Bash 中单引号不能转义单引号，必须升格为标准 POSIX '\''（闭合前引号+转义单引号+开启后引号，共 4 字符）
            if ch == '\\' && i + 1 < n && chars[i + 1] == '\'' {
                out.push_str(r#"'\''"#);
                changed = true;
                i += 2;
                continue;
            }
            // 遇到孤立的单引号，标志着内联单引号脚本的结束
            if ch == '\'' {
                in_inline_single = false;
                out.push('\'');
                i += 1;
                continue;
            }
            out.push(ch);
            i += 1;
            continue;
        }

        // 普通词法模式下追踪解释器与内联 flag
        if ch == '\'' {
            if saw_flag {
                in_inline_single = true;
                saw_flag = false;
            }
            out.push('\'');
            i += 1;
            continue;
        }

        if ch.is_whitespace() || ch == ';' || ch == '|' || ch == '&' || ch == '(' {
            if !last_word.is_empty() {
                if INLINE_FLAGS
                    .iter()
                    .any(|&f| f.eq_ignore_ascii_case(&last_word))
                {
                    saw_flag = true;
                } else if is_matching_interpreter(&last_word) {
                    // 保留解释器上下文
                } else if !saw_flag {
                    saw_flag = false;
                }
                last_word.clear();
            }
            if ch == ';' || ch == '|' || ch == '&' || ch == '(' {
                saw_flag = false;
            }
            out.push(ch);
            i += 1;
            continue;
        }

        last_word.push(ch);
        out.push(ch);
        i += 1;
    }

    if changed {
        Some(out)
    } else {
        None
    }
}

/// 跨语言复杂内联脚本安全中转机制（Environment Variable Delivery）。
///
/// 当内联解释器脚本包含多行、Python/Go 三引号 `"""` / `'''` 或复杂嵌套引号时，
/// 在 Windows 平台直接作为命令行参数传递会遭受 Win32 CommandLineToArgvW 的连续引号折叠与反斜杠破坏。
/// 本函数将复杂内联脚本提取为独立的环境变量（如 `JEIK_INLINE_SCRIPT`），并将命令行参数重写为 `"$JEIK_INLINE_SCRIPT"`。
/// 子进程 Bash 启动时直接通过环境变量展开，完全免疫 Windows 命令行转义失真。
pub(crate) fn extract_inline_scripts_to_env(command: &str) -> (String, Vec<(String, String)>) {
    let mut env_vars = Vec::new();
    let mut out = String::with_capacity(command.len());
    let chars: Vec<char> = command.chars().collect();
    let n = chars.len();
    let mut i = 0;

    let mut last_word = String::new();
    let mut saw_interpreter = false;
    let mut saw_flag = false;

    while i < n {
        let ch = chars[i];

        if ch.is_whitespace() || ch == ';' || ch == '|' || ch == '&' || ch == '(' {
            if !last_word.is_empty() {
                if is_matching_interpreter(&last_word) {
                    saw_interpreter = true;
                } else if saw_interpreter
                    && INLINE_FLAGS
                        .iter()
                        .any(|&f| f.eq_ignore_ascii_case(&last_word))
                {
                    saw_flag = true;
                } else {
                    saw_interpreter = false;
                    saw_flag = false;
                }
                last_word.clear();
            }
            if ch == ';' || ch == '|' || ch == '&' || ch == '(' {
                saw_interpreter = false;
                saw_flag = false;
            }
            out.push(ch);
            i += 1;
            continue;
        }

        // 当检测到解释器 + flag 且遇到了单引号或双引号包裹的脚本参数
        if saw_flag && (ch == '\'' || ch == '"') {
            let quote_char = ch;
            let start = i + 1;
            let mut end = start;
            let mut escaped = false;
            let mut script_raw = String::new();

            while end < n {
                let sc = chars[end];
                if quote_char == '\'' {
                    // 单引号脚本处理：识别并折叠 '\'' 组合
                    if sc == '\'' {
                        // 检查是否是 '\''' 模式
                        if end + 3 < n
                            && chars[end + 1] == '\\'
                            && chars[end + 2] == '\''
                            && chars[end + 3] == '\''
                        {
                            script_raw.push('\'');
                            end += 4;
                            continue;
                        }
                        break;
                    }
                    script_raw.push(sc);
                    end += 1;
                } else {
                    // 双引号脚本处理
                    if escaped {
                        if sc == '"' || sc == '\\' {
                            script_raw.push(sc);
                        } else {
                            script_raw.push('\\');
                            script_raw.push(sc);
                        }
                        escaped = false;
                        end += 1;
                        continue;
                    }
                    if sc == '\\' {
                        escaped = true;
                        end += 1;
                        continue;
                    }
                    if sc == '"' {
                        break;
                    }
                    script_raw.push(sc);
                    end += 1;
                }
            }

            if end < n && chars[end] == quote_char {
                // 评估是否属于需要环境变量隔离的高危复杂脚本：
                // 1. 包含三引号 """ 或 '''
                // 2. 包含真实换行符
                // 3. 包含转义嵌套引号且长度 > 15
                let is_complex = script_raw.contains("\"\"\"")
                    || script_raw.contains("'''")
                    || script_raw.contains('\n')
                    || (quote_char == '"' && script_raw.contains('"') && script_raw.len() > 15);

                // 双引号下如果包含未经转义的 $ 或 `，保留给 shell 动态展开，不进行中转
                let has_shell_expansion =
                    quote_char == '"' && (script_raw.contains('$') || script_raw.contains('`'));

                if is_complex && !has_shell_expansion {
                    let var_name = if env_vars.is_empty() {
                        "JEIK_INLINE_SCRIPT".to_string()
                    } else {
                        format!("JEIK_INLINE_SCRIPT_{}", env_vars.len() + 1)
                    };
                    out.push_str(&format!("\"${var_name}\""));
                    env_vars.push((var_name, script_raw));
                    i = end + 1;
                    saw_flag = false;
                    saw_interpreter = false;
                    continue;
                }
            }
        }

        last_word.push(ch);
        out.push(ch);
        i += 1;
    }

    (out, env_vars)
}

pub(crate) fn rewrite_tool_heads(command: &str, names: &[&str], replacement: &str) -> String {
    let mut out = String::with_capacity(command.len() + replacement.len());
    let mut i = 0usize;
    let n = command.len();
    let mut cmd_start = true;
    let mut in_single = false;
    let mut in_double = false;
    while i < n {
        let c = command[i..].chars().next().unwrap();
        let clen = c.len_utf8();
        if in_single {
            out.push(c);
            if c == '\'' {
                in_single = false;
            }
            i += clen;
            continue;
        }
        if in_double {
            out.push(c);
            if c == '"' {
                in_double = false;
            }
            i += clen;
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
            ';' | '\n' | '(' | '{' => {
                out.push(c);
                cmd_start = true;
            }
            '|' | '&' => {
                out.push(c);
                cmd_start = true;
            }
            _ if c.is_whitespace() => out.push(c),
            _ => {
                if cmd_start {
                    if let Some(consumed) = match_tool_head(&command[i..], names) {
                        out.push_str(replacement);
                        i += consumed;
                        cmd_start = false;
                        continue;
                    }
                }
                out.push(c);
                cmd_start = false;
            }
        }
        i += clen;
    }
    out
}

fn rg_on_path() -> bool {
    #[cfg(windows)]
    {
        where_exes("rg")
            .into_iter()
            .any(|p| p.is_file() && !is_windows_apps_alias(&p))
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("sh")
            .args(["-c", "command -v rg >/dev/null 2>&1"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

#[cfg(windows)]
fn prepend_windows_python(all_paths: &mut Vec<std::path::PathBuf>) {
    let Some(py) = detect_windows_python() else {
        return;
    };
    if let Some(parent) = py.parent() {
        let parent = parent.to_path_buf();
        if parent.is_dir() && !all_paths.contains(&parent) {
            all_paths.insert(0, parent);
        }
    }
    if let Some(shim) = python3_shim_dir(&py) {
        if shim.is_dir() {
            all_paths.retain(|p| p != &shim);
            all_paths.insert(0, shim);
        }
    }
}

/// Build an enriched PATH environment variable that combines:
/// 1. The full PATH dynamically resolved from the user's interactive login shell (.bashrc/.profile)
/// 2. Current process PATH
/// 3. Static fallback candidate paths.
pub(crate) fn enriched_path_env() -> Option<std::ffi::OsString> {
    use std::path::PathBuf;

    #[cfg(unix)]
    {
        if let Some(env_map) = get_login_shell_env() {
            if let Some(login_path) = env_map.get("PATH") {
                return Some(std::ffi::OsString::from(login_path));
            }
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();

    #[cfg(any(feature = "tools", feature = "mcp", feature = "provider"))]
    let home = jeikcode_config::util::real_home_dir();
    #[cfg(not(any(feature = "tools", feature = "mcp", feature = "provider")))]
    let home = dirs::home_dir();

    if let Some(home) = home {
        candidates.push(home.join(".local").join("bin"));
        candidates.push(home.join("bin"));
        candidates.push(home.join(".cargo").join("bin"));
        candidates.push(home.join(".grok").join("bin"));
        candidates.push(home.join(".bun").join("bin"));
        candidates.push(home.join("go").join("bin"));

        let nvm_node = home.join(".nvm").join("versions").join("node");
        if let Ok(entries) = std::fs::read_dir(&nvm_node) {
            for entry in entries.flatten() {
                let bin_dir = entry.path().join("bin");
                if bin_dir.is_dir() {
                    candidates.push(bin_dir);
                }
            }
        }
        candidates.push(home.join(".nvm").join("current").join("bin"));
        candidates.push(home.join(".fnm").join("current").join("bin"));
        candidates.push(home.join(".volta").join("bin"));
    }

    #[cfg(unix)]
    {
        candidates.push(PathBuf::from("/usr/local/bin"));
        candidates.push(PathBuf::from("/usr/local/sbin"));
        candidates.push(PathBuf::from("/usr/bin"));
        candidates.push(PathBuf::from("/bin"));
        candidates.push(PathBuf::from("/usr/sbin"));
        candidates.push(PathBuf::from("/sbin"));
    }

    let existing_path = std::env::var_os("PATH");
    let mut all_paths: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    prepend_windows_python(&mut all_paths);

    for path in candidates {
        if path.is_dir() && !all_paths.contains(&path) {
            all_paths.push(path);
        }
    }

    if let Some(ref path_str) = existing_path {
        for path in std::env::split_paths(path_str) {
            if !all_paths.contains(&path) {
                all_paths.push(path);
            }
        }
    }

    if all_paths.is_empty() {
        existing_path
    } else {
        std::env::join_paths(all_paths).ok()
    }
}

/// Apply enriched PATH and login shell environment variables to an async tokio::process::Command.
pub(crate) fn apply_enriched_path_env(cmd: &mut tokio::process::Command) {
    #[cfg(unix)]
    {
        if let Some(env_map) = get_login_shell_env() {
            for (k, v) in env_map {
                if k != "PWD" && k != "OLDPWD" && k != "SHLVL" {
                    cmd.env(k, v);
                }
            }
        }
    }

    if let Some(path) = enriched_path_env() {
        cmd.env("PATH", path);
    }
}

/// Apply enriched PATH and login shell environment variables to a sync std::process::Command.
pub(crate) fn apply_enriched_path_env_sync(cmd: &mut std::process::Command) {
    #[cfg(unix)]
    {
        if let Some(env_map) = get_login_shell_env() {
            for (k, v) in env_map {
                if k != "PWD" && k != "OLDPWD" && k != "SHLVL" {
                    cmd.env(k, v);
                }
            }
        }
    }

    if let Some(path) = enriched_path_env() {
        cmd.env("PATH", path);
    }
}

/// Force non-interactive CLI defaults so pagers and credential prompts cannot
/// steal the TUI. Applied AFTER [`apply_enriched_path_env`] so a login-shell
/// `PAGER=less` / `SYSTEMD_PAGER` snapshot cannot win.
///
/// Do NOT set `CI=1`: that changes build/test behavior. Askpass env is applied
/// later and still wins for `sudo`/`ssh` password prompts.
pub(crate) fn apply_noninteractive_cli_env(cmd: &mut tokio::process::Command) {
    for (k, v) in NONINTERACTIVE_CLI_ENV {
        cmd.env(k, v);
    }
}

const NONINTERACTIVE_CLI_ENV: &[(&str, &str)] = &[
    ("PAGER", "cat"),
    ("GIT_PAGER", "cat"),
    ("GH_PAGER", "cat"),
    ("SYSTEMD_PAGER", "cat"),
    ("LESS", "FRX"),
    // Non-interactive editors: prevent Git rebase/merge/commit and CLI tools
    // from launching interactive text editors (vim, nano) that block the session.
    ("EDITOR", "true"),
    ("VISUAL", "true"),
    ("GIT_EDITOR", "true"),
    ("GIT_SEQUENCE_EDITOR", "true"),
    ("GIT_MERGE_AUTOEDIT", "no"),
    ("GIT_TERMINAL_PROMPT", "0"),
    // Git Credential Manager (Windows/macOS) otherwise opens a GUI or
    // console prompt that steals the TUI. Fail closed instead of hanging.
    ("GCM_INTERACTIVE", "never"),
    ("DEBIAN_FRONTEND", "noninteractive"),
    ("AWS_PAGER", ""),
    ("COMPOSER_NO_INTERACTION", "1"),
    // Prevent pip/npm/brew/terraform from hanging on confirmation prompts.
    ("PIP_NO_INPUT", "1"),
    ("npm_config_yes", "true"),
    ("HOMEBREW_NO_AUTO_UPDATE", "1"),
    ("TF_INPUT", "0"),
    ("APT_LISTCHANGES_FRONTEND", "none"),
];

/// Apply a UTF-8-capable locale to async subprocesses spawned from v2 capabilities.
#[cfg(unix)]
pub(crate) fn apply_utf8_locale_env(cmd: &mut tokio::process::Command) {
    let env = normalized_locale_env_from_process();
    for key in ["LC_ALL", "LC_CTYPE", "LANG"] {
        match env.get(key) {
            Some(value) => {
                cmd.env(key, value);
            }
            None => {
                cmd.env_remove(key);
            }
        }
    }
}

/// Apply a UTF-8-capable locale to sync subprocesses spawned from v2 capabilities.
#[cfg(unix)]
#[cfg_attr(not(feature = "skills"), allow(dead_code))]
pub(crate) fn apply_utf8_locale_env_sync(cmd: &mut std::process::Command) {
    let env = normalized_locale_env_from_process();
    for key in ["LC_ALL", "LC_CTYPE", "LANG"] {
        match env.get(key) {
            Some(value) => {
                cmd.env(key, value);
            }
            None => {
                cmd.env_remove(key);
            }
        }
    }
}

#[cfg(test)]
mod background_helper_tests {
    use super::*;

    #[test]
    fn helper_image_names_are_not_workloads() {
        assert!(is_background_helper_image_name("vctip.exe"));
        assert!(is_background_helper_image_name("VCTIP.EXE"));
        assert!(is_background_helper_image_name("mspdbsrv.exe"));
        assert!(is_background_helper_image_name("conhost.exe"));
        assert!(is_background_helper_image_name("OpenConsole.exe"));
        assert!(!is_background_helper_image_name("cargo.exe"));
        assert!(!is_background_helper_image_name("rustc.exe"));
        assert!(!is_background_helper_image_name("bash.exe"));
        assert!(!is_background_helper_image_name("python.exe"));
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn job_process_ids_expose_live_descendant_and_helper_filter_keeps_workloads() {
        let mut cmd = tokio::process::Command::new("cmd.exe");
        cmd.args(["/C", "ping -n 30 127.0.0.1 > nul"]);
        cmd.stdout(std::process::Stdio::null());
        cmd.stderr(std::process::Stdio::null());
        let mut child = cmd.spawn().expect("spawn cmd");
        let pid = child.id().expect("child pid");
        let job = assign_child_to_kill_on_close_job(&child).expect("assign job");
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let ids = job.process_ids();
        assert!(
            ids.contains(&pid),
            "job pids should contain child {pid}: {ids:?}"
        );
        assert!(
            !job.only_background_helpers_remain(),
            "cmd/ping is real workload, not a helper: {ids:?}"
        );
        job.terminate();
        drop(job);
        let _ = child.wait().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::collections::BTreeMap;

    // STRUCTURAL ONLY: `creation_flags` is set-only (std can't read it back), so the
    // actual CREATE_NO_WINDOW behavior is unverifiable off Windows and must be checked
    // on a Windows build. These tests only assert the helpers leave a command spawnable
    // (i.e. the spawn path can route through them without breaking).
    #[tokio::test]
    async fn tokio_helper_keeps_command_spawnable() {
        let prog = if cfg!(windows) { "cmd" } else { "true" };
        let mut cmd = tokio::process::Command::new(prog);
        if cfg!(windows) {
            cmd.args(["/C", "exit 0"]);
        }
        suppress_console_window(&mut cmd);
        let status = cmd.status().await.expect("spawn after suppress");
        assert!(status.success());
    }

    #[tokio::test]
    async fn detach_from_console_keeps_command_spawnable() {
        let prog = if cfg!(windows) { "cmd" } else { "true" };
        let mut cmd = tokio::process::Command::new(prog);
        if cfg!(windows) {
            cmd.args(["/C", "exit 0"]);
        }
        detach_from_console(&mut cmd);
        let status = cmd.status().await.expect("spawn after detach");
        assert!(status.success());
    }

    #[test]
    fn enriched_path_env_returns_valid_paths() {
        let env_path = enriched_path_env();
        assert!(env_path.is_some());
    }

    #[test]
    fn windows_apps_python_stub_is_alias_real_install_is_not() {
        use std::path::Path;
        assert!(is_windows_apps_alias(Path::new(
            r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\python3.exe"
        )));
        assert!(is_windows_apps_alias(Path::new(
            r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\python.exe"
        )));
        assert!(!is_windows_apps_alias(Path::new(
            r"F:\Python\Python312\python.exe"
        )));
        assert!(!is_windows_apps_alias(Path::new(
            r"C:\Program Files\Python312\python.exe"
        )));
        assert!(is_windows_apps_alias(Path::new(
            "/c/Users/me/AppData/Local/Microsoft/WindowsApps/python3"
        )));
    }

    #[test]
    #[cfg(windows)]
    fn detect_windows_python_skips_store_stub() {
        if let Some(py) = detect_windows_python() {
            assert!(
                !is_windows_apps_alias(&py),
                "must not pick the Store stub: {}",
                py.display()
            );
            assert!(
                py.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("python.exe")
                        || n.eq_ignore_ascii_case("python3.exe")),
                "unexpected interpreter name: {}",
                py.display()
            );
        }
    }

    #[test]
    fn rewrite_python3_heads_only_command_position() {
        use std::path::Path;
        let real = Path::new(r"F:/Python/Python312/python.exe");
        assert_eq!(
            rewrite_python3_heads("python3 --version", real),
            "F:/Python/Python312/python.exe --version"
        );
        assert_eq!(
            rewrite_python3_heads("python3 --version || python --version", real),
            "F:/Python/Python312/python.exe --version || python --version"
        );
        assert_eq!(
            rewrite_python3_heads("echo python3; python3 -c 'print(1)'", real),
            "echo python3; F:/Python/Python312/python.exe -c 'print(1)'"
        );
        assert_eq!(
            rewrite_python3_heads("python3-config --includes", real),
            "python3-config --includes"
        );
    }

    #[test]
    fn rewrite_rg_pipeline_to_grep_e() {
        assert_eq!(
            rewrite_tool_heads(
                r#"git diff -U3 a.rs | rg -n "truncated" || true"#,
                &["rg.exe", "rg"],
                "grep -E",
            ),
            r#"git diff -U3 a.rs | grep -E -n "truncated" || true"#,
        );
        assert_eq!(
            rewrite_tool_heads("rga foo", &["rg.exe", "rg"], "grep -E"),
            "rga foo",
        );
    }

    #[test]
    fn rewrite_unquoted_drive_and_unc_paths() {
        assert_eq!(
            rewrite_unquoted_windows_paths(r"rustfmt C:\foo\bar.rs"),
            "rustfmt C:/foo/bar.rs",
        );
        assert_eq!(
            rewrite_unquoted_windows_paths(r"cd E:\code\jeikcode && cargo test"),
            "cd E:/code/jeikcode && cargo test",
        );
        assert_eq!(
            rewrite_unquoted_windows_paths(r"ls \\server\share\dir"),
            "ls //server/share/dir",
        );
        assert_eq!(
            rewrite_unquoted_windows_paths(r"echo 'C:\foo\bar'"),
            r"echo 'C:\foo\bar'",
        );
        assert_eq!(
            rewrite_unquoted_windows_paths(r#"echo "C:\foo""#),
            r#"echo "C:\foo""#,
        );
        assert_eq!(
            rewrite_unquoted_windows_paths(r"git log origin\main"),
            r"git log origin\main",
        );
        assert_eq!(
            rewrite_unquoted_windows_paths("printf 'a\\n'"),
            "printf 'a\\n'",
        );
        assert_eq!(
            rewrite_unquoted_windows_paths("ls C:/already/forward"),
            "ls C:/already/forward",
        );
        // Escaped quotes inside double-quoted scripts must not toggle in_double
        assert_eq!(
            rewrite_unquoted_windows_paths(r#"node -e "const s = \"C:\\test\";""#),
            r#"node -e "const s = \"C:\\test\";""#,
        );
        // CRLF is normalized to LF
        assert_eq!(
            rewrite_unquoted_windows_paths("echo 1\r\necho 2"),
            "echo 1\necho 2",
        );
    }

    #[test]
    fn python_wrapper_publication_is_atomic_under_concurrency() {
        use std::sync::{Arc, Barrier};
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("python3");
        // Tất cả writer cùng interpreter/nội dung; file lớn phơi bày ghi dở.
        let contents = Arc::new(
            format!(
                "#!/bin/sh\n# {}\nexec '/same/python.exe' \"$@\"\n",
                "x".repeat(1 << 20)
            )
            .into_bytes(),
        );
        let barrier = Arc::new(Barrier::new(9));
        std::thread::scope(|scope| {
            let mut writers = Vec::new();
            for _ in 0..8 {
                let barrier = barrier.clone();
                let contents = contents.clone();
                let path = &path;
                writers.push(scope.spawn(move || {
                    barrier.wait();
                    publish_python_wrapper(path, &contents).unwrap();
                }));
            }
            barrier.wait();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            // Reader chỉ chấp nhận chưa công bố hoặc toàn bộ wrapper, không prefix.
            loop {
                match std::fs::read(&path) {
                    Ok(bytes) => assert_eq!(bytes, *contents),
                    Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
                }
                if writers.iter().all(|writer| writer.is_finished()) {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "publication exceeded deadline"
                );
                std::thread::yield_now();
            }
            for writer in writers {
                writer.join().unwrap();
            }
        });
        assert_eq!(std::fs::read(&path).unwrap(), *contents);
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        publish_python_wrapper(&path, &contents).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        assert_eq!(
            publish_python_wrapper(&path, b"wrong").unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        assert_eq!(std::fs::read(&path).unwrap(), *contents);
    }

    #[test]
    #[cfg(windows)]
    fn python3_shim_concurrent_same_interpreter() {
        let fixture = tempfile::tempdir().unwrap();
        let py = fixture.path().join("python.exe");
        let barrier = std::sync::Barrier::new(8);
        let directories = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        let dir = python3_shim_dir(&py).unwrap();
                        for name in ["python3", "python3.cmd"] {
                            assert!(std::fs::read_to_string(dir.join(name))
                                .unwrap()
                                .contains("python.exe"));
                        }
                        dir
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert!(directories.iter().all(|d| d == &directories[0]));
        std::fs::remove_dir_all(&directories[0]).unwrap();
    }

    #[test]
    #[cfg(windows)]
    fn python3_shim_preserves_native_python3_directory() {
        let dir = tempfile::tempdir().unwrap();
        let py = dir.path().join("python3.exe");
        std::fs::write(&py, b"deterministic fixture").unwrap();
        let shim_dir = python3_shim_dir(&py).unwrap();
        assert_eq!(shim_dir, dir.path());
        // Tiền tố công cụ khác không thay đổi danh tính shim cần kiểm tra.
        let prefix = dir.path().join("poetry");
        let path = std::env::join_paths([prefix.clone(), shim_dir.clone()]).unwrap();
        assert_eq!(std::env::split_paths(&path).next().unwrap(), prefix);
        assert!(std::env::split_paths(&path).any(|d| d == shim_dir));
        assert_eq!(
            std::fs::read(shim_dir.join("python3.exe")).unwrap(),
            b"deterministic fixture"
        );
    }

    #[cfg(windows)]
    async fn assert_python3_shell_contract(py: &std::path::Path, path: &std::ffi::OsStr) {
        let mut shells = vec![(std::path::PathBuf::from("cmd.exe"), "/C", false)];

        if let Some(bash) = [
            r"C:\Program Files\Git\bin\bash.exe",
            r"C:\Program Files\Git\usr\bin\bash.exe",
        ]
        .into_iter()
        .map(std::path::PathBuf::from)
        .find(|p| p.is_file())
        {
            shells.push((bash, "-c", true));
        }
        let fixture = tempfile::tempdir().unwrap();
        let script = fixture.path().join("argv.json.py");
        std::fs::write(
            &script,
            "import json,sys\nprint(json.dumps(sys.argv[1:]))\n",
        )
        .unwrap();
        let expected = [
            "with spaces",
            "bang!value",
            "percent%value",
            "amp&value",
            "pipe|value",
            "less<value",
            "more>value",
            "caret^value",
            "quote\"value",
        ];
        for (shell, flag, nested) in shells {
            // Fixture chỉ in JSON; không chứa lệnh shell phụ hay payload thực thi.
            let command = if nested {
                let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
                format!(
                    "sh -c {}",
                    quote(&format!(
                        "python3 {} {}",
                        quote(&script.to_string_lossy().replace('\\', "/")),
                        expected
                            .iter()
                            .map(|s| quote(s))
                            .collect::<Vec<_>>()
                            .join(" ")
                    ))
                )
            } else {
                format!(
                    "python3 \"{}\" {}",
                    script.display(),
                    expected
                        .iter()
                        .map(|s| format!("\"{}\"", s.replace('"', "\\\"")))
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            };
            let mut cmd = tokio::process::Command::new(&shell);
            if nested {
                cmd.arg(flag).arg(&command);
            } else {
                use std::os::windows::process::CommandExt;
                cmd.args(["/D", "/V:OFF", flag]);
                cmd.as_std_mut().raw_arg(&command);
            }
            cmd.env("PATH", path);
            suppress_console_window(&mut cmd);
            let out = tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output())
                .await
                .expect("Python fixture timed out")
                .unwrap();
            assert!(
                out.status.success(),
                "{}: {}",
                shell.display(),
                String::from_utf8_lossy(&out.stderr)
            );
            let argv: Vec<String> = serde_json::from_slice(&out.stdout).expect("Python argv JSON");
            assert_eq!(argv, expected, "{}", shell.display());
            // Lệnh lồng nhau không thể sửa bằng rewrite đầu lệnh.
            let command = r#"python3 -c "import sys,json,ssl; print(sys.executable); print(sys.argv[1]); print(sys.prefix); print(sys.base_prefix)" "argument with spaces""#;
            let command = if nested {
                format!("sh -c '{command}'")
            } else {
                command.to_string()
            };
            let mut cmd = tokio::process::Command::new(&shell);
            cmd.arg(flag);
            if shell == std::path::Path::new("cmd.exe") {
                use std::os::windows::process::CommandExt;
                cmd.as_std_mut().raw_arg(&command);
            } else {
                cmd.arg(&command);
            }
            cmd.env("PATH", path);
            suppress_console_window(&mut cmd);
            let out = tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output())
                .await
                .expect("Python fixture timed out")
                .expect("spawn shell");
            assert!(
                out.status.success(),
                "{} shim failed: {}",
                shell.display(),
                String::from_utf8_lossy(&out.stderr)
            );
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut lines = stdout.lines();
            let exe = std::path::PathBuf::from(lines.next().expect("sys.executable"));
            assert!(!is_windows_apps_alias(&exe));
            assert_eq!(exe.canonicalize().unwrap(), py.canonicalize().unwrap());
            assert_eq!(lines.next(), Some("argument with spaces"));
            let prefix = std::path::PathBuf::from(lines.next().expect("sys.prefix"));
            let base_prefix = std::path::PathBuf::from(lines.next().expect("sys.base_prefix"));
            let root = py.parent().unwrap().parent().unwrap();
            // Kiểm tra CPython thật đọc cấu hình venv, không chỉ executable đúng.
            if root.join("pyvenv.cfg").is_file() {
                assert_eq!(prefix.canonicalize().unwrap(), root.canonicalize().unwrap());
                assert_ne!(
                    prefix.canonicalize().unwrap(),
                    base_prefix.canonicalize().unwrap()
                );
            }

            let command = if nested {
                "sh -c 'python3 -c \"import sys; sys.exit(37)\"'"
            } else {
                "python3 -c \"import sys; sys.exit(37)\""
            };
            let mut cmd = tokio::process::Command::new(&shell);
            cmd.arg(flag);
            if shell == std::path::Path::new("cmd.exe") {
                use std::os::windows::process::CommandExt;
                cmd.as_std_mut().raw_arg(command);
            } else {
                cmd.arg(command);
            }
            cmd.env("PATH", path);
            suppress_console_window(&mut cmd);
            assert_eq!(
                tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output())
                    .await
                    .expect("Python fixture timed out")
                    .unwrap()
                    .status
                    .code(),
                Some(37)
            );
        }
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn python3_shim_runs_real_cpython() {
        let Some(py) = detect_windows_python() else {
            return;
        };
        let path = enriched_path_env().expect("PATH");
        let shim_dir = python3_shim_dir(&py).expect("shim dir");
        assert!(std::env::split_paths(&path).any(|d| d == shim_dir));
        assert_python3_shell_contract(&py, &path).await;
        let rewritten = rewrite_python3_heads("python3 --version", &py);
        assert!(!rewritten.starts_with("python3 "), "{rewritten}");
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn python3_shim_runs_venv_in_place() {
        let Some(py) = detect_windows_python() else {
            return;
        };
        let fixture = tempfile::tempdir().unwrap();
        let venv = fixture.path().join("venv with spaces and 'quote");
        let mut cmd = tokio::process::Command::new(&py);
        cmd.args(["-m", "venv", "--without-pip"]).arg(&venv);
        suppress_console_window(&mut cmd);
        let out = tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output())
            .await
            .expect("Python fixture timed out")
            .expect("create actual venv");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let venv_py = venv.join("Scripts").join("python.exe");
        assert!(venv.join("pyvenv.cfg").is_file());
        let shim_dir = python3_shim_dir(&venv_py).expect("venv shim dir");
        assert_ne!(shim_dir, python3_shim_dir(&py).unwrap());
        assert!(shim_dir.join("python3").is_file());
        assert!(shim_dir.join("python3.cmd").is_file());
        assert!(!shim_dir.join("python3.exe").exists());
        let base_path = enriched_path_env().unwrap();
        let path = std::env::join_paths(
            std::iter::once(shim_dir).chain(std::env::split_paths(&base_path)),
        )
        .unwrap();
        assert_python3_shell_contract(&venv_py, &path).await;
    }

    #[test]
    #[cfg(unix)]
    fn normalize_utf8_locale_env_replaces_c_locale() {
        let mut env = BTreeMap::from([
            ("LC_ALL".to_string(), "C".to_string()),
            ("LANG".to_string(), "C".to_string()),
        ]);

        normalize_utf8_locale_env(&mut env);

        assert!(env
            .values()
            .any(|value| value.to_ascii_lowercase().contains("utf")));
    }

    #[test]
    #[cfg(unix)]
    fn normalize_utf8_locale_env_preserves_existing_utf8_locale() {
        let mut env = BTreeMap::from([
            ("LC_ALL".to_string(), "zh_CN.UTF-8".to_string()),
            ("LANG".to_string(), "zh_CN.UTF-8".to_string()),
        ]);

        normalize_utf8_locale_env(&mut env);

        assert_eq!(env.get("LC_ALL").map(String::as_str), Some("zh_CN.UTF-8"));
    }

    #[test]
    #[cfg(unix)]
    fn capture_login_shell_env_preserves_pgrp_and_returns_path() {
        let initial_pgrp = unsafe { libc::getpgrp() };
        let initial_fg = unsafe {
            if libc::isatty(libc::STDIN_FILENO) != 0 {
                libc::tcgetpgrp(libc::STDIN_FILENO)
            } else {
                initial_pgrp
            }
        };

        let env_opt = capture_login_shell_env();
        assert!(env_opt.is_some(), "capture_login_shell_env must succeed");
        let env = env_opt.unwrap();
        assert!(
            env.contains_key("PATH"),
            "PATH must be captured from login shell"
        );

        // Verify that executing capture_login_shell_env did NOT steal the terminal foreground process group
        if unsafe { libc::isatty(libc::STDIN_FILENO) } != 0 {
            let after_fg = unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) };
            assert_eq!(
                initial_fg, after_fg,
                "capture_login_shell_env must not steal or alter foreground process group (TPGID)"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn run_login_env_probe_times_out_hanging_shell() {
        let started = std::time::Instant::now();
        let out = run_login_env_probe(
            "/bin/sh",
            &["-c", "sleep 30"],
            std::time::Duration::from_millis(200),
        );
        assert!(out.is_none());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "hanging login probe took too long: {:?}",
            started.elapsed()
        );
    }

    #[test]
    #[cfg(unix)]
    fn run_login_env_probe_does_not_hang_on_background_stdout_holder() {
        let started = std::time::Instant::now();
        let out = run_login_env_probe(
            "/bin/sh",
            &["-c", "echo FOO=bar; (sleep 30) &"],
            std::time::Duration::from_secs(2),
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "background stdout holder delayed probe exit: {:?}",
            started.elapsed()
        );
        if let Some(bytes) = out {
            assert!(String::from_utf8_lossy(&bytes).contains("FOO=bar"));
        }
    }

    #[test]
    fn test_heal_inline_script_single_quotes_cross_languages() {
        let q = r#"'\''"#;

        // 1. Python 单引号转义自愈
        let py_cmd = r#"python -c 'print(\'hello\')'"#;
        assert_eq!(
            heal_inline_script_single_quotes(py_cmd),
            Some(format!("python -c 'print({q}hello{q})'"))
        );

        // 2. Node.js / Vue 模板内联单引号自愈
        let node_cmd = r#"node -e 'const v = \'<div>{{ msg }}</div>\'; console.log(v);'"#;
        assert_eq!(
            heal_inline_script_single_quotes(node_cmd),
            Some(format!(
                "node -e 'const v = {q}<div>{{{{ msg }}}}</div>{q}; console.log(v);'"
            ))
        );

        // 3. C 语言 (tcc/gcc 内联) 字符单引号自愈
        let c_cmd = r#"tcc -run - <<< 'int main() { char c = \'a\'; return 0; }'"#;
        assert_eq!(
            heal_inline_script_single_quotes(c_cmd),
            Some(format!(
                "tcc -run - <<< 'int main() {{ char c = {q}a{q}; return 0; }}'"
            ))
        );

        // 4. Rust (rustc 内联) 字符字面量自愈
        let rust_cmd = r#"rustc - -o main <<< 'fn main() { let ch = \'x\'; }'"#;
        assert_eq!(
            heal_inline_script_single_quotes(rust_cmd),
            Some(format!(
                "rustc - -o main <<< 'fn main() {{ let ch = {q}x{q}; }}'"
            ))
        );

        // 5. C# (dotnet-script eval)
        let cs_cmd = r#"dotnet-script eval 'var s = \'test\';'"#;
        assert_eq!(
            heal_inline_script_single_quotes(cs_cmd),
            Some(format!("dotnet-script eval 'var s = {q}test{q};'"))
        );

        // 6. Go (go run)
        let go_cmd = r#"go run - <<< 'package main; func main() { ch := \'g\' }'"#;
        assert_eq!(
            heal_inline_script_single_quotes(go_cmd),
            Some(format!(
                "go run - <<< 'package main; func main() {{ ch := {q}g{q} }}'"
            ))
        );

        // 7. 已经包含正确 POSIX '\'' 的命令保持不变
        let valid_cmd = format!("python -c 'print({q}valid{q})'");
        assert_eq!(heal_inline_script_single_quotes(&valid_cmd), None);

        // 8. 非内联命令不触发
        let normal_cmd = r#"echo 'hello world'"#;
        assert_eq!(heal_inline_script_single_quotes(normal_cmd), None);
    }

    #[test]
    fn test_extract_inline_scripts_to_env() {
        // 1. Python 复杂三双引号脚本提取到环境变量
        let complex_py = r#"python -c "import json; s = \"\"\"triple-double\"\"\"; print(s)""#;
        let (cmd, envs) = extract_inline_scripts_to_env(complex_py);
        assert_eq!(cmd, r#"python -c "$JEIK_INLINE_SCRIPT""#);
        assert_eq!(envs.len(), 1);
        assert_eq!(envs[0].0, "JEIK_INLINE_SCRIPT");
        assert!(envs[0].1.contains(r#""""triple-double""""#));

        // 2. Node.js 多行复杂脚本提取
        let multiline_node = "node -e '\nconst a = 1;\nconst b = 2;\nconsole.log(a + b);\n'";
        let (cmd, envs) = extract_inline_scripts_to_env(multiline_node);
        assert_eq!(cmd, r#"node -e "$JEIK_INLINE_SCRIPT""#);
        assert_eq!(envs.len(), 1);
        assert!(envs[0].1.contains("const a = 1;"));

        // 3. 普通简单单行命令不提取（保持零开销）
        let simple_cmd = r#"python -c "print(123)""#;
        let (cmd, envs) = extract_inline_scripts_to_env(simple_cmd);
        assert_eq!(cmd, simple_cmd);
        assert!(envs.is_empty());
    }
}
