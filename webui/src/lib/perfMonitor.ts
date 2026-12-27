/**
 * Opt-in frontend memory, DOM, cache, long-task, stream, and fetch telemetry.
 *
 * Strictly inert (zero timers, zero observers, zero fetch wrappers) unless activated by:
 * - Backend `HealthInfo.perf_trace_enabled === true` (i.e. `JEIKCODE_PERF_TRACE=1`), OR
 * - `localStorage.getItem('jeikcode_perf_trace') === '1'`, OR
 * - URL query `?perf=1`.
 *
 * Privacy/security invariant: query strings, tokens, headers, and request/response bodies
 * are NEVER recorded or transmitted.
 */

export interface PerfRouteStat {
  calls: number;
  errors: number;
  bytes: number;
  total_ms: number;
  max_ms: number;
  max_bytes: number;
}

export interface PerfSlowRequest {
  label: string;
  status: number;
  bytes: number;
  elapsed_ms: number;
  at_ms: number;
}

export interface PerfStreamStat {
  frames: number;
  bytes: number;
}

export interface PerfLongTaskEvent {
  duration_ms: number;
  at_ms: number;
}

export interface PerfSnapshot {
  ts_ms: number;
  uptime_ms: number;
  reason: string;
  route: string;
  memory: {
    used_js_heap_bytes: number | null;
    total_js_heap_bytes: number | null;
    js_heap_limit_bytes: number | null;
  };
  dom: {
    total_nodes: number;
    chat_nodes: number;
    svg_nodes: number;
    img_nodes: number;
    active_animations: number;
  };
  caches: Record<string, Record<string, unknown>>;
  fetch: {
    total_calls: number;
    total_errors: number;
    top_routes: Array<{ label: string } & PerfRouteStat>;
    recent_slow: PerfSlowRequest[];
  };
  resources: {
    count: number;
    transfer_bytes: number;
    decoded_bytes: number;
    max_duration_ms: number;
  };
  streams: Record<string, PerfStreamStat>;
  long_tasks: {
    count: number;
    total_ms: number;
    max_ms: number;
    recent: PerfLongTaskEvent[];
  };
  errors: {
    count: number;
    resize_observer_loops: number;
    recent: string[];
  };
}

type CacheStatsGetter = () => Record<string, unknown>;

const STORAGE_FLAG_KEY = 'jeikcode_perf_trace';
const FLUSH_INTERVAL_MS = 15_000;
const MAX_HISTORY = 40;
const MAX_ROUTE_KEYS = 96;
const MAX_SLOW_REQUESTS = 32;
const MAX_LONG_TASKS = 16;
const SLOW_FETCH_MS = 100;
const LARGE_FETCH_BYTES = 256 * 1024;
const MAX_ERRORS = 10;

let active = false;
let backendSinkEnabled = false;
let backendSinkFailed = false;
let startedAt = 0;
let flushTimer: ReturnType<typeof setInterval> | null = null;
let originalFetch: typeof window.fetch | null = null;
let resourceObserver: PerformanceObserver | null = null;
let longTaskObserver: PerformanceObserver | null = null;

const cacheGetters = new Map<string, CacheStatsGetter>();
const historyRing: PerfSnapshot[] = [];
const fetchRoutes = new Map<string, PerfRouteStat>();
const recentSlowRequests: PerfSlowRequest[] = [];
const streamStats = new Map<string, PerfStreamStat>();
const recentLongTasks: PerfLongTaskEvent[] = [];
const recentErrors: string[] = [];

let totalFetchCalls = 0;
let totalFetchErrors = 0;
let resourceCount = 0;
let resourceTransferBytes = 0;
let resourceDecodedBytes = 0;
let resourceMaxDurationMs = 0;
let longTaskCount = 0;
let longTaskTotalMs = 0;
let longTaskMaxMs = 0;
let errorCount = 0;
let resizeObserverLoops = 0;
let pagehideHandler: (() => void) | null = null;
let errorHandler: ((ev: ErrorEvent) => void) | null = null;
let rejectionHandler: ((ev: PromiseRejectionEvent) => void) | null = null;

/** Sanitize URL path: drop origin/query/hash and collapse IDs/hashes to `:id`. */
export function normalizePerfRouteLabel(rawUrl: string): string {
  let pathname = rawUrl;
  try {
    const base = typeof location !== 'undefined' ? location.origin : 'http://localhost';
    pathname = new URL(rawUrl, base).pathname;
  } catch {
    pathname = rawUrl.split('?')[0].split('#')[0];
  }
  const parts: string[] = [];
  for (const seg of pathname.split('/')) {
    if (!seg) continue;
    const isDigits = /^[0-9]+$/.test(seg);
    const isId =
      seg.length >= 8 && /^[0-9a-fA-F_-]+$/.test(seg) && /[0-9]/.test(seg);
    parts.push(isDigits || isId ? ':id' : seg);
    if (parts.length >= 6) break;
  }
  return parts.length === 0 ? '/' : `/${parts.join('/')}`;
}

function round2(n: number): number {
  return Math.round(n * 100) / 100;
}

/** Register a read-only cache occupancy callback (zero cost when monitor is inactive). */
export function registerPerfCacheStats(name: string, getter: CacheStatsGetter): () => void {
  cacheGetters.set(name, getter);
  return () => {
    if (cacheGetters.get(name) === getter) {
      cacheGetters.delete(name);
    }
  };
}

/** Hot-path stream frame counter (single branch when inactive). */
export function recordPerfStreamFrame(channel: string, bytes: number): void {
  if (!active) return;
  const key = channel || 'unknown';
  let stat = streamStats.get(key);
  if (!stat) {
    if (streamStats.size >= 16) return;
    stat = { frames: 0, bytes: 0 };
    streamStats.set(key, stat);
  }
  stat.frames += 1;
  stat.bytes += bytes > 0 ? bytes : 0;
}

function recordFetchResult(label: string, status: number, bytes: number, elapsedMs: number): void {
  totalFetchCalls += 1;
  if (status >= 400 || status === 0) totalFetchErrors += 1;
  let stat = fetchRoutes.get(label);
  if (!stat) {
    if (fetchRoutes.size >= MAX_ROUTE_KEYS) {
      const method = label.split(' ')[0] || 'GET';
      const fallback = `${method} <other>`;
      stat = fetchRoutes.get(fallback);
      if (!stat) {
        stat = { calls: 0, errors: 0, bytes: 0, total_ms: 0, max_ms: 0, max_bytes: 0 };
        fetchRoutes.set(fallback, stat);
      }
    } else {
      stat = { calls: 0, errors: 0, bytes: 0, total_ms: 0, max_ms: 0, max_bytes: 0 };
      fetchRoutes.set(label, stat);
    }
  }
  stat.calls += 1;
  if (status >= 400 || status === 0) stat.errors += 1;
  stat.bytes += bytes;
  stat.total_ms = round2(stat.total_ms + elapsedMs);
  if (elapsedMs > stat.max_ms) stat.max_ms = round2(elapsedMs);
  if (bytes > stat.max_bytes) stat.max_bytes = bytes;
  if (elapsedMs >= SLOW_FETCH_MS || bytes >= LARGE_FETCH_BYTES || status >= 400 || status === 0) {
    if (recentSlowRequests.length >= MAX_SLOW_REQUESTS) {
      recentSlowRequests.shift();
    }
    recentSlowRequests.push({
      label,
      status,
      bytes,
      elapsed_ms: round2(elapsedMs),
      at_ms: Math.round(performance.now() - startedAt),
    });
  }
}

function readJsMemory(): PerfSnapshot['memory'] {
  const mem = (performance as Performance & {
    memory?: { usedJSHeapSize: number; totalJSHeapSize: number; jsHeapSizeLimit: number };
  }).memory;
  if (!mem) {
    return {
      used_js_heap_bytes: null,
      total_js_heap_bytes: null,
      js_heap_limit_bytes: null,
    };
  }
  return {
    used_js_heap_bytes: mem.usedJSHeapSize,
    total_js_heap_bytes: mem.totalJSHeapSize,
    js_heap_limit_bytes: mem.jsHeapSizeLimit,
  };
}

function readDomStats(): PerfSnapshot['dom'] {
  if (typeof document === 'undefined') {
    return { total_nodes: 0, chat_nodes: 0, svg_nodes: 0, img_nodes: 0, active_animations: 0 };
  }
  const chatEl = document.querySelector('.chat-scroll, .messages, [data-chat-scroll]');
  let activeAnimations = 0;
  try {
    const getAnims = (document as Document & {
      getAnimations?: (options?: { subtree?: boolean }) => Animation[];
    }).getAnimations;
    activeAnimations = typeof getAnims === 'function'
      ? getAnims.call(document, { subtree: true }).length
      : 0;
  } catch {
    activeAnimations = 0;
  }
  return {
    total_nodes: document.getElementsByTagName('*').length,
    chat_nodes: chatEl ? chatEl.getElementsByTagName('*').length : 0,
    svg_nodes: document.getElementsByTagName('svg').length,
    img_nodes: document.getElementsByTagName('img').length,
    active_animations: activeAnimations,
  };
}

export function buildPerfSnapshot(reason = 'manual'): PerfSnapshot {
  const caches: Record<string, Record<string, unknown>> = {};
  for (const [name, getter] of cacheGetters.entries()) {
    try {
      caches[name] = getter();
    } catch {
      caches[name] = { error: true };
    }
  }
  const topRoutes = [...fetchRoutes.entries()]
    .map(([label, stat]) => ({ label, ...stat }))
    .sort((a, b) => b.total_ms - a.total_ms || b.calls - a.calls)
    .slice(0, 32);
  const streams: Record<string, PerfStreamStat> = {};
  for (const [ch, st] of streamStats.entries()) {
    streams[ch] = { ...st };
  }
  return {
    ts_ms: Date.now(),
    uptime_ms: typeof performance !== 'undefined' ? Math.round(performance.now() - startedAt) : 0,
    reason,
    route: typeof location !== 'undefined' ? normalizePerfRouteLabel(location.pathname) : '/',
    memory: typeof performance !== 'undefined' ? readJsMemory() : {
      used_js_heap_bytes: null,
      total_js_heap_bytes: null,
      js_heap_limit_bytes: null,
    },
    dom: readDomStats(),
    caches,
    fetch: {
      total_calls: totalFetchCalls,
      total_errors: totalFetchErrors,
      top_routes: topRoutes,
      recent_slow: [...recentSlowRequests].reverse().slice(0, 24),
    },
    resources: {
      count: resourceCount,
      transfer_bytes: resourceTransferBytes,
      decoded_bytes: resourceDecodedBytes,
      max_duration_ms: round2(resourceMaxDurationMs),
    },
    streams,
    long_tasks: {
      count: longTaskCount,
      total_ms: round2(longTaskTotalMs),
      max_ms: round2(longTaskMaxMs),
      recent: [...recentLongTasks].reverse(),
    },
    errors: {
      count: errorCount,
      resize_observer_loops: resizeObserverLoops,
      recent: [...recentErrors],
    },
  };
}

function getAuthHeader(): Record<string, string> {
  try {
    const token =
      localStorage.getItem('jeikcode_webui_token') ||
      sessionStorage.getItem('jeikcode_webui_token') ||
      '';
    return token ? { Authorization: `Bearer ${token}` } : {};
  } catch {
    return {};
  }
}

function sendSnapshotToBackend(snap: PerfSnapshot, useBeacon = false): void {
  if (!backendSinkEnabled || backendSinkFailed || !originalFetch) return;
  const body = JSON.stringify(snap);
  if (body.length > 60_000) return;
  if (useBeacon && typeof navigator !== 'undefined' && typeof navigator.sendBeacon === 'function') {
    try {
      const blob = new Blob([body], { type: 'application/json' });
      navigator.sendBeacon('/debug/perf/client', blob);
      return;
    } catch {
      /* fallback to fetch below */
    }
  }
  originalFetch('/debug/perf/client', {
    method: 'POST',
    credentials: 'same-origin',
    keepalive: useBeacon,
    headers: {
      'Content-Type': 'application/json',
      ...getAuthHeader(),
    },
    body,
  })
    .then((resp) => {
      if (resp.status === 404) {
        backendSinkFailed = true;
      }
    })
    .catch(() => {
      /* ignore transient network errors */
    });
}

function captureAndFlush(reason: string, useBeacon = false): PerfSnapshot {
  const snap = buildPerfSnapshot(reason);
  if (historyRing.length >= MAX_HISTORY) historyRing.shift();
  historyRing.push(snap);
  sendSnapshotToBackend(snap, useBeacon);
  return snap;
}

function installGlobalApi(): void {
  if (typeof window === 'undefined') return;
  (window as unknown as Record<string, unknown>).__jeikcodePerf = {
    snapshot: () => buildPerfSnapshot('devtools'),
    dump: () => captureAndFlush('devtools_dump'),
    history: () => [...historyRing],
    clear: () => {
      historyRing.length = 0;
      fetchRoutes.clear();
      recentSlowRequests.length = 0;
      streamStats.clear();
      recentLongTasks.length = 0;
      recentErrors.length = 0;
      totalFetchCalls = 0;
      totalFetchErrors = 0;
      resourceCount = 0;
      resourceTransferBytes = 0;
      resourceDecodedBytes = 0;
      resourceMaxDurationMs = 0;
      longTaskCount = 0;
      longTaskTotalMs = 0;
      longTaskMaxMs = 0;
      errorCount = 0;
      resizeObserverLoops = 0;
    },
    download: () => {
      const blob = new Blob([JSON.stringify(historyRing.length ? historyRing : [buildPerfSnapshot('download')], null, 2)], {
        type: 'application/json',
      });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `jeikcode-frontend-perf-${Date.now()}.json`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    },
    enable: () => {
      try {
        localStorage.setItem(STORAGE_FLAG_KEY, '1');
      } catch {}
      startPerfMonitor(backendSinkEnabled);
    },
    disable: () => {
      try {
        localStorage.removeItem(STORAGE_FLAG_KEY);
      } catch {}
      stopPerfMonitor();
    },
  };
}

function startPerfMonitor(withBackendSink: boolean): void {
  if (typeof window === 'undefined') return;
  if (withBackendSink) {
    backendSinkEnabled = true;
    backendSinkFailed = false;
  }
  if (active) return;
  active = true;
  startedAt = performance.now();

  if (!originalFetch && typeof window.fetch === 'function') {
    originalFetch = window.fetch.bind(window);
    window.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const urlStr = typeof input === 'string'
        ? input
        : input instanceof URL
          ? input.toString()
          : input.url;
      const route = normalizePerfRouteLabel(urlStr);
      if (route.startsWith('/debug/perf')) {
        return originalFetch!(input, init);
      }
      const method = (init?.method || (typeof input !== 'string' && !(input instanceof URL) ? input.method : 'GET') || 'GET').toUpperCase();
      const t0 = performance.now();
      try {
        const resp = await originalFetch!(input, init);
        const lenHdr = resp.headers.get('content-length');
        const bytes = lenHdr ? Math.max(0, parseInt(lenHdr, 10) || 0) : 0;
        recordFetchResult(`${method} ${route}`, resp.status, bytes, performance.now() - t0);
        return resp;
      } catch (err) {
        recordFetchResult(`${method} ${route}`, 0, 0, performance.now() - t0);
        throw err;
      }
    };
  }

  if (typeof PerformanceObserver !== 'undefined') {
    try {
      resourceObserver = new PerformanceObserver((list) => {
        for (const entry of list.getEntries()) {
          const res = entry as PerformanceResourceTiming;
          if (res.name && normalizePerfRouteLabel(res.name).startsWith('/debug/perf')) continue;
          resourceCount += 1;
          resourceTransferBytes += res.transferSize || 0;
          resourceDecodedBytes += res.decodedBodySize || 0;
          if (res.duration > resourceMaxDurationMs) resourceMaxDurationMs = res.duration;
        }
      });
      resourceObserver.observe({ type: 'resource', buffered: false });
    } catch {
      resourceObserver = null;
    }
    try {
      longTaskObserver = new PerformanceObserver((list) => {
        for (const entry of list.getEntries()) {
          longTaskCount += 1;
          longTaskTotalMs += entry.duration;
          if (entry.duration > longTaskMaxMs) longTaskMaxMs = entry.duration;
          if (recentLongTasks.length >= MAX_LONG_TASKS) recentLongTasks.shift();
          recentLongTasks.push({
            duration_ms: round2(entry.duration),
            at_ms: Math.round(performance.now() - startedAt),
          });
        }
      });
      longTaskObserver.observe({ type: 'longtask', buffered: false });
    } catch {
      longTaskObserver = null;
    }
  }

  errorHandler = (ev: ErrorEvent) => {
    const msg = String(ev.message || 'error').slice(0, 160);
    if (msg.includes('ResizeObserver loop')) {
      resizeObserverLoops += 1;
    }
    errorCount += 1;
    if (recentErrors.length >= MAX_ERRORS) recentErrors.shift();
    recentErrors.push(msg);
  };
  rejectionHandler = (ev: PromiseRejectionEvent) => {
    if (ev.reason instanceof Promise) return;
    errorCount += 1;
    const msg = `unhandledrejection: ${String(ev.reason ?? '').slice(0, 140)}`;
    if (recentErrors.length >= MAX_ERRORS) recentErrors.shift();
    recentErrors.push(msg);
  };
  pagehideHandler = () => {
    captureAndFlush('pagehide', true);
  };
  window.addEventListener('error', errorHandler);
  window.addEventListener('unhandledrejection', rejectionHandler);
  window.addEventListener('pagehide', pagehideHandler);

  installGlobalApi();
  flushTimer = setInterval(() => {
    captureAndFlush('interval');
  }, FLUSH_INTERVAL_MS);
  captureAndFlush('start');
  try {
    console.info('[jeikcode-perf] frontend telemetry active (window.__jeikcodePerf)');
  } catch {}
}

function stopPerfMonitor(): void {
  active = false;
  if (flushTimer !== null) {
    clearInterval(flushTimer);
    flushTimer = null;
  }
  if (originalFetch && typeof window !== 'undefined') {
    window.fetch = originalFetch;
    originalFetch = null;
  }
  resourceObserver?.disconnect();
  resourceObserver = null;
  longTaskObserver?.disconnect();
  longTaskObserver = null;
  if (typeof window !== 'undefined') {
    if (errorHandler) window.removeEventListener('error', errorHandler);
    if (rejectionHandler) window.removeEventListener('unhandledrejection', rejectionHandler);
    if (pagehideHandler) window.removeEventListener('pagehide', pagehideHandler);
  }
  errorHandler = null;
  rejectionHandler = null;
  pagehideHandler = null;
}

function hasLocalFlag(): boolean {
  if (typeof window === 'undefined') return false;
  try {
    if (localStorage.getItem(STORAGE_FLAG_KEY) === '1') return true;
    const params = new URLSearchParams(location.search);
    return params.get('perf') === '1';
  } catch {
    return false;
  }
}

/** Auto-start locally when `?perf=1` or `localStorage.jeikcode_perf_trace=1` is set. */
export function autoStartPerfMonitorIfFlagged(): void {
  if (typeof window === 'undefined') return;
  installGlobalApi();
  if (hasLocalFlag()) {
    startPerfMonitor(false);
  }
}

/** Called once backend `HealthInfo` arrives; auto-enables sink when `JEIKCODE_PERF_TRACE=1`. */
export function initPerfMonitorFromHealth(enabled: boolean): void {
  if (enabled) {
    startPerfMonitor(true);
  } else if (hasLocalFlag()) {
    startPerfMonitor(false);
  }
}
