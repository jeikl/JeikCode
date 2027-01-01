/**
 * Opt-in frontend memory, DOM, cache, long-task, stream, fetch, and crash telemetry.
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
  aborted: number;
  errors: number;
  bytes: number;
  transfer_bytes: number;
  decoded_bytes: number;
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

export interface PerfSpanStat {
  calls: number;
  bytes: number;
  total_ms: number;
  max_ms: number;
  max_bytes: number;
}

export interface PerfBreadcrumb {
  kind: string;
  detail: string;
  at_ms: number;
}

export interface PerfLongTaskEvent {
  duration_ms: number;
  at_ms: number;
  marks: string[];
}

export interface PerfSnapshot {
  ts_ms: number;
  uptime_ms: number;
  reason: string;
  route: string;
  visibility: string;
  memory: {
    used_js_heap_bytes: number | null;
    total_js_heap_bytes: number | null;
    js_heap_limit_bytes: number | null;
    heap_delta_bytes: number;
    ua_specific_bytes?: number | null;
    ua_breakdown?: Array<{ attribution: string; bytes: number }>;
  };
  dom: {
    total_nodes: number;
    dom_delta: number;
    chat_nodes: number;
    sidebar_nodes: number;
    right_panel_nodes: number;
    svg_nodes: number;
    img_nodes: number;
    active_animations: number;
    active_animation_names: string[];
    top_tags?: Array<{ tag: string; count: number }>;
  };
  caches: Record<string, Record<string, unknown>>;
  fetch: {
    total_calls: number;
    total_aborted: number;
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
  spans: Array<{ label: string } & PerfSpanStat>;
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
const ANOMALY_COOLDOWN_MS = 30_000;
const MAX_HISTORY = 40;
const MAX_ROUTE_KEYS = 96;
const MAX_SPAN_KEYS = 48;
const MAX_SLOW_REQUESTS = 24;
const MAX_LONG_TASKS = 24;
const MAX_BREADCRUMBS = 20;
const SLOW_FETCH_MS = 100;
const LARGE_FETCH_BYTES = 256 * 1024;
const MAX_ERRORS = 10;
const ANOMALY_HEAP_BYTES = 256 * 1024 * 1024;
const ANOMALY_DOM_NODES = 8_000;
const ANOMALY_LONG_TASK_MS = 500;

let active = false;
let backendSinkEnabled = false;
let backendSinkFailed = false;
let startedAt = 0;
let lastAnomalyAt = 0;
let lastHeapBytes = 0;
let lastDomNodes = 0;
let flushTimer: ReturnType<typeof setInterval> | null = null;
let originalFetch: typeof window.fetch | null = null;
let resourceObserver: PerformanceObserver | null = null;
let longTaskObserver: PerformanceObserver | null = null;

const cacheGetters = new Map<string, CacheStatsGetter>();
const historyRing: PerfSnapshot[] = [];
const fetchRoutes = new Map<string, PerfRouteStat>();
const spanStats = new Map<string, PerfSpanStat>();
const breadcrumbs: PerfBreadcrumb[] = [];
const recentSlowRequests: PerfSlowRequest[] = [];
const streamStats = new Map<string, PerfStreamStat>();
const recentLongTasks: PerfLongTaskEvent[] = [];
const recentErrors: string[] = [];

let totalFetchCalls = 0;
let totalFetchAborted = 0;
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

/** Record a lightweight breadcrumb for long-task and crash attribution (1 branch when off). */
export function recordPerfBreadcrumb(kind: string, detail = ''): void {
  if (!active) return;
  if (breadcrumbs.length >= MAX_BREADCRUMBS) breadcrumbs.shift();
  breadcrumbs.push({
    kind: kind.slice(0, 40),
    detail: detail.slice(0, 80),
    at_ms: typeof performance !== 'undefined' ? Math.round(performance.now() - startedAt) : 0,
  });
}

/** Record one frontend operation duration/size span (1 branch when off). */
export function recordPerfSpan(
  label: string,
  elapsedMs: number,
  bytes = 0,
  detail = '',
): void {
  if (!active) return;
  let stat = spanStats.get(label);
  if (!stat) {
    if (spanStats.size >= MAX_SPAN_KEYS) return;
    stat = { calls: 0, bytes: 0, total_ms: 0, max_ms: 0, max_bytes: 0 };
    spanStats.set(label, stat);
  }
  stat.calls += 1;
  if (bytes > 0) stat.bytes += bytes;
  stat.total_ms = round2(stat.total_ms + elapsedMs);
  if (elapsedMs > stat.max_ms) stat.max_ms = round2(elapsedMs);
  if (bytes > stat.max_bytes) stat.max_bytes = bytes;
  if (elapsedMs >= 16 || bytes >= 64 * 1024) {
    recordPerfBreadcrumb(label, detail || `${round2(elapsedMs)}ms/${bytes}B`);
  }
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

function getOrCreateRouteStat(label: string): PerfRouteStat {
  let stat = fetchRoutes.get(label);
  if (!stat) {
    if (fetchRoutes.size >= MAX_ROUTE_KEYS) {
      const method = label.split(' ')[0] || 'GET';
      const fallback = `${method} <other>`;
      stat = fetchRoutes.get(fallback);
      if (!stat) {
        stat = {
          calls: 0,
          aborted: 0,
          errors: 0,
          bytes: 0,
          transfer_bytes: 0,
          decoded_bytes: 0,
          total_ms: 0,
          max_ms: 0,
          max_bytes: 0,
        };
        fetchRoutes.set(fallback, stat);
      }
    } else {
      stat = {
        calls: 0,
        aborted: 0,
        errors: 0,
        bytes: 0,
        transfer_bytes: 0,
        decoded_bytes: 0,
        total_ms: 0,
        max_ms: 0,
        max_bytes: 0,
      };
      fetchRoutes.set(label, stat);
    }
  }
  return stat;
}

function recordFetchResult(
  label: string,
  status: number,
  bytes: number,
  elapsedMs: number,
  aborted: boolean,
): void {
  totalFetchCalls += 1;
  const stat = getOrCreateRouteStat(label);
  stat.calls += 1;
  if (aborted) {
    totalFetchAborted += 1;
    stat.aborted += 1;
    return;
  }
  if (status >= 400 || status === 0) {
    totalFetchErrors += 1;
    stat.errors += 1;
  }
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

function attributeResourceTiming(route: string, transferBytes: number, decodedBytes: number): void {
  if (!route || route.startsWith('/debug/perf')) return;
  for (const [label, stat] of fetchRoutes.entries()) {
    const spaceIdx = label.indexOf(' ');
    if (spaceIdx > 0 && label.slice(spaceIdx + 1) === route) {
      stat.transfer_bytes += transferBytes;
      stat.decoded_bytes += decodedBytes;
      if (decodedBytes > stat.max_bytes) stat.max_bytes = decodedBytes;
      return;
    }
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
      heap_delta_bytes: 0,
    };
  }
  const delta = lastHeapBytes > 0 ? mem.usedJSHeapSize - lastHeapBytes : 0;
  lastHeapBytes = mem.usedJSHeapSize;
  return {
    used_js_heap_bytes: mem.usedJSHeapSize,
    total_js_heap_bytes: mem.totalJSHeapSize,
    js_heap_limit_bytes: mem.jsHeapSizeLimit,
    heap_delta_bytes: delta,
  };
}

function readDomStats(): PerfSnapshot['dom'] {
  if (typeof document === 'undefined') {
    return {
      total_nodes: 0,
      dom_delta: 0,
      chat_nodes: 0,
      sidebar_nodes: 0,
      right_panel_nodes: 0,
      svg_nodes: 0,
      img_nodes: 0,
      active_animations: 0,
      active_animation_names: [],
      top_tags: [],
    };
  }
  const allEls = document.getElementsByTagName('*');
  const totalNodes = allEls.length;
  const tagCounts = new Map<string, number>();
  for (let i = 0; i < totalNodes; i++) {
    const tag = allEls[i].tagName;
    tagCounts.set(tag, (tagCounts.get(tag) ?? 0) + 1);
  }
  const topTags = [...tagCounts.entries()]
    .sort((a, b) => b[1] - a[1])
    .slice(0, 8)
    .map(([tag, count]) => ({ tag, count }));
  const domDelta = lastDomNodes > 0 ? totalNodes - lastDomNodes : 0;
  lastDomNodes = totalNodes;
  const chatEl = document.querySelector('.messages-container, .chat-scroll, .messages, [data-chat-scroll]');
  const sidebarEl = document.querySelector('.sidebar');
  const rightEl = document.querySelector('.right-inspector-panel, .git-panel, .right-panel');
  let activeAnimations = 0;
  const animNames = new Set<string>();
  try {
    const getAnims = (document as Document & {
      getAnimations?: (options?: { subtree?: boolean }) => Animation[];
    }).getAnimations;
    if (typeof getAnims === 'function') {
      const list = getAnims.call(document, { subtree: true });
      activeAnimations = list.length;
      for (const a of list) {
        const cssName = (a as Animation & { animationName?: string }).animationName;
        if (cssName && animNames.size < 8) animNames.add(cssName);
      }
    }
  } catch {
    activeAnimations = 0;
  }
  return {
    total_nodes: totalNodes,
    dom_delta: domDelta,
    chat_nodes: chatEl ? chatEl.getElementsByTagName('*').length : 0,
    sidebar_nodes: sidebarEl ? sidebarEl.getElementsByTagName('*').length : 0,
    right_panel_nodes: rightEl ? rightEl.getElementsByTagName('*').length : 0,
    svg_nodes: document.getElementsByTagName('svg').length,
    img_nodes: document.getElementsByTagName('img').length,
    active_animations: activeAnimations,
    active_animation_names: [...animNames],
    top_tags: topTags,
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
  const full = reason === 'start' || reason === 'crash' || reason === 'devtools_dump' || reason === 'download';
  const topRoutes = [...fetchRoutes.entries()]
    .map(([label, stat]) => ({ label, ...stat }))
    .sort((a, b) => b.total_ms - a.total_ms || b.calls - a.calls)
    .slice(0, full ? 32 : 16);
  const spans = [...spanStats.entries()]
    .map(([label, stat]) => ({ label, ...stat }))
    .sort((a, b) => b.total_ms - a.total_ms || b.calls - a.calls)
    .slice(0, full ? 32 : 16);
  const streams: Record<string, PerfStreamStat> = {};
  for (const [ch, st] of streamStats.entries()) {
    streams[ch] = { ...st };
  }
  return {
    ts_ms: Date.now(),
    uptime_ms: typeof performance !== 'undefined' ? Math.round(performance.now() - startedAt) : 0,
    reason,
    route: typeof location !== 'undefined' ? normalizePerfRouteLabel(location.pathname) : '/',
    visibility: typeof document !== 'undefined' ? document.visibilityState : 'unknown',
    memory: typeof performance !== 'undefined'
      ? readJsMemory()
      : {
          used_js_heap_bytes: null,
          total_js_heap_bytes: null,
          js_heap_limit_bytes: null,
          heap_delta_bytes: 0,
        },
    dom: readDomStats(),
    caches,
    fetch: {
      total_calls: totalFetchCalls,
      total_aborted: totalFetchAborted,
      total_errors: totalFetchErrors,
      top_routes: topRoutes,
      recent_slow: [...recentSlowRequests].reverse().slice(0, full ? 24 : 12),
    },
    resources: {
      count: resourceCount,
      transfer_bytes: resourceTransferBytes,
      decoded_bytes: resourceDecodedBytes,
      max_duration_ms: round2(resourceMaxDurationMs),
    },
    spans,
    streams,
    long_tasks: {
      count: longTaskCount,
      total_ms: round2(longTaskTotalMs),
      max_ms: round2(longTaskMaxMs),
      recent: [...recentLongTasks].reverse().slice(0, full ? 24 : 12),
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

function postJsonToSink(path: string, payload: unknown, useBeacon = false): void {
  if (!backendSinkEnabled || backendSinkFailed || !originalFetch) return;
  let body = '';
  try {
    body = JSON.stringify(payload);
  } catch {
    return;
  }
  if (body.length > 60_000) return;
  if (useBeacon && typeof navigator !== 'undefined' && typeof navigator.sendBeacon === 'function') {
    try {
      const blob = new Blob([body], { type: 'application/json' });
      navigator.sendBeacon(path, blob);
      return;
    } catch {
      /* fallback to fetch below */
    }
  }
  originalFetch(path, {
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

/** Report a crash or render error with breadcrumbs (no-op unless tracing is enabled). */
export function reportPerfCrash(kind: string, message: string, stack = ''): void {
  if (!active) return;
  const payload = {
    kind: kind.slice(0, 80),
    message: message.slice(0, 400),
    stack: stack.slice(0, 2000),
    breadcrumbs: [...breadcrumbs],
    snapshot: buildPerfSnapshot('crash'),
  };
  postJsonToSink('/debug/perf/crash', payload, true);
}

function maybeEmitAnomaly(snap: PerfSnapshot, longTaskMs = 0): void {
  const now = Date.now();
  if (now - lastAnomalyAt < ANOMALY_COOLDOWN_MS) return;
  const heapHigh = (snap.memory.used_js_heap_bytes ?? 0) >= ANOMALY_HEAP_BYTES;
  const domHigh = snap.dom.total_nodes >= ANOMALY_DOM_NODES;
  const ltHigh = longTaskMs >= ANOMALY_LONG_TASK_MS;
  if (!heapHigh && !domHigh && !ltHigh) return;
  lastAnomalyAt = now;
  postJsonToSink('/debug/perf/crash', {
    kind: heapHigh ? 'anomaly:heap_high' : domHigh ? 'anomaly:dom_high' : 'anomaly:long_task',
    message: `heap=${snap.memory.used_js_heap_bytes ?? -1} dom=${snap.dom.total_nodes} lt_ms=${longTaskMs}`,
    breadcrumbs: [...breadcrumbs],
    snapshot: snap,
  });
}

function captureAndFlush(reason: string, useBeacon = false): PerfSnapshot {
  const snap = buildPerfSnapshot(reason);
  if (historyRing.length >= MAX_HISTORY) historyRing.shift();
  historyRing.push(snap);
  postJsonToSink('/debug/perf/client', snap, useBeacon);
  if (reason === 'interval') {
    maybeEmitAnomaly(snap);
  }
  return snap;
}

function installGlobalApi(): void {
  if (typeof window === 'undefined') return;
  (window as unknown as Record<string, unknown>).__jeikcodePerf = {
    snapshot: () => buildPerfSnapshot('devtools'),
    dump: () => captureAndFlush('devtools_dump'),
    history: () => [...historyRing],
    breadcrumbs: () => [...breadcrumbs],
    clear: () => {
      historyRing.length = 0;
      fetchRoutes.clear();
      spanStats.clear();
      breadcrumbs.length = 0;
      recentSlowRequests.length = 0;
      streamStats.clear();
      recentLongTasks.length = 0;
      recentErrors.length = 0;
      totalFetchCalls = 0;
      totalFetchAborted = 0;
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
      lastHeapBytes = 0;
      lastDomNodes = 0;
    },
    download: () => {
      const blob = new Blob(
        [JSON.stringify(historyRing.length ? historyRing : [buildPerfSnapshot('download')], null, 2)],
        { type: 'application/json' },
      );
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
        recordFetchResult(`${method} ${route}`, resp.status, bytes, performance.now() - t0, false);
        return resp;
      } catch (err) {
        const aborted =
          (err as { name?: string })?.name === 'AbortError' ||
          Boolean(init?.signal?.aborted);
        recordFetchResult(`${method} ${route}`, 0, 0, performance.now() - t0, aborted);
        throw err;
      }
    };
  }

  if (typeof PerformanceObserver !== 'undefined') {
    try {
      resourceObserver = new PerformanceObserver((list) => {
        for (const entry of list.getEntries()) {
          const res = entry as PerformanceResourceTiming;
          const route = res.name ? normalizePerfRouteLabel(res.name) : '';
          if (route.startsWith('/debug/perf')) continue;
          const transfer = res.transferSize || 0;
          const decoded = res.decodedBodySize || 0;
          resourceCount += 1;
          resourceTransferBytes += transfer;
          resourceDecodedBytes += decoded;
          if (res.duration > resourceMaxDurationMs) resourceMaxDurationMs = res.duration;
          if (route && (transfer > 0 || decoded > 0)) {
            attributeResourceTiming(route, transfer, decoded);
          }
        }
      });
      resourceObserver.observe({ type: 'resource', buffered: false });
    } catch {
      resourceObserver = null;
    }
    try {
      longTaskObserver = new PerformanceObserver((list) => {
        for (const entry of list.getEntries()) {
          const dur = round2(entry.duration);
          longTaskCount += 1;
          longTaskTotalMs += dur;
          if (dur > longTaskMaxMs) longTaskMaxMs = dur;
          const atMs = Math.round(performance.now() - startedAt);
          const marks = breadcrumbs
            .filter((b) => atMs - b.at_ms <= 2_500)
            .slice(-3)
            .map((b) => `${b.kind}:${b.detail}`);
          if (recentLongTasks.length >= MAX_LONG_TASKS) recentLongTasks.shift();
          recentLongTasks.push({ duration_ms: dur, at_ms: atMs, marks });
          if (dur >= ANOMALY_LONG_TASK_MS) {
            maybeEmitAnomaly(buildPerfSnapshot('anomaly'), dur);
          }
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
    if (!msg.includes('ResizeObserver loop')) {
      reportPerfCrash('window_error', msg, ev.error instanceof Error ? ev.error.stack || '' : '');
    }
  };
  rejectionHandler = (ev: PromiseRejectionEvent) => {
    if (ev.reason instanceof Promise) return;
    errorCount += 1;
    const msg = `unhandledrejection: ${String(ev.reason ?? '').slice(0, 140)}`;
    if (recentErrors.length >= MAX_ERRORS) recentErrors.shift();
    recentErrors.push(msg);
    reportPerfCrash('unhandled_rejection', msg, ev.reason instanceof Error ? ev.reason.stack || '' : '');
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
