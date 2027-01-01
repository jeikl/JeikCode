use std::path::Path;

fn task_name(account: &str) -> String {
    let encoded: String = account
        .encode_utf16()
        .map(|unit| format!("{unit:04X}"))
        .collect();
    format!("JeikCode Desktop {encoded}")
}

fn clean_exe_path(exe: &Path) -> String {
    let raw = exe.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
    }
}

fn xml_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// 生成 Windows Task Scheduler 1.2 XML（UTF-16 文本内容）：
/// 使用交互式最高权限（`InteractiveToken` + `HighestAvailable`），并显式关闭电池拦截与 72 小时超时上限，
/// 同时规避 `schtasks /TR` 的 261 字符长度限制与空格引号转义缺陷。
fn render_logon_task_xml(account: &str, exe: &Path) -> String {
    let escaped_account = xml_escape(account);
    let escaped_exe = xml_escape(&clean_exe_path(exe));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>JeikCode Desktop elevated logon autostart</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{escaped_account}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{escaped_account}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{escaped_exe}</Command>
      <Arguments>--minimized</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

trait AutostartOps {
    fn account(&self) -> Result<String, String>;
    fn is_elevated(&self) -> Result<bool, String>;
    fn task_exists(&self, name: &str) -> Result<bool, String>;
    fn create_elevated_task(&self, name: &str, account: &str, exe: &Path) -> Result<(), String>;
    fn delete_task(&self, name: &str) -> Result<(), String>;
    fn set_registry(&self, enabled: bool) -> Result<(), String>;
}

fn apply_with_ops(enabled: bool, exe: &Path, ops: &impl AutostartOps) -> Result<(), String> {
    let account = ops.account()?;
    let name = task_name(&account);
    let exists = ops.task_exists(&name)?;
    if !enabled {
        let delete_result = if exists {
            ops.delete_task(&name)
        } else {
            Ok(())
        };
        // 关闭自启动时即使高权限计划任务删除失败，也先清理 HKCU Run 旧项，避免残留重复启动。
        let registry_result = ops.set_registry(false);
        if let Err(err) = delete_result {
            if !ops.is_elevated().unwrap_or(false) {
                return Err(format!(
                    "Elevated autostart task requires running JeikCode as Administrator to disable: {err}"
                ));
            }
            return Err(err);
        }
        return registry_result;
    }
    if ops.is_elevated()? {
        ops.create_elevated_task(&name, &account, exe)?;
        ops.set_registry(false)
    } else if exists {
        // 普通权限启动时保留已配置的提权任务，避免覆盖用户的管理员启动方式，同时清理重复注册表项。
        ops.set_registry(false)
    } else {
        ops.set_registry(true)
    }
}

fn should_fallback_to_powershell(
    success: bool,
    code: Option<i32>,
    stderr_empty: bool,
    stdout_empty: bool,
) -> bool {
    !success && (matches!(code, None | Some(-1)) || (stderr_empty && stdout_empty))
}

#[cfg(windows)]
mod platform {
    use super::{
        apply_with_ops, render_logon_task_xml, should_fallback_to_powershell, AutostartOps,
    };
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ELEVATION: u32 = 20;
    const NAME_SAM_COMPATIBLE: u32 = 2;

    const PS_QUERY_TASK_SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
$t = Get-ScheduledTask -TaskName $env:JEIK_TASK_NAME -TaskPath '\\' -ErrorAction SilentlyContinue; \
if ($null -ne $t) { exit 0 } else { exit 3 }";
    const PS_CREATE_TASK_SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
$xml = [System.IO.File]::ReadAllText($env:JEIK_TASK_XML_PATH, [System.Text.Encoding]::Unicode); \
Register-ScheduledTask -TaskName $env:JEIK_TASK_NAME -TaskPath '\\' -Xml $xml -Force | Out-Null";
    const PS_DELETE_TASK_SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
Unregister-ScheduledTask -TaskName $env:JEIK_TASK_NAME -TaskPath '\\' -Confirm:$false";

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(
            process: *mut std::ffi::c_void,
            access: u32,
            token: *mut *mut std::ffi::c_void,
        ) -> i32;
        fn GetTokenInformation(
            token: *mut std::ffi::c_void,
            class: u32,
            info: *mut u32,
            size: u32,
            returned: *mut u32,
        ) -> i32;
    }
    #[link(name = "secur32")]
    extern "system" {
        fn GetUserNameExW(format: u32, name: *mut u16, size: *mut u32) -> u8;
    }

    struct TempXmlGuard(PathBuf);

    impl Drop for TempXmlGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn write_utf16le_temp_xml(xml: &str) -> Result<TempXmlGuard, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "jeikcode-autostart-{}-{nanos}.xml",
            std::process::id()
        ));
        let mut bytes = Vec::with_capacity(2 + xml.len() * 2);
        bytes.extend_from_slice(&[0xFF, 0xFE]);
        for unit in xml.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(&path, bytes).map_err(|e| format!("failed to write task XML: {e}"))?;
        Ok(TempXmlGuard(path))
    }

    fn output_detail(output: &Output) -> String {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if stderr.is_empty() {
            stdout
        } else {
            stderr
        }
    }

    fn needs_powershell_fallback(output: &Output) -> bool {
        let stderr_empty = String::from_utf8_lossy(&output.stderr).trim().is_empty();
        let stdout_empty = String::from_utf8_lossy(&output.stdout).trim().is_empty();
        should_fallback_to_powershell(
            output.status.success(),
            output.status.code(),
            stderr_empty,
            stdout_empty,
        )
    }

    fn schtasks(args: &[&str]) -> Result<Output, String> {
        Command::new("schtasks.exe")
            .args(args)
            .stdin(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("schtasks failed: {e}"))
    }

    fn run_powershell(script: &str, envs: &[(&str, &str)]) -> Result<Output, String> {
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
        for (key, value) in envs {
            cmd.env(key, value);
        }
        cmd.output()
            .map_err(|e| format!("powershell ScheduledTasks failed: {e}"))
    }

    fn checked_with_label(label: &str, output: Output) -> Result<(), String> {
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "{label} failed ({}): {}",
                output.status,
                output_detail(&output)
            ))
        }
    }

    struct WindowsAutostartOps<F>(F);

    impl<F: Fn(bool) -> Result<(), String>> AutostartOps for WindowsAutostartOps<F> {
        fn account(&self) -> Result<String, String> {
            let mut size = 0;
            unsafe { GetUserNameExW(NAME_SAM_COMPATIBLE, std::ptr::null_mut(), &mut size) };
            if size == 0 {
                return Err(format!(
                    "GetUserNameExW failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let mut name = vec![0u16; size as usize];
            if unsafe { GetUserNameExW(NAME_SAM_COMPATIBLE, name.as_mut_ptr(), &mut size) } == 0 {
                return Err(format!(
                    "GetUserNameExW failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let len = name.iter().position(|&ch| ch == 0).unwrap_or(size as usize);
            Ok(String::from_utf16_lossy(&name[..len]))
        }

        fn is_elevated(&self) -> Result<bool, String> {
            let mut token = std::ptr::null_mut();
            if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
                return Err(format!(
                    "OpenProcessToken failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let mut value = 0u32;
            let mut returned = 0;
            let result = unsafe {
                GetTokenInformation(token, TOKEN_ELEVATION, &mut value, 4, &mut returned)
            };
            let error = std::io::Error::last_os_error();
            unsafe { CloseHandle(token) };
            if result == 0 {
                return Err(format!("GetTokenInformation failed: {error}"));
            }
            Ok(value != 0)
        }

        fn task_exists(&self, name: &str) -> Result<bool, String> {
            match schtasks(&["/Query", "/TN", name]) {
                Ok(output) if output.status.success() => Ok(true),
                Ok(output) if !needs_powershell_fallback(&output) => Ok(false),
                Ok(_) | Err(_) => {
                    // 部分 Windows 构建（如 26H1 Build 28000）上 schtasks.exe 会静默返回 -1，
                    // 回退到 ScheduledTasks PowerShell 模块直接经 COM/RPC 查询。
                    let output = run_powershell(PS_QUERY_TASK_SCRIPT, &[("JEIK_TASK_NAME", name)])?;
                    match output.status.code() {
                        Some(0) => Ok(true),
                        Some(3) => Ok(false),
                        _ => Err(format!(
                            "Get-ScheduledTask failed ({}): {}",
                            output.status,
                            output_detail(&output)
                        )),
                    }
                }
            }
        }

        fn create_elevated_task(
            &self,
            name: &str,
            account: &str,
            exe: &Path,
        ) -> Result<(), String> {
            let xml = render_logon_task_xml(account, exe);
            let temp_xml = write_utf16le_temp_xml(&xml)?;
            let xml_arg = temp_xml.0.to_string_lossy().into_owned();
            match schtasks(&["/Create", "/TN", name, "/XML", &xml_arg, "/F"]) {
                Ok(output) if output.status.success() => Ok(()),
                Ok(output) if !needs_powershell_fallback(&output) => {
                    checked_with_label("schtasks", output)
                }
                Ok(_) | Err(_) => {
                    let output = run_powershell(
                        PS_CREATE_TASK_SCRIPT,
                        &[("JEIK_TASK_NAME", name), ("JEIK_TASK_XML_PATH", &xml_arg)],
                    )?;
                    checked_with_label("Register-ScheduledTask", output)
                }
            }
        }

        fn delete_task(&self, name: &str) -> Result<(), String> {
            match schtasks(&["/Delete", "/TN", name, "/F"]) {
                Ok(output) if output.status.success() => Ok(()),
                Ok(output) if !needs_powershell_fallback(&output) => {
                    checked_with_label("schtasks", output)
                }
                Ok(_) | Err(_) => {
                    let output =
                        run_powershell(PS_DELETE_TASK_SCRIPT, &[("JEIK_TASK_NAME", name)])?;
                    checked_with_label("Unregister-ScheduledTask", output)
                }
            }
        }

        fn set_registry(&self, enabled: bool) -> Result<(), String> {
            (self.0)(enabled)
        }
    }

    pub(super) fn apply(
        enabled: bool,
        exe: &Path,
        registry: impl Fn(bool) -> Result<(), String>,
    ) -> Result<(), String> {
        apply_with_ops(enabled, exe, &WindowsAutostartOps(registry))
    }
}

#[cfg(windows)]
pub(super) fn apply(
    enabled: bool,
    exe: &Path,
    registry: impl Fn(bool) -> Result<(), String>,
) -> Result<(), String> {
    platform::apply(enabled, exe, registry)
}

#[cfg(test)]
mod tests {
    use super::{
        apply_with_ops, clean_exe_path, render_logon_task_xml, should_fallback_to_powershell,
        task_name, AutostartOps,
    };
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    struct FakeOps {
        account_name: String,
        elevated: bool,
        task_present: RefCell<bool>,
        task_exe: RefCell<Option<PathBuf>>,
        delete_fails_when_unelevated: bool,
        registry_calls: RefCell<Vec<bool>>,
    }

    impl FakeOps {
        fn new(elevated: bool, task_present: bool) -> Self {
            Self {
                account_name: "PC\\用户".to_string(),
                elevated,
                task_present: RefCell::new(task_present),
                task_exe: RefCell::new(None),
                delete_fails_when_unelevated: true,
                registry_calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl AutostartOps for FakeOps {
        fn account(&self) -> Result<String, String> {
            Ok(self.account_name.clone())
        }

        fn is_elevated(&self) -> Result<bool, String> {
            Ok(self.elevated)
        }

        fn task_exists(&self, _name: &str) -> Result<bool, String> {
            Ok(*self.task_present.borrow())
        }

        fn create_elevated_task(
            &self,
            _name: &str,
            _account: &str,
            exe: &Path,
        ) -> Result<(), String> {
            *self.task_present.borrow_mut() = true;
            *self.task_exe.borrow_mut() = Some(exe.to_path_buf());
            Ok(())
        }

        fn delete_task(&self, _name: &str) -> Result<(), String> {
            if !self.elevated && self.delete_fails_when_unelevated {
                return Err("ERROR: Access is denied.".to_string());
            }
            *self.task_present.borrow_mut() = false;
            *self.task_exe.borrow_mut() = None;
            Ok(())
        }

        fn set_registry(&self, enabled: bool) -> Result<(), String> {
            self.registry_calls.borrow_mut().push(enabled);
            Ok(())
        }
    }

    #[test]
    fn task_names_are_distinct_for_accounts_and_unicode() {
        assert_ne!(task_name("DOMAIN\\alice"), task_name("PC\\alice"));
        assert_ne!(task_name("PC\\用户"), task_name("PC\\user"));
        assert!(task_name("PC\\用户")
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' '));
    }

    #[test]
    fn render_logon_task_xml_escapes_paths_and_sets_battery_and_timeout_policies() {
        let exe = Path::new(r"\\?\D:\Program Files\JeikCode & 工具\jeikcode-desktop.exe");
        let xml = render_logon_task_xml("PC\\A&B<User>", exe);
        assert_eq!(
            clean_exe_path(exe),
            r"D:\Program Files\JeikCode & 工具\jeikcode-desktop.exe"
        );
        assert!(xml.contains("<UserId>PC\\A&amp;B&lt;User&gt;</UserId>"));
        assert!(xml.contains(
            "<Command>D:\\Program Files\\JeikCode &amp; 工具\\jeikcode-desktop.exe</Command>"
        ));
        assert!(xml.contains("<Arguments>--minimized</Arguments>"));
        assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
    }

    #[test]
    fn elevated_enable_migrates_path_and_clears_legacy_registry() {
        let ops = FakeOps::new(true, true);
        let new_exe = Path::new(r"C:\Program Files\JeikCode v2\jeikcode-desktop.exe");
        apply_with_ops(true, new_exe, &ops).unwrap();
        assert!(*ops.task_present.borrow());
        assert_eq!(ops.task_exe.borrow().as_deref(), Some(new_exe));
        assert_eq!(*ops.registry_calls.borrow(), vec![false]);
    }

    #[test]
    fn standard_enable_preserves_existing_elevated_task_and_enables_registry_when_absent() {
        let with_task = FakeOps::new(false, true);
        let exe = Path::new(r"C:\App\jeikcode-desktop.exe");
        apply_with_ops(true, exe, &with_task).unwrap();
        assert!(*with_task.task_present.borrow());
        assert_eq!(*with_task.registry_calls.borrow(), vec![false]);

        let without_task = FakeOps::new(false, false);
        apply_with_ops(true, exe, &without_task).unwrap();
        assert!(!*without_task.task_present.borrow());
        assert_eq!(*without_task.registry_calls.borrow(), vec![true]);
    }

    #[test]
    fn disable_deletes_task_or_reports_admin_requirement_while_clearing_registry() {
        let elevated_ops = FakeOps::new(true, true);
        let exe = Path::new(r"C:\App\jeikcode-desktop.exe");
        apply_with_ops(false, exe, &elevated_ops).unwrap();
        assert!(!*elevated_ops.task_present.borrow());
        assert_eq!(*elevated_ops.registry_calls.borrow(), vec![false]);

        let unelevated_ops = FakeOps::new(false, true);
        let err = apply_with_ops(false, exe, &unelevated_ops).unwrap_err();
        assert!(err.contains("Administrator"));
        assert!(*unelevated_ops.task_present.borrow());
        // 注册表旧项仍应被清理，不能因为计划任务删除失败而跳过。
        assert_eq!(*unelevated_ops.registry_calls.borrow(), vec![false]);
    }

    #[test]
    fn powershell_fallback_triggers_on_silent_or_minus_one_schtasks_failure() {
        assert!(!should_fallback_to_powershell(true, Some(0), true, true));
        assert!(!should_fallback_to_powershell(false, Some(1), false, true));
        assert!(should_fallback_to_powershell(false, Some(-1), false, true));
        assert!(should_fallback_to_powershell(false, Some(1), true, true));
        assert!(should_fallback_to_powershell(false, None, false, true));
    }
}
