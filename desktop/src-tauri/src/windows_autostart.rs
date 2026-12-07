use std::path::Path;

fn task_name(account: &str) -> String {
    let encoded: String = account
        .encode_utf16()
        .map(|unit| format!("{unit:04X}"))
        .collect();
    format!("JeikCode Desktop {encoded}")
}

#[cfg(windows)]
mod platform {
    use super::task_name;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, Output};

    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ELEVATION: u32 = 20;
    const NAME_SAM_COMPATIBLE: u32 = 2;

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

    fn account() -> Result<String, String> {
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
        Ok(String::from_utf16_lossy(&name[..size as usize]))
    }

    fn elevated() -> Result<bool, String> {
        let mut token = std::ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(format!(
                "OpenProcessToken failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut value = 0u32;
        let mut returned = 0;
        let result =
            unsafe { GetTokenInformation(token, TOKEN_ELEVATION, &mut value, 4, &mut returned) };
        let error = std::io::Error::last_os_error();
        unsafe { CloseHandle(token) };
        if result == 0 {
            return Err(format!("GetTokenInformation failed: {error}"));
        }
        Ok(value != 0)
    }

    fn schtasks(args: &[&str]) -> Result<Output, String> {
        Command::new("schtasks.exe")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("schtasks failed: {e}"))
    }

    fn checked(output: Output) -> Result<(), String> {
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "schtasks failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            ))
        }
    }

    pub(super) fn apply(
        enabled: bool,
        exe: &Path,
        registry: impl Fn(bool) -> Result<(), String>,
    ) -> Result<(), String> {
        let account = account()?;
        let name = task_name(&account);
        let exists = schtasks(&["/Query", "/TN", &name])?.status.success();
        if !enabled {
            if exists {
                checked(schtasks(&["/Delete", "/TN", &name, "/F"])?)?;
            }
            return registry(false);
        }
        if elevated()? {
            let command = super::super::windows_autostart_command_line(exe);
            checked(schtasks(&[
                "/Create", "/TN", &name, "/SC", "ONLOGON", "/RU", &account, "/IT", "/RL",
                "HIGHEST", "/TR", &command, "/F",
            ])?)?;
            registry(false)
        } else if exists {
            // 普通权限启动时保留已配置的提权任务，避免覆盖用户的管理员启动方式
            registry(false)
        } else {
            registry(true)
        }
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
    use super::task_name;

    #[test]
    fn task_names_are_distinct_for_accounts_and_unicode() {
        assert_ne!(task_name("DOMAIN\\alice"), task_name("PC\\alice"));
        assert_ne!(task_name("PC\\用户"), task_name("PC\\user"));
        assert!(task_name("PC\\用户")
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' '));
    }
}
