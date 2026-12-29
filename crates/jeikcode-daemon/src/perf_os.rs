//! Opt-in OS-level memory, virtual address space, thread inventory, and allocator probes.
//!
//! Only invoked when `JEIKCODE_PERF_TRACE=1` (zero allocations, zero syscalls, and zero
//! background work when unset).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::OnceLock;

type AllocatorStatsProbe = fn() -> serde_json::Value;
type AllocatorCollectHook = fn(bool);
type AllocatorCommitProbe = fn() -> u64;
type AllocProfileProbe = fn() -> serde_json::Value;

static ALLOCATOR_PROBE: OnceLock<AllocatorStatsProbe> = OnceLock::new();
static ALLOCATOR_COLLECT: OnceLock<AllocatorCollectHook> = OnceLock::new();
static ALLOCATOR_COMMIT_PROBE: OnceLock<AllocatorCommitProbe> = OnceLock::new();
static ALLOC_PROFILE_PROBE: OnceLock<AllocProfileProbe> = OnceLock::new();

static PREV_RSS_BYTES: AtomicU64 = AtomicU64::new(0);
static PREV_PRIVATE_COMMIT_BYTES: AtomicU64 = AtomicU64::new(0);
static PREV_IMAGE_COMMIT_BYTES: AtomicU64 = AtomicU64::new(0);
static PREV_MAPPED_COMMIT_BYTES: AtomicU64 = AtomicU64::new(0);
static PREV_THREAD_COUNT: AtomicI64 = AtomicI64::new(0);
static PREV_DISPLAY_CACHE_BYTES: AtomicU64 = AtomicU64::new(0);
static PREV_CODEINTEL_BYTES: AtomicU64 = AtomicU64::new(0);

/// Register an optional allocator-stats callback from the host binary (e.g. Windows `mimalloc`).
pub fn register_allocator_stats_probe(probe: AllocatorStatsProbe) {
    let _ = ALLOCATOR_PROBE.set(probe);
}

/// Read the registered allocator stats callback, if any.
pub fn allocator_stats_json() -> Option<serde_json::Value> {
    ALLOCATOR_PROBE.get().map(|f| f())
}

/// Register an optional allocator collection hook (e.g. Windows `mi_collect`).
pub fn register_allocator_collect_hook(hook: AllocatorCollectHook) {
    let _ = ALLOCATOR_COLLECT.set(hook);
}

/// True when the host binary registered an allocator collection hook.
pub fn has_allocator_collect_hook() -> bool {
    ALLOCATOR_COLLECT.get().is_some()
}

/// Ask the host allocator to gently reclaim freed pages (`force=false` avoids aggressive churn).
pub fn collect_allocator(force: bool) {
    if let Some(hook) = ALLOCATOR_COLLECT.get() {
        hook(force);
    }
}

/// Best-effort OS heap trim/compaction invoked strictly after major idle evictions
/// (e.g. `ci_tier2_evict`). No-op on musl (which has no `malloc_trim`; use the
/// opt-in `JEIKCODE_ALLOCATOR=mimalloc` collect hook there instead).
#[cfg(target_os = "windows")]
pub fn compact_process_heap() {
    use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact};
    unsafe {
        let heap = GetProcessHeap();
        if !heap.is_null() {
            let _ = HeapCompact(heap, 0);
        }
    }
}

#[cfg(target_os = "macos")]
pub fn compact_process_heap() {
    extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut core::ffi::c_void, goal: usize) -> usize;
    }
    unsafe {
        let _ = malloc_zone_pressure_relief(core::ptr::null_mut(), 0);
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn compact_process_heap() {
    extern "C" {
        fn malloc_trim(pad: usize) -> core::ffi::c_int;
    }
    unsafe {
        let _ = malloc_trim(0);
    }
}

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    all(target_os = "linux", target_env = "gnu")
)))]
pub fn compact_process_heap() {}

/// Opt-in Windows Win32 heap walk gated strictly on `JEIKCODE_HEAP_WALK=1`
/// (zero syscalls and zero overhead when unset).
pub fn heap_walk_json() -> Option<serde_json::Value> {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if !*ENABLED.get_or_init(|| std::env::var("JEIKCODE_HEAP_WALK").as_deref() == Ok("1")) {
        return None;
    }
    heap_walk_impl()
}

#[cfg(target_os = "windows")]
fn heap_walk_impl() -> Option<serde_json::Value> {
    use std::mem::zeroed;
    use windows_sys::Win32::System::Memory::{
        GetProcessHeaps, HeapLock, HeapUnlock, HeapWalk, PROCESS_HEAP_ENTRY,
    };
    // Win32 `minwinbase.h` flags omitted by `windows-sys` 0.61.
    const PROCESS_HEAP_REGION: u16 = 0x0001;
    const PROCESS_HEAP_UNCOMMITTED_RANGE: u16 = 0x0002;
    const PROCESS_HEAP_ENTRY_BUSY: u16 = 0x0004;

    const MAX_ENTRIES_PER_HEAP: usize = 2_000_000;
    let count = unsafe { GetProcessHeaps(0, std::ptr::null_mut()) };
    if count == 0 {
        return Some(
            serde_json::json!({ "heaps": [], "total_busy_bytes": 0, "total_free_committed_bytes": 0 }),
        );
    }
    let mut handles = vec![std::ptr::null_mut(); count as usize];
    let actual = unsafe { GetProcessHeaps(count, handles.as_mut_ptr()) } as usize;
    handles.truncate(actual.min(handles.len()));

    let mut total_busy_bytes = 0u64;
    let mut total_free_committed_bytes = 0u64;
    let mut total_uncommitted_bytes = 0u64;
    let mut heaps_json = Vec::with_capacity(handles.len());

    for (idx, heap) in handles.into_iter().enumerate() {
        if heap.is_null() {
            continue;
        }
        let locked = unsafe { HeapLock(heap) } != 0;
        if !locked {
            heaps_json.push(serde_json::json!({ "index": idx, "lock_failed": true }));
            continue;
        }
        let mut entry: PROCESS_HEAP_ENTRY = unsafe { zeroed() };
        let mut busy_bytes = 0u64;
        let mut busy_blocks = 0u64;
        let mut free_committed_bytes = 0u64;
        let mut free_blocks = 0u64;
        let mut uncommitted_bytes = 0u64;
        let mut truncated = false;
        let mut steps = 0usize;
        while unsafe { HeapWalk(heap, &mut entry) } != 0 {
            steps += 1;
            if steps > MAX_ENTRIES_PER_HEAP {
                truncated = true;
                break;
            }
            let size = entry.cbData as u64;
            if (entry.wFlags & PROCESS_HEAP_ENTRY_BUSY) != 0 {
                busy_bytes = busy_bytes.saturating_add(size);
                busy_blocks += 1;
            } else if (entry.wFlags & PROCESS_HEAP_UNCOMMITTED_RANGE) != 0 {
                uncommitted_bytes = uncommitted_bytes.saturating_add(size);
            } else if (entry.wFlags & PROCESS_HEAP_REGION) == 0 {
                free_committed_bytes = free_committed_bytes.saturating_add(size);
                free_blocks += 1;
            }
        }
        unsafe {
            let _ = HeapUnlock(heap);
        }
        total_busy_bytes = total_busy_bytes.saturating_add(busy_bytes);
        total_free_committed_bytes =
            total_free_committed_bytes.saturating_add(free_committed_bytes);
        total_uncommitted_bytes = total_uncommitted_bytes.saturating_add(uncommitted_bytes);
        heaps_json.push(serde_json::json!({
            "index": idx,
            "busy_bytes": busy_bytes,
            "busy_blocks": busy_blocks,
            "free_committed_bytes": free_committed_bytes,
            "free_blocks": free_blocks,
            "uncommitted_bytes": uncommitted_bytes,
            "truncated": truncated,
        }));
    }

    Some(serde_json::json!({
        "heap_count": heaps_json.len(),
        "total_busy_bytes": total_busy_bytes,
        "total_free_committed_bytes": total_free_committed_bytes,
        "total_uncommitted_bytes": total_uncommitted_bytes,
        "heaps": heaps_json,
    }))
}

#[cfg(not(target_os = "windows"))]
fn heap_walk_impl() -> Option<serde_json::Value> {
    None
}

/// Register a lightweight probe returning allocator current committed bytes.
pub fn register_allocator_commit_probe(probe: AllocatorCommitProbe) {
    let _ = ALLOCATOR_COMMIT_PROBE.set(probe);
}

/// Register the global allocation histogram + live call-stack profiler snapshot probe.
pub fn register_alloc_profile_probe(probe: AllocProfileProbe) {
    let _ = ALLOC_PROFILE_PROBE.set(probe);
}

/// Read the registered live allocation profile snapshot, if any.
pub fn alloc_profile_json() -> Option<serde_json::Value> {
    ALLOC_PROFILE_PROBE.get().map(|f| f())
}

/// Lightweight `(working_set_bytes, commit_bytes)` sample for phase memory marks.
#[cfg(target_os = "windows")]
pub fn phase_mem_sample() -> (u64, u64) {
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let (ws_bytes, priv_bytes) = unsafe {
        let mut pmc: PROCESS_MEMORY_COUNTERS_EX = zeroed();
        pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            pmc.cb,
        );
        if ok != 0 {
            (pmc.WorkingSetSize as u64, pmc.PrivateUsage as u64)
        } else {
            (0, 0)
        }
    };
    let commit_bytes = ALLOCATOR_COMMIT_PROBE
        .get()
        .map(|f| f())
        .unwrap_or(priv_bytes);
    (ws_bytes, commit_bytes)
}

/// Lightweight `(rss_bytes, commit_bytes)` sample for phase memory marks on Linux.
#[cfg(target_os = "linux")]
pub fn phase_mem_sample() -> (u64, u64) {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return (0, 0);
    };
    let mut rss = 0u64;
    let mut data = 0u64;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
                .saturating_mul(1024);
        } else if let Some(rest) = line.strip_prefix("VmData:") {
            data = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
                .saturating_mul(1024);
        }
    }
    let commit = ALLOCATOR_COMMIT_PROBE.get().map(|f| f()).unwrap_or(data);
    (rss, commit)
}

/// Fallback phase memory sample for platforms without a lightweight kernel counter.
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn phase_mem_sample() -> (u64, u64) {
    (0, ALLOCATOR_COMMIT_PROBE.get().map(|f| f()).unwrap_or(0))
}

/// Sampling interval configured via `JEIKCODE_PERF_INTERVAL_S` (clamped `5..=300`, default `30`).
pub fn perf_trace_interval_secs() -> u64 {
    std::env::var("JEIKCODE_PERF_INTERVAL_S")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|s| s.clamp(5, 300))
        .unwrap_or(30)
}

/// Compute per-subsystem deltas since the previous snapshot so spikes stand out immediately.
pub fn compute_memory_deltas(
    rss_bytes: u64,
    private_commit_bytes: u64,
    image_commit_bytes: u64,
    mapped_commit_bytes: u64,
    thread_count: u64,
    display_cache_bytes: u64,
    codeintel_bytes: u64,
) -> serde_json::Value {
    let prev_rss = PREV_RSS_BYTES.swap(rss_bytes, Ordering::Relaxed);
    let prev_priv = PREV_PRIVATE_COMMIT_BYTES.swap(private_commit_bytes, Ordering::Relaxed);
    let prev_img = PREV_IMAGE_COMMIT_BYTES.swap(image_commit_bytes, Ordering::Relaxed);
    let prev_map = PREV_MAPPED_COMMIT_BYTES.swap(mapped_commit_bytes, Ordering::Relaxed);
    let prev_threads = PREV_THREAD_COUNT.swap(thread_count as i64, Ordering::Relaxed);
    let prev_disp = PREV_DISPLAY_CACHE_BYTES.swap(display_cache_bytes, Ordering::Relaxed);
    let prev_ci = PREV_CODEINTEL_BYTES.swap(codeintel_bytes, Ordering::Relaxed);

    serde_json::json!({
        "rss_delta_bytes": rss_bytes as i64 - prev_rss as i64,
        "private_commit_delta_bytes": private_commit_bytes as i64 - prev_priv as i64,
        "image_commit_delta_bytes": image_commit_bytes as i64 - prev_img as i64,
        "mapped_commit_delta_bytes": mapped_commit_bytes as i64 - prev_map as i64,
        "thread_delta": thread_count as i64 - prev_threads,
        "display_cache_delta_bytes": display_cache_bytes as i64 - prev_disp as i64,
        "codeintel_delta_bytes": codeintel_bytes as i64 - prev_ci as i64,
    })
}

/// Sum estimated live bytes reported by `jeikcode_capabilities::codeintel::memory_stats_json()`.
pub fn estimate_codeintel_live_bytes(ci: &serde_json::Value) -> u64 {
    if let Some(pool_total) = ci
        .pointer("/pool/total_approx_bytes")
        .and_then(|v| v.as_u64())
    {
        let explore = ci
            .pointer("/explore_caches/query_cache_bytes")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        return pool_total.saturating_add(explore);
    }
    let Some(idx) = ci.get("index") else {
        return 0;
    };
    let units = idx
        .pointer("/units_breakdown/total_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let g_struct = idx
        .pointer("/graph/approx_struct_and_edge_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let g_nodes = idx
        .pointer("/graph/node_breakdown/total_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let dirindex = idx
        .pointer("/dirindex/approx_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let idf = idx
        .pointer("/idf_stats/approx_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let concepts = idx
        .get("concept_vectors_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let cand = idx
        .pointer("/candidate_index/approx_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let explore = ci
        .pointer("/explore_caches/query_cache_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    units + g_struct + g_nodes + dirindex + idf + concepts + cand + explore
}

fn normalize_thread_group(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "<unnamed>".to_string();
    }
    // Collapse numeric shard/worker suffixes (`jeikcode-shard-05` -> `jeikcode-shard-*`).
    if let Some((prefix, suffix)) = trimmed.rsplit_once('-') {
        if !prefix.is_empty() && !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
            return format!("{prefix}-*");
        }
    }
    trimmed.chars().take(40).collect()
}

#[cfg(target_os = "windows")]
pub fn os_memory_and_threads_json() -> serde_json::Value {
    use std::collections::HashMap;
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::Memory::{
        VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE,
        MEM_RESERVE,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetProcessHandleCount, GetThreadDescription,
        OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
    };

    let proc_handle = unsafe { GetCurrentProcess() };
    let pid = unsafe { GetCurrentProcessId() };

    let (ws_bytes, peak_ws_bytes, private_usage_bytes, page_faults) = unsafe {
        let mut pmc: PROCESS_MEMORY_COUNTERS_EX = zeroed();
        pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = GetProcessMemoryInfo(
            proc_handle,
            (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            pmc.cb,
        );
        if ok != 0 {
            (
                pmc.WorkingSetSize as u64,
                pmc.PeakWorkingSetSize as u64,
                pmc.PrivateUsage as u64,
                pmc.PageFaultCount as u64,
            )
        } else {
            (0, 0, 0, 0)
        }
    };

    let mut handle_count: u32 = 0;
    unsafe {
        let _ = GetProcessHandleCount(proc_handle, &mut handle_count);
    }

    // Walk process address space via VirtualQuery (< 1 ms typically) to separate
    // MEM_PRIVATE / MEM_IMAGE / MEM_MAPPED committed bytes and spot large allocations.
    let mut private_commit_bytes: u64 = 0;
    let mut image_commit_bytes: u64 = 0;
    let mut mapped_commit_bytes: u64 = 0;
    let mut reserved_bytes: u64 = 0;
    let mut private_allocs: HashMap<usize, u64> = HashMap::new();
    let mut regions_scanned: usize = 0;
    const MAX_REGIONS: usize = 65_536;

    let mut addr: usize = 0;
    while regions_scanned < MAX_REGIONS {
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { zeroed() };
        let ret = unsafe {
            VirtualQuery(
                addr as *const core::ffi::c_void,
                &mut mbi,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if ret == 0 {
            break;
        }
        regions_scanned += 1;
        let size = mbi.RegionSize as u64;
        match mbi.State {
            MEM_COMMIT => match mbi.Type {
                MEM_PRIVATE => {
                    private_commit_bytes = private_commit_bytes.saturating_add(size);
                    let alloc_base = mbi.AllocationBase as usize;
                    let entry = private_allocs.entry(alloc_base).or_insert(0);
                    *entry = entry.saturating_add(size);
                }
                MEM_IMAGE => {
                    image_commit_bytes = image_commit_bytes.saturating_add(size);
                }
                MEM_MAPPED => {
                    mapped_commit_bytes = mapped_commit_bytes.saturating_add(size);
                }
                _ => {}
            },
            MEM_RESERVE => {
                reserved_bytes = reserved_bytes.saturating_add(size);
            }
            _ => {}
        }
        let Some(next) = (mbi.BaseAddress as usize).checked_add(mbi.RegionSize) else {
            break;
        };
        if next <= addr {
            break;
        }
        addr = next;
    }

    let mut b_lt_64k: u64 = 0;
    let mut b_64k_1m: u64 = 0;
    let mut b_1m_4m: u64 = 0;
    let mut b_4m_32m: u64 = 0;
    let mut b_ge_32m: u64 = 0;
    let mut alloc_sizes: Vec<u64> = Vec::with_capacity(private_allocs.len());
    for bytes in private_allocs.into_values() {
        alloc_sizes.push(bytes);
        if bytes < 64 * 1024 {
            b_lt_64k = b_lt_64k.saturating_add(bytes);
        } else if bytes < 1024 * 1024 {
            b_64k_1m = b_64k_1m.saturating_add(bytes);
        } else if bytes < 4 * 1024 * 1024 {
            b_1m_4m = b_1m_4m.saturating_add(bytes);
        } else if bytes < 32 * 1024 * 1024 {
            b_4m_32m = b_4m_32m.saturating_add(bytes);
        } else {
            b_ge_32m = b_ge_32m.saturating_add(bytes);
        }
    }
    alloc_sizes.sort_unstable_by(|a, b| b.cmp(a));
    alloc_sizes.truncate(10);

    // Group active threads by Win32 thread description.
    let mut thread_count: u64 = 0;
    let mut threads_by_name: BTreeMap<String, usize> = BTreeMap::new();
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snap != INVALID_HANDLE_VALUE {
        let mut te: THREADENTRY32 = unsafe { zeroed() };
        te.dwSize = size_of::<THREADENTRY32>() as u32;
        if unsafe { Thread32First(snap, &mut te) } != 0 {
            loop {
                if te.th32OwnerProcessID == pid {
                    thread_count += 1;
                    let mut group = "<unnamed>".to_string();
                    let th =
                        unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, te.th32ThreadID) };
                    if !th.is_null() {
                        let mut desc: *mut u16 = std::ptr::null_mut();
                        let hr = unsafe { GetThreadDescription(th, &mut desc) };
                        if hr >= 0 && !desc.is_null() {
                            let mut len = 0usize;
                            while len < 256 && unsafe { *desc.add(len) } != 0 {
                                len += 1;
                            }
                            let slice = unsafe { std::slice::from_raw_parts(desc, len) };
                            let name = String::from_utf16_lossy(slice);
                            group = normalize_thread_group(&name);
                            unsafe {
                                let _ = LocalFree(desc.cast());
                            }
                        }
                        unsafe {
                            let _ = CloseHandle(th);
                        }
                    }
                    *threads_by_name.entry(group).or_insert(0) += 1;
                }
                if unsafe { Thread32Next(snap, &mut te) } == 0 {
                    break;
                }
            }
        }
        unsafe {
            let _ = CloseHandle(snap);
        }
    }

    serde_json::json!({
        "platform": "windows",
        "working_set_bytes": ws_bytes,
        "peak_working_set_bytes": peak_ws_bytes,
        "private_usage_bytes": private_usage_bytes,
        "page_faults": page_faults,
        "handle_count": handle_count,
        "private_commit_bytes": private_commit_bytes,
        "image_commit_bytes": image_commit_bytes,
        "mapped_commit_bytes": mapped_commit_bytes,
        "reserved_bytes": reserved_bytes,
        "regions_scanned": regions_scanned,
        "private_buckets": {
            "lt_64k_bytes": b_lt_64k,
            "64k_1m_bytes": b_64k_1m,
            "1m_4m_bytes": b_1m_4m,
            "4m_32m_bytes": b_4m_32m,
            "ge_32m_bytes": b_ge_32m,
        },
        "top_private_allocs_bytes": alloc_sizes,
        "thread_count": thread_count,
        "threads_by_name": threads_by_name,
    })
}

#[cfg(target_os = "linux")]
pub fn os_memory_and_threads_json() -> serde_json::Value {
    let parse_kb_map = |path: &str| -> BTreeMap<String, u64> {
        let mut map = BTreeMap::new();
        let Ok(content) = std::fs::read_to_string(path) else {
            return map;
        };
        for line in content.lines() {
            let Some((k, rest)) = line.split_once(':') else {
                continue;
            };
            if let Some(num) = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
            {
                map.insert(k.trim().to_string(), num);
            }
        }
        map
    };

    let smaps = parse_kb_map("/proc/self/smaps_rollup");
    let status = parse_kb_map("/proc/self/status");
    let kb_to_bytes = |map: &BTreeMap<String, u64>, key: &str| -> u64 {
        map.get(key).copied().unwrap_or(0).saturating_mul(1024)
    };

    let mut threads_by_name: BTreeMap<String, usize> = BTreeMap::new();
    let mut thread_count: u64 = 0;
    if let Ok(rd) = std::fs::read_dir("/proc/self/task") {
        for entry in rd.flatten() {
            thread_count += 1;
            let name = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
            *threads_by_name
                .entry(normalize_thread_group(&name))
                .or_insert(0) += 1;
        }
    }

    let private_commit =
        kb_to_bytes(&smaps, "Private_Dirty").saturating_add(kb_to_bytes(&smaps, "Private_Clean"));

    serde_json::json!({
        "platform": "linux",
        "rss_bytes": kb_to_bytes(&smaps, "Rss"),
        "pss_bytes": kb_to_bytes(&smaps, "Pss"),
        "anonymous_bytes": kb_to_bytes(&smaps, "Anonymous"),
        "private_commit_bytes": private_commit,
        "private_dirty_bytes": kb_to_bytes(&smaps, "Private_Dirty"),
        "private_clean_bytes": kb_to_bytes(&smaps, "Private_Clean"),
        "shared_dirty_bytes": kb_to_bytes(&smaps, "Shared_Dirty"),
        "shared_clean_bytes": kb_to_bytes(&smaps, "Shared_Clean"),
        "anon_huge_pages_bytes": kb_to_bytes(&smaps, "AnonHugePages"),
        "swap_pss_bytes": kb_to_bytes(&smaps, "SwapPss"),
        "vm_data_bytes": kb_to_bytes(&status, "VmData"),
        "vm_stk_bytes": kb_to_bytes(&status, "VmStk"),
        "image_commit_bytes": kb_to_bytes(&status, "VmExe").saturating_add(kb_to_bytes(&status, "VmLib")),
        "mapped_commit_bytes": 0,
        "thread_count": thread_count,
        "threads_by_name": threads_by_name,
    })
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn os_memory_and_threads_json() -> serde_json::Value {
    serde_json::json!({
        "platform": std::env::consts::OS,
        "supported": false,
        "thread_count": 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_thread_group_collapses_numeric_suffixes() {
        assert_eq!(
            normalize_thread_group("jeikcode-shard-05"),
            "jeikcode-shard-*"
        );
        assert_eq!(
            normalize_thread_group("tokio-runtime-worker"),
            "tokio-runtime-worker"
        );
        assert_eq!(normalize_thread_group(""), "<unnamed>");
    }

    #[test]
    fn os_probe_returns_platform_payload() {
        let val = os_memory_and_threads_json();
        assert!(val.get("platform").and_then(|v| v.as_str()).is_some());
    }
}
