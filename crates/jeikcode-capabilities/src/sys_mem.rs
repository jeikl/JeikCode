//! Cross-platform effective host/container memory detection (memoized once per process).

use std::sync::OnceLock;

const CGROUP_UNLIMITED_SENTINEL: u64 = 1u64 << 50;
static EFFECTIVE_MEMORY_BYTES: OnceLock<Option<u64>> = OnceLock::new();

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn parse_meminfo_total_bytes(contents: &str) -> Option<u64> {
    for line in contents.lines() {
        let Some(rest) = line.strip_prefix("MemTotal:") else {
            continue;
        };
        let kb = rest.split_whitespace().next()?.parse::<u64>().ok()?;
        return (kb > 0).then(|| kb.saturating_mul(1024));
    }
    None
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn parse_cgroup_limit_bytes(contents: &str) -> Option<u64> {
    let trimmed = contents.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("max") {
        return None;
    }
    let val = trimmed.parse::<u64>().ok()?;
    (val > 0 && val < CGROUP_UNLIMITED_SENTINEL).then_some(val)
}

fn probe_effective_memory_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let mut limit = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|s| parse_meminfo_total_bytes(&s));
        for path in [
            "/sys/fs/cgroup/memory.max",
            "/sys/fs/cgroup/memory/memory.limit_in_bytes",
        ] {
            if let Some(cg) = std::fs::read_to_string(path)
                .ok()
                .and_then(|s| parse_cgroup_limit_bytes(&s))
            {
                limit = Some(limit.map_or(cg, |cur| cur.min(cg)));
            }
        }
        limit
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if pages > 0 && page_size > 0 {
            Some((pages as u64).saturating_mul(page_size as u64))
        } else {
            None
        }
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 && status.ullTotalPhys > 0 {
            Some(status.ullTotalPhys)
        } else {
            None
        }
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        None
    }
}

/// Return cached effective host/container memory in bytes, or `None` if unavailable.
pub(crate) fn detect_effective_memory_bytes() -> Option<u64> {
    *EFFECTIVE_MEMORY_BYTES.get_or_init(probe_effective_memory_bytes)
}
