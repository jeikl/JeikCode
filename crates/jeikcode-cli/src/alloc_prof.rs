//! Opt-in global allocation size-histogram and optional call-stack profiler.
//!
//! Also hosts the zero-alloc allocator backend selector (Windows and Linux musl):
//! defaults to OS `std::alloc::System` (`HeapAlloc` on Windows to avoid `mimalloc`
//! v2 segment-retention bloat; musl `mallocng` on Linux musl until A/B tested),
//! with `JEIKCODE_ALLOCATOR=mimalloc` as an opt-in escape hatch locked from the
//! very first allocation in the process.
//!
//! Strictly inert when `JEIKCODE_PERF_TRACE=1` is unset: every `alloc`/`dealloc`
//! executes only a relaxed atomic load before forwarding straight to the chosen
//! backend. When `JEIKCODE_PERF_TRACE=1` is set, exact 10-bucket live byte/count
//! histograms are always tracked, while heavy `std::backtrace::Backtrace` capture
//! is opt-in via `JEIKCODE_ALLOC_STACKS=1` so routine perf tracing stays fast.

use std::alloc::{GlobalAlloc, Layout};
use std::backtrace::Backtrace;
use std::cell::Cell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

#[cfg(any(target_os = "windows", all(target_os = "linux", target_env = "musl")))]
static ALLOC_BACKEND: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0); // 0=uninit, 1=mimalloc, 2=system

#[cfg(any(target_os = "windows", all(target_os = "linux", target_env = "musl")))]
#[inline]
fn parse_is_mimalloc_ascii(raw: &[u8]) -> bool {
    let mut ascii = [0u8; 32];
    let mut len = 0usize;
    for &b in raw {
        if b == b' ' || b == b'\t' {
            continue;
        }
        if b > 127 || len >= ascii.len() {
            return false;
        }
        ascii[len] = b.to_ascii_lowercase();
        len += 1;
    }
    matches!(&ascii[..len], b"mimalloc" | b"mi")
}

#[cfg(target_os = "windows")]
#[inline]
fn read_env_is_mimalloc() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetEnvironmentVariableW(lp_name: *const u16, lp_buffer: *mut u16, n_size: u32) -> u32;
    }
    // "JEIKCODE_ALLOCATOR\0" in UTF-16LE — zero heap allocations.
    const NAME: [u16; 19] = [
        b'J' as u16,
        b'E' as u16,
        b'I' as u16,
        b'K' as u16,
        b'C' as u16,
        b'O' as u16,
        b'D' as u16,
        b'E' as u16,
        b'_' as u16,
        b'A' as u16,
        b'L' as u16,
        b'L' as u16,
        b'O' as u16,
        b'C' as u16,
        b'A' as u16,
        b'T' as u16,
        b'O' as u16,
        b'R' as u16,
        0,
    ];
    let mut buf = [0u16; 32];
    let n = unsafe { GetEnvironmentVariableW(NAME.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) }
        as usize;
    if n == 0 || n >= buf.len() {
        return false;
    }
    let mut ascii = [0u8; 32];
    for i in 0..n {
        if buf[i] > 127 {
            return false;
        }
        ascii[i] = buf[i] as u8;
    }
    parse_is_mimalloc_ascii(&ascii[..n])
}

#[cfg(all(target_os = "linux", target_env = "musl"))]
#[inline]
fn read_env_is_mimalloc() -> bool {
    // musl `getenv` scans `environ` directly without heap allocations.
    let ptr = unsafe { libc::getenv(c"JEIKCODE_ALLOCATOR".as_ptr()) };
    if ptr.is_null() {
        return false;
    }
    let bytes = unsafe { core::ffi::CStr::from_ptr(ptr).to_bytes() };
    parse_is_mimalloc_ascii(bytes)
}

#[cfg(any(target_os = "windows", all(target_os = "linux", target_env = "musl")))]
#[inline]
fn resolve_allocator_backend() -> u8 {
    let cached = ALLOC_BACKEND.load(Ordering::Relaxed);
    if cached != 0 {
        return cached;
    }
    let chosen = if read_env_is_mimalloc() { 1u8 } else { 2u8 };
    // First writer wins permanently so every allocation and free stays paired.
    match ALLOC_BACKEND.compare_exchange(0, chosen, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => chosen,
        Err(existing) => existing,
    }
}

#[cfg(any(target_os = "windows", all(target_os = "linux", target_env = "musl")))]
#[inline]
pub fn is_system_allocator() -> bool {
    resolve_allocator_backend() == 2
}

#[cfg(not(any(target_os = "windows", all(target_os = "linux", target_env = "musl"))))]
#[inline]
#[allow(dead_code)]
pub fn is_system_allocator() -> bool {
    true
}

pub fn active_allocator_name() -> &'static str {
    #[cfg(any(target_os = "windows", all(target_os = "linux", target_env = "musl")))]
    {
        if is_system_allocator() {
            "system"
        } else {
            "mimalloc"
        }
    }
    #[cfg(not(any(target_os = "windows", all(target_os = "linux", target_env = "musl"))))]
    {
        "system"
    }
}

#[inline]
unsafe fn backend_alloc(layout: Layout) -> *mut u8 {
    #[cfg(any(target_os = "windows", all(target_os = "linux", target_env = "musl")))]
    {
        if is_system_allocator() {
            std::alloc::System.alloc(layout)
        } else {
            mimalloc::MiMalloc.alloc(layout)
        }
    }
    #[cfg(not(any(target_os = "windows", all(target_os = "linux", target_env = "musl"))))]
    {
        std::alloc::System.alloc(layout)
    }
}

#[inline]
unsafe fn backend_dealloc(ptr: *mut u8, layout: Layout) {
    #[cfg(any(target_os = "windows", all(target_os = "linux", target_env = "musl")))]
    {
        if is_system_allocator() {
            std::alloc::System.dealloc(ptr, layout);
        } else {
            mimalloc::MiMalloc.dealloc(ptr, layout);
        }
    }
    #[cfg(not(any(target_os = "windows", all(target_os = "linux", target_env = "musl"))))]
    {
        std::alloc::System.dealloc(ptr, layout);
    }
}

#[inline]
unsafe fn backend_realloc(ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
    #[cfg(any(target_os = "windows", all(target_os = "linux", target_env = "musl")))]
    {
        if is_system_allocator() {
            std::alloc::System.realloc(ptr, layout, new_size)
        } else {
            mimalloc::MiMalloc.realloc(ptr, layout, new_size)
        }
    }
    #[cfg(not(any(target_os = "windows", all(target_os = "linux", target_env = "musl"))))]
    {
        std::alloc::System.realloc(ptr, layout, new_size)
    }
}

const NUM_BUCKETS: usize = 10;
const BUCKET_LABELS: [&str; NUM_BUCKETS] = [
    "<64B", "64-256B", "256-1K", "1K-4K", "4K-16K", "16K-64K", "64K-256K", "256K-1M", "1M-8M",
    ">=8M",
];

const SAMPLE_SMALL_MIN: usize = 512;
const SAMPLE_SMALL_MASK: u64 = 63; // 1 in 64
const MAX_STACK_ENTRIES: usize = 4096;
const MAX_LIVE_PTRS: usize = 250_000;

static ENABLED: AtomicBool = AtomicBool::new(false);
static STACKS_ENABLED: AtomicBool = AtomicBool::new(false);
static STACK_MIN_BYTES: AtomicUsize = AtomicUsize::new(64 * 1024);

static LIVE_BYTES: AtomicI64 = AtomicI64::new(0);
static LIVE_COUNT: AtomicI64 = AtomicI64::new(0);
static PEAK_LIVE_BYTES: AtomicI64 = AtomicI64::new(0);
static TOTAL_ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
static TOTAL_DEALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
static SAMPLE_SEQ: AtomicU64 = AtomicU64::new(0);
static DROPPED_PTR_TRACK: AtomicU64 = AtomicU64::new(0);

static BUCKET_BYTES: [AtomicI64; NUM_BUCKETS] = [
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
];
static BUCKET_COUNT: [AtomicI64; NUM_BUCKETS] = [
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
];

thread_local! {
    static IN_PROF: Cell<bool> = const { Cell::new(false) };
}

struct PtrInfo {
    weighted_size: u64,
    weight: u64,
    stack_id: u64,
}

struct StackStat {
    frames: Vec<String>,
    live_bytes: i64,
    live_count: i64,
    peak_bytes: i64,
    total_alloc_bytes: u64,
    alloc_count: u64,
    sample_weight: u64,
}

struct ProfState {
    ptrs: HashMap<usize, PtrInfo>,
    stacks: HashMap<u64, StackStat>,
    overflow_stack_id: u64,
}

impl ProfState {
    fn new() -> Self {
        Self {
            ptrs: HashMap::with_capacity(4096),
            stacks: HashMap::with_capacity(1024),
            overflow_stack_id: 0,
        }
    }
}

fn state() -> &'static Mutex<ProfState> {
    static STATE: OnceLock<Mutex<ProfState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(ProfState::new()))
}

#[inline]
fn bucket_index(size: usize) -> usize {
    if size < 64 {
        0
    } else if size < 256 {
        1
    } else if size < 1024 {
        2
    } else if size < 4 * 1024 {
        3
    } else if size < 16 * 1024 {
        4
    } else if size < 64 * 1024 {
        5
    } else if size < 256 * 1024 {
        6
    } else if size < 1024 * 1024 {
        7
    } else if size < 8 * 1024 * 1024 {
        8
    } else {
        9
    }
}

#[inline]
fn record_live_add(size: usize) {
    let s = size as i64;
    let cur = LIVE_BYTES.fetch_add(s, Ordering::Relaxed) + s;
    LIVE_COUNT.fetch_add(1, Ordering::Relaxed);
    TOTAL_ALLOC_BYTES.fetch_add(size as u64, Ordering::Relaxed);
    let mut peak = PEAK_LIVE_BYTES.load(Ordering::Relaxed);
    while cur > peak {
        match PEAK_LIVE_BYTES.compare_exchange_weak(peak, cur, Ordering::Relaxed, Ordering::Relaxed)
        {
            Ok(_) => break,
            Err(next) => peak = next,
        }
    }
    let idx = bucket_index(size);
    BUCKET_BYTES[idx].fetch_add(s, Ordering::Relaxed);
    BUCKET_COUNT[idx].fetch_add(1, Ordering::Relaxed);
}

#[inline]
fn record_live_sub(size: usize) {
    let s = size as i64;
    LIVE_BYTES.fetch_sub(s, Ordering::Relaxed);
    LIVE_COUNT.fetch_sub(1, Ordering::Relaxed);
    TOTAL_DEALLOC_BYTES.fetch_add(size as u64, Ordering::Relaxed);
    let idx = bucket_index(size);
    BUCKET_BYTES[idx].fetch_sub(s, Ordering::Relaxed);
    BUCKET_COUNT[idx].fetch_sub(1, Ordering::Relaxed);
}

fn capture_trimmed_frames() -> (u64, Vec<String>) {
    let bt = Backtrace::force_capture();
    let text = bt.to_string();
    let mut frames: Vec<String> = Vec::with_capacity(12);
    let mut pending_fn: Option<String> = None;

    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(loc) = trimmed.strip_prefix("at ") {
            if let Some(func) = pending_fn.take() {
                if !is_noise_frame(&func) {
                    frames.push(format!("{func} @ {}", shorten_loc(loc)));
                    if frames.len() >= 12 {
                        break;
                    }
                }
            }
            continue;
        }
        if let Some(prev) = pending_fn.take() {
            if !is_noise_frame(&prev) {
                frames.push(prev);
                if frames.len() >= 12 {
                    break;
                }
            }
        }
        if let Some((_, rest)) = trimmed.split_once(':') {
            let name = rest.trim();
            if !name.is_empty() {
                pending_fn = Some(name.chars().take(120).collect());
            }
        }
    }
    if frames.len() < 12 {
        if let Some(prev) = pending_fn.take() {
            if !is_noise_frame(&prev) {
                frames.push(prev);
            }
        }
    }
    if frames.is_empty() {
        frames.push("<unresolved>".to_string());
    }

    let mut hasher = DefaultHasher::new();
    for f in &frames {
        f.hash(&mut hasher);
    }
    (hasher.finish(), frames)
}

fn shorten_loc(loc: &str) -> String {
    let norm = loc.replace('\\', "/");
    if let Some(idx) = norm.rfind("/crates/") {
        norm[idx + 1..].to_string()
    } else if let Some(idx) = norm.rfind("/src/") {
        norm[idx + 1..].to_string()
    } else {
        norm.chars().take(80).collect()
    }
}

fn is_noise_frame(name: &str) -> bool {
    name.contains("alloc_prof::")
        || name.contains("TrackingAllocator")
        || name.contains("std::backtrace::")
        || name.contains("__rust_alloc")
        || name.contains("__rg_alloc")
        || name.contains("alloc::alloc::")
        || name.contains("alloc::raw_vec::")
}

#[inline]
fn sample_weight_for(size: usize) -> u64 {
    if !STACKS_ENABLED.load(Ordering::Relaxed) {
        return 0;
    }
    let min_stack = STACK_MIN_BYTES.load(Ordering::Relaxed);
    if size >= min_stack {
        1
    } else if size >= SAMPLE_SMALL_MIN {
        let seq = SAMPLE_SEQ.fetch_add(1, Ordering::Relaxed);
        if (seq & SAMPLE_SMALL_MASK) == 0 {
            SAMPLE_SMALL_MASK + 1
        } else {
            0
        }
    } else {
        0
    }
}

fn track_alloc(ptr: usize, size: usize, weight: u64) {
    let (mut stack_id, frames) = capture_trimmed_frames();
    let weighted_size = (size as u64).saturating_mul(weight);
    let Ok(mut guard) = state().try_lock() else {
        DROPPED_PTR_TRACK.fetch_add(1, Ordering::Relaxed);
        return;
    };
    if guard.ptrs.len() >= MAX_LIVE_PTRS {
        DROPPED_PTR_TRACK.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if !guard.stacks.contains_key(&stack_id) && guard.stacks.len() >= MAX_STACK_ENTRIES {
        if guard.overflow_stack_id == 0 {
            let overflow_id = 0xdead_beef_cafe_babe;
            guard.overflow_stack_id = overflow_id;
            guard.stacks.insert(
                overflow_id,
                StackStat {
                    frames: vec!["<overflow_stacks>".to_string()],
                    live_bytes: 0,
                    live_count: 0,
                    peak_bytes: 0,
                    total_alloc_bytes: 0,
                    alloc_count: 0,
                    sample_weight: 1,
                },
            );
        }
        stack_id = guard.overflow_stack_id;
    }
    let stat = guard.stacks.entry(stack_id).or_insert_with(|| StackStat {
        frames,
        live_bytes: 0,
        live_count: 0,
        peak_bytes: 0,
        total_alloc_bytes: 0,
        alloc_count: 0,
        sample_weight: weight,
    });
    stat.live_bytes = stat.live_bytes.saturating_add(weighted_size as i64);
    stat.live_count = stat.live_count.saturating_add(weight as i64);
    if stat.live_bytes > stat.peak_bytes {
        stat.peak_bytes = stat.live_bytes;
    }
    stat.total_alloc_bytes = stat.total_alloc_bytes.saturating_add(weighted_size);
    stat.alloc_count = stat.alloc_count.saturating_add(weight);
    guard.ptrs.insert(
        ptr,
        PtrInfo {
            weighted_size,
            weight,
            stack_id,
        },
    );
}

fn track_dealloc(ptr: usize) {
    let Ok(mut guard) = state().try_lock() else {
        return;
    };
    let Some(info) = guard.ptrs.remove(&ptr) else {
        return;
    };
    if let Some(stat) = guard.stacks.get_mut(&info.stack_id) {
        stat.live_bytes = stat.live_bytes.saturating_sub(info.weighted_size as i64);
        stat.live_count = stat.live_count.saturating_sub(info.weight as i64);
        if stat.live_bytes < 0 {
            stat.live_bytes = 0;
        }
        if stat.live_count < 0 {
            stat.live_count = 0;
        }
    }
}

pub struct TrackingAllocator;

unsafe impl GlobalAlloc for TrackingAllocator {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = backend_alloc(layout);
        if ptr.is_null() || !ENABLED.load(Ordering::Relaxed) {
            return ptr;
        }
        let entered = IN_PROF.try_with(|c| {
            if c.get() {
                false
            } else {
                c.set(true);
                true
            }
        });
        if matches!(entered, Ok(true)) {
            let size = layout.size();
            record_live_add(size);
            let weight = sample_weight_for(size);
            if weight > 0 {
                track_alloc(ptr as usize, size, weight);
            }
            let _ = IN_PROF.try_with(|c| c.set(false));
        }
        ptr
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if ENABLED.load(Ordering::Relaxed) {
            let entered = IN_PROF.try_with(|c| {
                if c.get() {
                    false
                } else {
                    c.set(true);
                    true
                }
            });
            if matches!(entered, Ok(true)) {
                let size = layout.size();
                record_live_sub(size);
                if size >= SAMPLE_SMALL_MIN {
                    track_dealloc(ptr as usize);
                }
                let _ = IN_PROF.try_with(|c| c.set(false));
            }
        }
        backend_dealloc(ptr, layout);
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_ptr = backend_realloc(ptr, layout, new_size);
        if new_ptr.is_null() || !ENABLED.load(Ordering::Relaxed) {
            return new_ptr;
        }
        let entered = IN_PROF.try_with(|c| {
            if c.get() {
                false
            } else {
                c.set(true);
                true
            }
        });
        if matches!(entered, Ok(true)) {
            let old_size = layout.size();
            record_live_sub(old_size);
            record_live_add(new_size);
            if old_size >= SAMPLE_SMALL_MIN {
                track_dealloc(ptr as usize);
            }
            let weight = sample_weight_for(new_size);
            if weight > 0 {
                track_alloc(new_ptr as usize, new_size, weight);
            }
            let _ = IN_PROF.try_with(|c| c.set(false));
        }
        new_ptr
    }
}

/// Enable live allocation histogram and call-stack tracking when `JEIKCODE_PERF_TRACE=1`.
pub fn init_from_env() {
    let enabled = matches!(
        std::env::var("JEIKCODE_PERF_TRACE")
            .ok()
            .as_deref()
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref(),
        Some("1") | Some("true") | Some("on")
    );
    if !enabled {
        return;
    }
    let stacks_enabled = matches!(
        std::env::var("JEIKCODE_ALLOC_STACKS")
            .ok()
            .as_deref()
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref(),
        Some("1") | Some("true") | Some("on")
    );
    STACKS_ENABLED.store(stacks_enabled, Ordering::Relaxed);
    if let Ok(raw) = std::env::var("JEIKCODE_ALLOC_STACK_MIN_BYTES") {
        if let Ok(val) = raw.trim().parse::<usize>() {
            STACK_MIN_BYTES.store(val.clamp(512, 1024 * 1024), Ordering::Relaxed);
        }
    }
    // Pre-initialize the state mutex before flipping ENABLED so no race can occur.
    let _ = state();
    ENABLED.store(true, Ordering::Release);
}

/// Non-blocking JSON snapshot of exact size buckets and top live/churn call stacks.
pub fn snapshot_json() -> serde_json::Value {
    if !ENABLED.load(Ordering::Relaxed) {
        return serde_json::json!({
            "enabled": false,
            "allocator_backend": active_allocator_name(),
        });
    }
    let _reentry = IN_PROF.try_with(|c| c.set(true));
    let mut buckets = serde_json::Map::new();
    for i in 0..NUM_BUCKETS {
        buckets.insert(
            BUCKET_LABELS[i].to_string(),
            serde_json::json!({
                "bytes": BUCKET_BYTES[i].load(Ordering::Relaxed).max(0),
                "count": BUCKET_COUNT[i].load(Ordering::Relaxed).max(0),
            }),
        );
    }

    let (tracked_ptrs, tracked_stacks, tracked_live_bytes, top_live, top_churn) =
        if let Ok(guard) = state().try_lock() {
            let mut live_sum: i64 = 0;
            let mut live_vec: Vec<&StackStat> = guard.stacks.values().collect();
            for s in &live_vec {
                live_sum = live_sum.saturating_add(s.live_bytes.max(0));
            }
            live_vec.sort_by(|a, b| b.live_bytes.cmp(&a.live_bytes));
            let top_live: Vec<serde_json::Value> = live_vec
                .iter()
                .take(30)
                .filter(|s| s.live_bytes > 0)
                .map(|s| {
                    serde_json::json!({
                        "live_bytes": s.live_bytes,
                        "live_count": s.live_count,
                        "peak_bytes": s.peak_bytes,
                        "alloc_count": s.alloc_count,
                        "weight": s.sample_weight,
                        "frames": s.frames,
                    })
                })
                .collect();

            let mut churn_vec: Vec<&StackStat> = guard.stacks.values().collect();
            churn_vec.sort_by(|a, b| b.total_alloc_bytes.cmp(&a.total_alloc_bytes));
            let top_churn: Vec<serde_json::Value> = churn_vec
                .iter()
                .take(15)
                .map(|s| {
                    serde_json::json!({
                        "total_alloc_bytes": s.total_alloc_bytes,
                        "live_bytes": s.live_bytes,
                        "alloc_count": s.alloc_count,
                        "weight": s.sample_weight,
                        "frames": s.frames,
                    })
                })
                .collect();

            (
                guard.ptrs.len(),
                guard.stacks.len(),
                live_sum,
                top_live,
                top_churn,
            )
        } else {
            (0, 0, 0, Vec::new(), Vec::new())
        };

    let out = serde_json::json!({
        "enabled": true,
        "allocator_backend": active_allocator_name(),
        "stacks_enabled": STACKS_ENABLED.load(Ordering::Relaxed),
        "stack_min_bytes": STACK_MIN_BYTES.load(Ordering::Relaxed),
        "live_bytes": LIVE_BYTES.load(Ordering::Relaxed).max(0),
        "live_count": LIVE_COUNT.load(Ordering::Relaxed).max(0),
        "peak_live_bytes": PEAK_LIVE_BYTES.load(Ordering::Relaxed).max(0),
        "total_alloc_bytes": TOTAL_ALLOC_BYTES.load(Ordering::Relaxed),
        "total_dealloc_bytes": TOTAL_DEALLOC_BYTES.load(Ordering::Relaxed),
        "tracked_ptrs": tracked_ptrs,
        "tracked_stacks": tracked_stacks,
        "tracked_live_bytes": tracked_live_bytes,
        "dropped_ptr_tracks": DROPPED_PTR_TRACK.load(Ordering::Relaxed),
        "by_size_bucket": buckets,
        "top_live_stacks": top_live,
        "top_churn_stacks": top_churn,
    });
    let _ = IN_PROF.try_with(|c| c.set(false));
    out
}
