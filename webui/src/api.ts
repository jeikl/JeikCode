// Task 12 — API client for jeikcode webui

import type { Lang } from './i18n';
import type { UpdateRegion, UpdateSourceSettings } from './lib/updateMirrors.ts';
import {
  loadFallbackUpdateSource,
  probeMirrorInBrowser,
  saveFallbackUpdateSource,
} from './lib/updateMirrors.ts';
import { stripExtendedPathPrefix } from './lib/displayPath.ts';
import { base64ToFile } from './lib/attachments.ts';
import {
  UserInputRetiredError,
  type PermissionDecisionResult,
  type UserInputSubmitResult,
} from './lib/pendingPermission.ts';
import type { ServerChatRuntime } from './lib/serverRuntime.ts';
import type { SessionViewDelta, SessionViewSnapshot } from './lib/sessionViewStore.ts';
import { observeServerTime } from './lib/serverClock.ts';
import { normalizeSessionTodoSnapshot } from './lib/todoWire.ts';
import {
  commitDesktopTokenTrust,
  getDesktopTrustedToken,
  isDesktopShell,
} from './lib/desktopTrust.ts';
import {
  canUseStreamMux,
  isMuxFallbackActive,
  muxStreamGlobalEvents,
  muxSubscribeSessionView,
  muxSubscribeTaskLog,
  muxWatchChatSession,
  runSseGlobalLeader,
  waitUntilVisible,
  type TaskLogPushFrame,
} from './lib/streamMux.ts';
export { canUseStreamMux, isMuxFallbackActive, type TaskLogPushFrame };

// Serve / webui bootstrap: `/?token=<uuid>` is handed off via HttpOnly cookie
// AND left visible on first paint so we can stash it for Authorization.
// Remote LAN clients often fail to attach the cookie alone (in-app WebViews,
// privacy mode) — Bearer from sessionStorage / localStorage is the reliable
// path. The address-bar token is stripped only after a protected request has
// accepted it (CWE-598). If storage is unavailable, keep ?token= so later
// fetches still authenticate.
/** Shared storage key for the webui access token (api + RemoteAccessControl). */
export const WEBUI_TOKEN_STORAGE_KEY = 'jeikcode_webui_token';
export const WEBUI_TOKEN_ISSUED_AT_KEY = 'jeikcode_webui_token_issued_at';
export const WEBUI_TOKEN_TTL_SECS_KEY = 'jeikcode_webui_token_ttl_secs';
const DEFAULT_CLIENT_WEBUI_TOKEN_TTL_SECS = 7 * 24 * 60 * 60;

// 仅在「不缓存」(ttl === 0) 时保存在当前标签页内存中，刷新即清空。
let inMemoryWebuiToken = '';

function getClientWebuiTokenTtlSecs(): number {
  try {
    const raw = localStorage.getItem(WEBUI_TOKEN_TTL_SECS_KEY);
    if (raw != null && raw !== '') {
      const parsed = Number(raw);
      if (Number.isFinite(parsed) && parsed >= 0) return Math.round(parsed);
    }
  } catch {
    /* ignore */
  }
  return DEFAULT_CLIENT_WEBUI_TOKEN_TTL_SECS;
}

function clearPersistedWebuiToken() {
  try {
    sessionStorage.removeItem(WEBUI_TOKEN_STORAGE_KEY);
    sessionStorage.removeItem(WEBUI_TOKEN_ISSUED_AT_KEY);
  } catch {
    /* ignore */
  }
  try {
    localStorage.removeItem(WEBUI_TOKEN_STORAGE_KEY);
    localStorage.removeItem(WEBUI_TOKEN_ISSUED_AT_KEY);
  } catch {
    /* ignore */
  }
}

export function setClientWebuiTokenTtlSecs(secs: number): void {
  const normalized = Number.isFinite(secs) ? Math.max(0, Math.round(secs)) : DEFAULT_CLIENT_WEBUI_TOKEN_TTL_SECS;
  const active =
    inMemoryWebuiToken ||
    (() => {
      try {
        return localStorage.getItem(WEBUI_TOKEN_STORAGE_KEY) || sessionStorage.getItem(WEBUI_TOKEN_STORAGE_KEY) || '';
      } catch {
        return '';
      }
    })();
  try {
    localStorage.setItem(WEBUI_TOKEN_TTL_SECS_KEY, String(normalized));
  } catch {
    /* ignore */
  }
  if (normalized === 0) {
    // 切换为「不缓存」时保留当前标签页内存凭据，避免操作中途被踢出；刷新后等同无痕重输。
    if (active) inMemoryWebuiToken = active;
    clearPersistedWebuiToken();
  } else if (active) {
    persistWebuiToken(active);
  }
}

export function adoptActiveWebuiToken(token: string): void {
  const clean = token.trim();
  if (!clean) return;
  persistWebuiToken(clean);
  clearAuthExpired();
}

function persistWebuiToken(value: string) {
  inMemoryWebuiToken = value;
  if (getClientWebuiTokenTtlSecs() === 0) {
    clearPersistedWebuiToken();
    return;
  }
  const issuedAt = String(Date.now());
  try {
    sessionStorage.setItem(WEBUI_TOKEN_STORAGE_KEY, value);
    sessionStorage.setItem(WEBUI_TOKEN_ISSUED_AT_KEY, issuedAt);
  } catch {
    /* private mode / quota */
  }
  try {
    localStorage.setItem(WEBUI_TOKEN_STORAGE_KEY, value);
    localStorage.setItem(WEBUI_TOKEN_ISSUED_AT_KEY, issuedAt);
  } catch {
    /* private mode / quota */
  }
}

/**
 * localStorage 是跨标签页共享的权威来源：另一个标签页通过新的 `/?token=`
 * 交接成功后会把新 token 写进 localStorage。若这里优先读 per-tab 的
 * sessionStorage，旧标签页会永远回放刷新前就该淘汰的旧 token（刷新也无效）。
 */
function storedWebuiToken(): string {
  const ttlSecs = getClientWebuiTokenTtlSecs();
  if (ttlSecs === 0) {
    return inMemoryWebuiToken;
  }
  let token = '';
  let issuedRaw = '';
  try {
    token = localStorage.getItem(WEBUI_TOKEN_STORAGE_KEY) ?? '';
    issuedRaw = localStorage.getItem(WEBUI_TOKEN_ISSUED_AT_KEY) ?? '';
  } catch {
    /* ignore */
  }
  if (!token) {
    try {
      token = sessionStorage.getItem(WEBUI_TOKEN_STORAGE_KEY) ?? '';
      issuedRaw = sessionStorage.getItem(WEBUI_TOKEN_ISSUED_AT_KEY) ?? '';
    } catch {
      /* ignore */
    }
  }
  if (!token) return inMemoryWebuiToken;
  const issuedAt = Number(issuedRaw);
  if (Number.isFinite(issuedAt) && issuedAt > 0) {
    if (Date.now() - issuedAt >= ttlSecs * 1000) {
      // 超过保留周期：清空本地凭据，等效无痕重新打开要求重输 Token。
      inMemoryWebuiToken = '';
      clearPersistedWebuiToken();
      return '';
    }
  } else {
    // 兼容旧版本已保存但尚未记录签发时间的缓存：从本次读取开始计时。
    const now = String(Date.now());
    try {
      localStorage.setItem(WEBUI_TOKEN_ISSUED_AT_KEY, now);
    } catch {
      /* ignore */
    }
  }
  inMemoryWebuiToken = token;
  return token;
}

function tokenFromUrl(): string {
  try {
    const fromQuery = new URLSearchParams(location.search).get('token');
    if (fromQuery) return fromQuery;
    const match = (location.pathname || '').match(/^\/token=([^/?#]+)/);
    return match ? decodeURIComponent(match[1]) : '';
  } catch {
    return '';
  }
}

/** 从非 HttpOnly 的 token cookie 兜底读取（某些异地上网环境存储孤岛）。 */
function tokenFromDocumentCookie(): string {
  try {
    if (typeof document === 'undefined' || !document.cookie) return '';
    for (const pair of document.cookie.split(';')) {
      const trimmed = pair.trim();
      const eq = trimmed.indexOf('=');
      if (eq <= 0) continue;
      // 只认明确的 webui 令牌 cookie，避免把 csrf_token 之类误当 Bearer，
      // 反而遮蔽服务端刚下发的有效 HttpOnly cookie。
      const name = trimmed.slice(0, eq).trim();
      if (name !== 'token' && name !== 'access_token' && !name.startsWith('jeikcode_webui')) {
        continue;
      }
      const val = trimmed.slice(eq + 1).trim();
      if (val) return val;
    }
  } catch {
    /* ignore */
  }
  return '';
}

function stripTokenPathPrefix(pathname: string): string {
  const cleaned = pathname.replace(/^\/token=[^/?#]+(?=\/|$)/, '');
  return cleaned || '/';
}

function stripTokenFromAddressBar() {
  try {
    const url = new URL(location.href);
    const hasPathToken = /^\/token=[^/?#]+/.test(url.pathname);
    if (!url.searchParams.has('token') && !hasPathToken) return;
    url.searchParams.delete('token');
    const q = url.searchParams.toString();
    const pathname = hasPathToken ? stripTokenPathPrefix(url.pathname) : url.pathname;
    history.replaceState(null, '', pathname + (q ? `?${q}` : '') + url.hash);
  } catch {
    /* ignore */
  }
}

/** 存储不可用时把 token 写回地址栏，重载后仍能从 URL 完成认证。 */
function setTokenInAddressBar(token: string) {
  try {
    const url = new URL(location.href);
    url.searchParams.set('token', token);
    history.replaceState(null, '', url.pathname + '?' + url.searchParams.toString() + url.hash);
  } catch {
    /* ignore */
  }
}

/** 从存储与地址栏中彻底移除一个已被服务端拒绝的 token。 */
function forgetWebuiToken(value: string) {
  const token = value.trim();
  if (!token) return;
  if (inMemoryWebuiToken === token) {
    inMemoryWebuiToken = '';
  }
  try {
    if (sessionStorage.getItem(WEBUI_TOKEN_STORAGE_KEY) === token) {
      sessionStorage.removeItem(WEBUI_TOKEN_STORAGE_KEY);
      sessionStorage.removeItem(WEBUI_TOKEN_ISSUED_AT_KEY);
    }
  } catch {
    /* ignore */
  }
  try {
    if (localStorage.getItem(WEBUI_TOKEN_STORAGE_KEY) === token) {
      localStorage.removeItem(WEBUI_TOKEN_STORAGE_KEY);
      localStorage.removeItem(WEBUI_TOKEN_ISSUED_AT_KEY);
    }
  } catch {
    /* ignore */
  }
  try {
    const url = new URL(location.href);
    const pathMatch = url.pathname.match(/^\/token=([^/?#]+)/);
    const pathMatchesRejected = pathMatch && decodeURIComponent(pathMatch[1]) === token;
    if (url.searchParams.get('token') !== token && !pathMatchesRejected) return;
    if (url.searchParams.get('token') === token) url.searchParams.delete('token');
    const q = url.searchParams.toString();
    const pathname = pathMatchesRejected ? stripTokenPathPrefix(url.pathname) : url.pathname;
    history.replaceState(null, '', pathname + (q ? `?${q}` : '') + url.hash);
  } catch {
    /* ignore */
  }
}

function currentWebuiToken(): string {
  const fromUrl = tokenFromUrl();
  if (fromUrl) return fromUrl;
  const stored = storedWebuiToken();
  if (stored) return stored;
  const fromCookie = tokenFromDocumentCookie();
  if (fromCookie) {
    persistWebuiToken(fromCookie);
    return fromCookie;
  }
  return '';
}

function authHeaders(): Record<string, string> {
  // X-JeikCode-Client lets the daemon identify webui-originated requests
  // (resolve_client_mode → SessionMode::Webui); sent regardless of token.
  const h: Record<string, string> = { 'X-JeikCode-Client': 'webui' };
  const token = currentWebuiToken();
  if (token) h.Authorization = 'Bearer ' + token;
  return h;
}

export type AuthExpiredListener = (expired: boolean) => void;
export type AuthLockReason = 'expired' | 'external_change' | null;

let authExpired = false;
let authLockReason: AuthLockReason = null;
const authExpiredListeners = new Set<AuthExpiredListener>();

/** 当前页面已知的全部凭据均被服务端拒绝——必须让用户提供新令牌。 */
export function isAuthExpired(): boolean {
  return authExpired;
}

/** 返回当前全屏锁定的原因（供桌面端区分外部修改锁定与普通失效）。 */
export function getAuthLockReason(): AuthLockReason {
  return authLockReason;
}

/** 订阅认证失效状态变化；返回取消订阅函数。 */
export function onAuthExpiredChange(listener: AuthExpiredListener): () => void {
  authExpiredListeners.add(listener);
  return () => {
    authExpiredListeners.delete(listener);
  };
}

function setAuthExpired(next: boolean, reason: AuthLockReason = null) {
  if (!next) {
    authLockReason = null;
  } else if (reason) {
    authLockReason = reason;
  } else if (!authLockReason) {
    authLockReason = 'expired';
  }
  if (authExpired === next) return;
  authExpired = next;
  for (const listener of [...authExpiredListeners]) {
    try {
      listener(next);
    } catch (err) {
      console.error('[Auth] authExpired listener failed:', err);
    }
  }
}

function clearAuthExpired() {
  setAuthExpired(false, null);
}

/** 测试/重连用的复位入口：清除“凭据已全部失效”的锁存状态。 */
export function resetAuthExpired(): void {
  setAuthExpired(false, null);
}

// 另一个标签页完成 token 轮换后，localStorage 的 storage 事件会在本标签页触发。
// 立刻采纳新 token 并解除认证失效锁存，让旧标签页无需刷新即可自愈。
if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
  window.addEventListener('storage', (event) => {
    if (event.key !== WEBUI_TOKEN_STORAGE_KEY || !event.newValue) return;
    try {
      sessionStorage.setItem(WEBUI_TOKEN_STORAGE_KEY, event.newValue);
    } catch {
      /* ignore */
    }
    clearAuthExpired();
  });
  window.addEventListener('jeikcode:config-reloaded', () => {
    invalidateConfigCache();
  });
}

/** 用一个受保护请求确认并采纳新凭据（地址栏 token 只有在确认后才剥离）。 */
function confirmWebuiToken(value: string) {
  const token = value.trim();
  if (!token) return;
  persistWebuiToken(token);
  // 「不缓存」模式已在内存持有凭据，同样剥离 URL 上的 ?token=，刷新即清空。
  if (storedWebuiToken() === token || inMemoryWebuiToken === token) stripTokenFromAddressBar();
  clearAuthExpired();
}

function tokenFromAuthorization(value: string | null): string {
  const raw = (value ?? '').trim();
  if (!raw) return '';
  return raw.replace(/^bearer\s+/i, '').trim();
}

/** 除已拒绝的那个之外，本页还能尝试的其他凭据（按优先级）。 */
function tokenCandidates(rejected: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  const push = (raw: string) => {
    const token = raw.trim();
    if (!token || token === rejected || seen.has(token)) return;
    seen.add(token);
    out.push(token);
  };
  push(tokenFromUrl());
  push(storedWebuiToken());
  push(tokenFromDocumentCookie());
  return out;
}

function isPublicRequest(input: RequestInfo | URL): boolean {
  const raw = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
  try {
    return new URL(raw, 'http://localhost').pathname === '/health';
  } catch {
    return false;
  }
}

/**
 * 构造请求头。`bearer === undefined` 表示沿用当前凭据；传 `null` 表示本次
 * 不带 Bearer（只用 HttpOnly cookie 重新协商）；传字符串表示指定候选凭据。
 */
function buildHeaders(init: RequestInit, bearer?: string | null): Headers {
  const headers = new Headers(init.headers);
  if (!headers.has('X-JeikCode-Client')) headers.set('X-JeikCode-Client', 'webui');
  if (bearer === undefined) {
    if (!headers.has('Authorization')) {
      const token = currentWebuiToken();
      if (token) headers.set('Authorization', 'Bearer ' + token);
    }
  } else {
    headers.delete('Authorization');
    if (bearer) headers.set('Authorization', 'Bearer ' + bearer);
  }
  return headers;
}

async function sendWithToken(
  input: RequestInfo | URL,
  init: RequestInit,
  bearer: string | null,
): Promise<Response> {
  return fetch(input, { ...init, credentials: 'include', headers: buildHeaders(init, bearer) });
}

let recoveringUnauthorized = false;

/**
 * 401 自愈：绝不刷新页面（旧 token 仍会被存储回放，刷新只会无限循环）。
 *
 * 顺序：丢弃服务端刚拒绝的 token → 尝试其他已保存的候选 token（另一个
 * 标签页可能已经轮换成功）→ 最后用 HttpOnly cookie 重试一次。全部失败才
 * 锁存“认证失效”，交由 UI 让用户粘贴新访问链接/token。
 */
async function tryDesktopShellRecovery(
  input: RequestInfo | URL,
  init: RequestInit,
  rejectedToken: string,
  unauthorized: Response,
): Promise<{ handled: true; response: Response } | { handled: false; reason: AuthLockReason }> {
  if (!isDesktopShell()) return { handled: false, reason: null };
  const status = await getDesktopTrustedToken();
  if (!status) return { handled: false, reason: null };
  if (status.locked) {
    return {
      handled: false,
      reason: status.reason === 'external_change' ? 'external_change' : 'expired',
    };
  }
  const desktopToken = status.token?.trim() || '';
  if (!desktopToken || desktopToken === rejectedToken) {
    return { handled: false, reason: null };
  }
  const retry = await sendWithToken(input, init, desktopToken);
  if (retry.ok) {
    confirmWebuiToken(desktopToken);
    return { handled: true, response: retry };
  }
  if (retry.status !== 401) {
    return { handled: true, response: retry };
  }
  return { handled: false, reason: 'expired' };
}

async function recoverUnauthorized(
  input: RequestInfo | URL,
  init: RequestInit,
  rejectedToken: string,
  unauthorized: Response,
): Promise<Response> {
  if (authExpired || recoveringUnauthorized) return unauthorized;

  recoveringUnauthorized = true;
  try {
    if (rejectedToken) forgetWebuiToken(rejectedToken);

    for (const candidate of tokenCandidates(rejectedToken)) {
      const retry = await sendWithToken(input, init, candidate);
      if (retry.ok) {
        confirmWebuiToken(candidate);
        return retry;
      }
      if (retry.status !== 401) return retry;
      forgetWebuiToken(candidate);
    }

    // Cookie 是 `/?token=` 交接后由服务端写入的 HttpOnly 凭据。旧 Bearer 会
    // 在中间件里优先于 Cookie，把它遮蔽掉；去掉 Bearer 才能让新 Cookie 生效。
    // 原本就没带 Bearer 说明 Cookie 已经被试过，无需重复请求。
    if (!rejectedToken) {
      const desktop = await tryDesktopShellRecovery(input, init, rejectedToken, unauthorized);
      if (desktop.handled) return desktop.response;
      setAuthExpired(true, desktop.reason);
      return unauthorized;
    }
    const cookieRetry = await sendWithToken(input, init, null);
    if (cookieRetry.ok) {
      clearAuthExpired();
      return cookieRetry;
    }
    if (cookieRetry.status !== 401) return cookieRetry;

    const desktop = await tryDesktopShellRecovery(input, init, rejectedToken, unauthorized);
    if (desktop.handled) return desktop.response;
    setAuthExpired(true, desktop.reason);
    return unauthorized;
  } finally {
    recoveringUnauthorized = false;
  }
}

/**
 * 校验并采纳用户粘贴的访问链接 / token（401 遮罩使用）。
 * 校验请求本身必须先于持久化，避免把错误 token 写进共享存储污染其他标签页。
 */
export async function applyWebuiToken(raw: string): Promise<void> {
  const token = parseTokenInput(raw);
  if (!token) throw new Error('empty token');
  const resp = await fetch('/config', {
    credentials: 'include',
    headers: {
      'X-JeikCode-Client': 'webui',
      Authorization: 'Bearer ' + token,
    },
  });
  if (resp.status === 401 || resp.status === 403) throw new Error('invalid token');
  if (!resp.ok) throw new Error(`HTTP ${resp.status}`);

  // 桌面壳验证通过后同步持久化信任哈希，解除重启锁定并恢复免 TTL 自动续期。
  if (isDesktopShell()) {
    await commitDesktopTokenTrust(token);
  }
  // 清掉所有被拒绝的旧值，再写入已验证的新 token（两端存储都覆盖）。
  clearPersistedWebuiToken();
  persistWebuiToken(token);
  if (storedWebuiToken() === token || inMemoryWebuiToken === token) {
    stripTokenFromAddressBar();
  } else {
    // 存储被禁用（隐私模式 / 受限 WebView）：把已验证的 token 留在地址栏，
    // 否则随后的整页重载会丢失凭据并再次 401。
    setTokenInAddressBar(token);
  }
  clearAuthExpired();
}

/** 接受裸 token、完整 `/?token=…` 链接或 `?token=…` 查询串。 */
function parseTokenInput(raw: string): string {
  const text = raw.trim();
  if (!text) return '';
  try {
    const url = new URL(text);
    return (url.searchParams.get('token') ?? '').trim();
  } catch {
    /* not an absolute URL */
  }
  if (text.includes('token=')) {
    try {
      return (new URLSearchParams(text.replace(/^\?/, '')).get('token') ?? '').trim();
    } catch {
      /* not a query string */
    }
  }
  return text;
}

const DEFAULT_API_TIMEOUT_MS = 15_000;
const inFlightGets = new Map<string, Promise<Response>>();
const projectSessionsEtagCache = new Map<
  string,
  { etag: string; rows: SessionMetaWithProject[] }
>();

/** Short-lived GET cache for bootstrap/sidebar metadata. Event-driven state
 *  (activity, config_reload, session mutations) remains authoritative; this
 *  only absorbs duplicate mount effects and rapid tab/session switches. */
const getCache = new Map<string, { expiresAt: number; response: Response }>();

function getCacheTtlMs(input: RequestInfo | URL): number {
  const path = requestPathname(input);
  if (path === '/api/bootstrap') return 2_000;
  if (path === '/projects/sidebar') return 3_000;
  if (path === '/projects') return 5_000;
  if (path === '/sessions') return 3_000;
  if (path === '/models') return 30_000;
  if (path === '/health') return 5_000;
  if (path === '/config') return 10_000;
  if (path === '/capabilities' || path === '/mcp/status') return 5_000;
  if (path === '/runtime/sessions') return 3_000;
  // /chat/runtime、/chat/active、/chat/queue 是权威状态接口，绝不能返回陈旧缓存（仍由 inFlightGets 合并同帧并发请求）。
  if (/^\/projects\/[^/]+\/sessions$/.test(path)) return 10_000;
  return 0;
}

/** Invalidate cached GETs after a mutation or an authoritative event. */
const CONFIG_MUTATION_PREFIXES = [
  '/providers',
  '/provider-accounts',
  '/provider-catalog',
  '/provider-setup',
  '/provider-endpoints',
  '/config',
  '/api/config',
  '/chat/provider',
  '/chat/reasoning_effort',
];

export function invalidateCapabilitiesCache(): void {
  for (const key of [...getCache.keys()]) {
    if (
      key.includes('/capabilities') ||
      key.includes('/mcp') ||
      key.includes('/skills') ||
      key.includes('/prompts')
    ) {
      getCache.delete(key);
    }
  }
}

export function invalidateApiGetCache(mutatedPath?: string): void {
  const isChatSubMutation =
    Boolean(mutatedPath) &&
    (mutatedPath === '/chat' ||
      mutatedPath!.startsWith('/chat/')) &&
    mutatedPath !== '/chat/stop';
  for (const key of [...getCache.keys()]) {
    if (isChatSubMutation) {
      // Routine chat/queue/steer mutations must not blow away the project session
      // list TTL or ETag cache on every turn event.
      if (key.includes('/chat')) {
        getCache.delete(key);
      }
    } else if (key.includes('/projects') || key.includes('/sessions') || key.includes('/chat')) {
      getCache.delete(key);
    }
  }
  if (!isChatSubMutation) {
    projectSessionsEtagCache.clear();
  }
  if (
    mutatedPath &&
    CONFIG_MUTATION_PREFIXES.some(
      (prefix) => mutatedPath === prefix || mutatedPath.startsWith(`${prefix}/`),
    )
  ) {
    invalidateConfigCache();
  }
}

function requestUrlString(input: RequestInfo | URL): string {
  return typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
}

function requestPathname(input: RequestInfo | URL): string {
  const raw = requestUrlString(input);
  try {
    return new URL(raw, 'http://localhost').pathname;
  } catch {
    return raw.split('?')[0] ?? raw;
  }
}

/**
 * 解析各接口的自动超时时长（毫秒）。返回 `0` 表示不启用前端自动超时中止。
 * `/fs/pick_dir` 会阻塞等待用户在系统原生目录对话框中完成选择，绝不能按普通 RPC 15 秒超时掐断，
 * 否则原生弹窗尚未关闭时前端就会误判失败并叠弹出网页版目录浏览器。
 */
export function resolveAutoTimeoutMs(input: RequestInfo | URL): number {
  const path = requestPathname(input);
  if (
    path === '/events' ||
    path === '/chat' ||
    path === '/chat/watch' ||
    path === '/files/upload' ||
    path === '/fs/pick_dir' ||
    path === '/api/update/execute' ||
    path === '/api/remote-access' ||
    path.startsWith('/api/git/')
  ) {
    return 0;
  }
  if (path === '/chat/stop' || path.startsWith('/api/update/') || path === '/api/notifications/body') {
    return 30_000;
  }
  return DEFAULT_API_TIMEOUT_MS;
}

function canDedupeGetRequest(input: RequestInfo | URL, init: RequestInit): boolean {
  const method = (init.method ?? 'GET').toUpperCase();
  if (method !== 'GET' || init.signal) return false;
  const path = requestPathname(input);
  return path !== '/events' && path !== '/chat/watch' && !path.startsWith('/terminal/ws');
}

function cloneResponseSafe(resp: Response): Response {
  return typeof resp.clone === 'function' ? resp.clone() : resp;
}

/**
 * Same-origin fetch that always includes cookies (HttpOnly token handoff)
 * and merges auth headers. Remote LAN clients need both cookie + Bearer.
 */
async function executeApiFetch(input: RequestInfo | URL, init: RequestInit = {}): Promise<Response> {
  const headers = buildHeaders(init);
  const sentToken = tokenFromAuthorization(headers.get('Authorization'));
  const timeoutMs = !init.signal && typeof AbortController === 'function' ? resolveAutoTimeoutMs(input) : 0;
  const timeoutCtrl = timeoutMs > 0 ? new AbortController() : null;
  let timedOut = false;
  let timeoutId: ReturnType<typeof setTimeout> | null = null;
  if (timeoutCtrl) {
    timeoutId = setTimeout(() => {
      timedOut = true;
      timeoutCtrl.abort();
    }, timeoutMs);
    if (typeof (timeoutId as any).unref === 'function') {
      (timeoutId as any).unref();
    }
  }

  try {
    const fetchInit: RequestInit = {
      ...init,
      credentials: 'include',
      headers,
      ...(timeoutCtrl ? { signal: timeoutCtrl.signal } : {}),
    };
    const resp = await fetch(input, fetchInit);
    if (timeoutId !== null) {
      clearTimeout(timeoutId);
      timeoutId = null;
    }
    if (resp.status === 401) {
      console.warn('[API] 401 Unauthorized: 访问凭据无效或已失效', input);
      return await recoverUnauthorized(input, init, sentToken, resp);
    }
    if (resp.ok && !isPublicRequest(input)) {
      if (sentToken) {
        // 用受保护端点的成功响应确认该凭据，再写入存储/剥离地址栏 token。
        confirmWebuiToken(sentToken);
      } else {
        // 无 Bearer 也能成功（Cookie 生效或已切到免 token 模式）：解除认证门。
        clearAuthExpired();
      }
    }
    return resp;
  } catch (err: any) {
    if (timedOut) {
      throw new Error(`请求超时 (${Math.round(timeoutMs / 1000)}s)，请检查宿主机服务状态后重试`);
    }
    const isNetworkErr = err instanceof TypeError && (
      err.message.includes('fetch') ||
      err.message.includes('network') ||
      err.message.includes('Failed')
    );
    if (isNetworkErr) {
      throw new Error('连接宿主机后端失败 (Failed to fetch)，请检查网络连接或宿主机服务状态');
    }
    throw err;
  } finally {
    if (timeoutId !== null) clearTimeout(timeoutId);
  }
}

async function apiFetch(input: RequestInfo | URL, init: RequestInit = {}): Promise<Response> {
  if (!canDedupeGetRequest(input, init)) {
    const res = await executeApiFetch(input, init);
    if ((init.method ?? 'GET').toUpperCase() !== 'GET' && res.ok) {
      // `seen` only clears a badge; it does not change the session list.
      // Invalidating on every session switch would defeat the short TTL cache.
      const pathname = requestPathname(input);
      if (!pathname.endsWith('/seen')) invalidateApiGetCache(pathname);
    }
    return res;
  }
  const headers = buildHeaders(init);
  const key = `${requestUrlString(input)}|${headers.get('Authorization') ?? ''}|${headers.get('If-None-Match') ?? ''}`;
  const ttl = getCacheTtlMs(input);
  if (ttl > 0) {
    const cached = getCache.get(key);
    if (cached && cached.expiresAt > Date.now()) return cloneResponseSafe(cached.response);
    if (cached) getCache.delete(key);
  }
  const existing = inFlightGets.get(key);
  if (existing) {
    const shared = await existing;
    return cloneResponseSafe(shared);
  }
  const pending = executeApiFetch(input, init).finally(() => {
    inFlightGets.delete(key);
  });
  inFlightGets.set(key, pending);
  const res = await pending;
  if (ttl > 0 && res.ok && res.status === 200) {
    getCache.set(key, { expiresAt: Date.now() + ttl, response: cloneResponseSafe(res) });
  }
  return cloneResponseSafe(res);
}

/** Current session token (URL bootstrap or session/localStorage). */
export function getToken(): string {
  return currentWebuiToken();
}

/** Parse a JSON API body. Empty 401/500 bodies used to surface as
 *  `Failed to execute 'json' on 'Response': Unexpected end of JSON input`. */
async function readApiJson<T>(resp: Response): Promise<T> {
  const text = await resp.text();
  if (!resp.ok) {
    let detail = '';
    if (text) {
      try {
        const err = JSON.parse(text) as { error?: unknown };
        if (typeof err.error === 'string' && err.error.trim()) detail = err.error;
      } catch {
        /* ignore */
      }
    }
    if (!detail) {
      detail =
        resp.status === 401
          ? 'Unauthorized: missing or invalid access token'
          : `HTTP ${resp.status}`;
    }
    throw new Error(detail);
  }
  if (!text) throw new Error('empty response');
  try {
    return JSON.parse(text) as T;
  } catch (e) {
    throw new Error(e instanceof Error ? e.message : 'invalid JSON');
  }
}

export interface HealthInfo {
  status: string;
  version: string;
  service: string;
  binary_hash?: string;
  instance_id?: string;
  perf_trace_enabled?: boolean;
}

/** Public GET /health — version matches the running binary (CARGO_PKG_VERSION). */
export async function getHealth(): Promise<HealthInfo> {
  const resp = await apiFetch('/health');
  if (!resp.ok) throw new Error(`health failed: ${resp.status}`);
  return resp.json() as Promise<HealthInfo>;
}

/**
 * 断点续传游标：live 与 replay 帧都带同一个 session 级 `seq`；`replay`
 * 只说明送达路径（live append / replay replace）。
 *
 * 前端把收到的最大 seq 存起来，重连时当作 `after_seq` 带回去，服务器只补之后的
 * 帧 —— 收到的每一帧都是新的，不再需要靠内容猜「这条画过没有」。
 */
export interface SeqTaggedFrame {
  seq?: number;
  /** Server epoch-ms cast with the frame. Drives the shared `cost` stopwatch
   *  clock offset so skewed browser clocks show the same elapsed time. */
  server_ts?: number;
  /** True only for frames read from the turn replay snapshot; live frames use
   *  the same seq but append instead of replacing. Absent on old daemons, where
   *  seq presence is the fallback replay marker. */
  replay?: boolean;
}

export type NoticeKind =
  | 'retry'
  | 'timeout'
  | 'rate_limit'
  | 'compaction'
  | 'truncation'
  | 'command'
  | 'error'
  | 'warning';

export type NoticeSeverity = 'info' | 'warning' | 'error';

export type NoticeStatus = 'active' | 'settled';

export interface MessageNoticeInfo {
  event_id?: string;
  part_id?: string;
  anchor_message_id?: string;
  anchor_part_id?: string;
  notice_kind?: NoticeKind;
  revision?: number;
  severity?: NoticeSeverity;
  status?: NoticeStatus;
}

export type TaskKind = 'promoted_foreground' | 'detached_service' | 'user_handoff';

export type SystemEventKind =
  | 'task_completed'
  | 'task_failed'
  | 'user_terminated'
  | 'external_killed'
  | 'hard_timeout'
  | 'hard_timeout_warning'
  | 'daemon_restarted'
  | 'progress_pulse'
  | 'task_update';

export interface SystemEventTaskRef {
  task_id: string;
  kind: TaskKind;
  command: string;
  pty?: boolean;
  exit_code?: number;
  duration_secs: number;
  log_path?: string;
  error_snippet?: string;
  progress_summary?: string;
  owner?: 'agent' | 'user' | string;
  reason_code?: string;
  reason_detail?: string;
}

export interface SystemEventMeta {
  kind: SystemEventKind;
  tasks: SystemEventTaskRef[];
}

export interface TaskView {
  task_id: string;
  kind: TaskKind;
  pid: number;
  command: string;
  uptime_secs: number;
  log_path: string;
  hard_limit_secs: number;
  started_at_ms: number;
  pty?: boolean;
  input_owner?: 'agent' | 'user';
}

export interface SessionTasksResponse {
  tasks: TaskView[];
  configured_max_timeout_secs: number;
  server_now_ms: number;
  /** 前台转后台任务的下一次梯度脉冲时间（服务端 epoch ms）。 */
  next_pulse_at_ms?: number;
  /** 当前梯度脉冲步长（秒），用于沙漏进度。 */
  pulse_interval_secs?: number;
}

export interface TaskLogResponse {
  task_id: string;
  session_id: string;
  log_path: string;
  lines: string[];
  total_lines: number;
  next_after_line: number;
  trailing_line?: string | null;
  running: boolean;
  input_owner?: 'agent' | 'user';
  owner_epoch?: number;
}

export interface TaskKillResponse {
  ok: boolean;
  task_id: string;
  session_id: string;
  killed: number;
}

export type SSEEvent =
  | { type: 'runtime_info'; provider: string; model: string }
  | { type: 'session_assigned'; session_id: string }
  /** `after_seq = -1`（新会话）的握手帧：不补发，只告知起始游标。 */
  | { type: 'session_start'; session_id?: string; cursor: number; caps?: string[] }
  | { type: 'user'; content: string; display_text?: string; internal?: boolean; editable?: boolean; session_id?: string; created_at?: number; message_id?: string; order?: number; turn_ordinal?: number; client_input_id?: string; images?: ImageData[] }
  | { type: 'user_identified'; message_id: string; turn_ordinal?: number }
  | { type: 'text'; content: string; message_id?: string; part_id?: string; part_seq?: number; part_rev?: number }
  | { type: 'reasoning'; content: string; message_id?: string; part_id?: string; part_seq?: number; part_rev?: number }
  | { type: 'tool_start'; id: string; name: string; arguments: unknown; message_id?: string }
  | { type: 'tool_output'; id?: string; chunk: string }
  | { type: 'tool_progress'; id: string; progress: string }
  /** Tool batch started (all complete calls in this assistant round are about to execute). */
  | { type: 'tool_batch'; calls: Array<{ id: string; name: string }> }
  /** Display-only throttled progress while a model streams tool-call arguments. Never persisted. */
  | {
      type: 'tool_call_streaming';
      index: number;
      id?: string;
      name?: string;
      arg_chars: number;
      hint?: string;
      message_id?: string;
    }
  /** 工具执行已返回（权威结果帧仍按发射顺序排队）。客户端用它先把行状态落定，
   *  避免同一并发批次里耗时长工具未完成时，短工具陪着一起“运行中”。 */
  | { type: 'tool_finished'; id: string; success: boolean; output?: string }
  /** Observability-only timing frame: live `cost` anchor + frozen `switch` gap.
   *  Never part of the model context. */
  | {
      type: 'tool_timing';
      id: string;
      name: string;
      status: 'running' | 'done' | 'error' | 'incomplete' | 'promoted' | 'detached';
      started_at: number;
      finished_at?: number;
      duration_ms?: number;
      switch_ms?: number;
      task_id?: string;
      background_kind?: TaskKind;
    }
  /** Display-only marker: a queued runtime model switch applied at this
   *  assistant round boundary. Never part of the model context. */
  | {
      type: 'model_switch';
      provider: string;
      model: string;
      reasoning_effort?: string | null;
      message_id: string;
      requested_at: number;
      applied_at: number;
    }
  | {
      type: 'tool_result';
      id: string;
      name: string;
      arguments?: string;
      output: string;
      success: boolean;
      duration_ms: number;
      task_id?: string;
      background_kind?: TaskKind;
    }
  | { type: 'model_request_started'; request_id: number }
  | { type: 'model_first_token'; request_id: number; message_id: string; ttft_ms: number }
  | { type: 'model_perf_update'; request_id: number; message_id: string; ttft_ms: number; tps: number }
  | { type: 'tokens'; prompt: number; completion: number; total: number; cached?: number; cached_estimated?: boolean; reasoning?: number; turn_id?: number; request_id?: number; message_id?: string; ttft_ms?: number; output_tps?: number }
  | {
      type: 'context_breakdown';
      prompt: number;
      system_prompt: number;
      user_prompt: number;
      skills_prompt?: number;
      mcp_prompt?: number;
      tool_defs: number;
      user_request: number;
      model_output: number;
      tool_result: number;
      cold_summary: number;
      other: number;
      request_id?: number;
    }
  | { type: 'permission_request'; session_id: string; approval_id: string; tool_name: string; reason: string; call_id: string; arguments: unknown }
  | UserInputRequestEvent
  | { type: 'user_input_resolved'; request_id: number }
  | { type: 'steered'; count: number; inputs: { text: string; display_text?: string; images?: ImageData[]; message_id?: string }[]; client_input_ids?: Array<string | null>; timestamps?: Array<number | null>; anchor_message_id?: string }
  | {
      type: 'done';
      tokens: unknown;
      tool_calls: unknown;
      session_id: string;
      stop_reason?: string;
      message?: string;
      message_id?: string;
      operation_id?: string;
      explained_by_event_id?: string;
      /** Full agent-loop wall-clock duration from the authoritative terminal. */
      elapsed_ms?: number;
      server_ts?: number;
    }
  | { type: 'stopped'; session_id?: string; operation_id?: string }
  | { type: 'error'; message: string; message_id?: string; operation_id?: string; event_id?: string }
  /** 连上来的第一帧权威运行状态：不靠 replay/轮询收尾。 */
  | { type: 'state'; running: boolean; stop_reason?: string; message?: string; server_ts?: number }
  | { type: 'resync'; session_id?: string; skipped?: number }
  | { type: 'warning'; message: string; message_id?: string; /** Live path: committed compaction's post-context tokens. */ tokens_after?: number }
  /** Committed compaction: update the context meter immediately (no usage follows). */
  | { type: 'context_compacted'; session_id?: string; tokens: number }
  /** 已落盘的显示通知（如手动压缩边界）：带显示日志的权威 `id`/`display_seq`，
   *  各端按同一序号摆成独立 system 行。 */
  | { type: 'display_notice'; session_id?: string; id: string; display_seq: number; text: string; created_at?: number }
  | {
      type: 'system_notice';
      session_id?: string;
      event_id: string;
      part_id: string;
      kind: NoticeKind;
      severity: NoticeSeverity;
      status: NoticeStatus;
      revision: number;
      text: string;
      anchor_message_id?: string;
      anchor_part_id?: string;
      created_at?: number;
    }
  | { type: 'persistence_warning'; message: string }
  | {
      type: 'rate_limited';
      reset_at_display: string;
      reset_label: string;
      secs_until_reset: number | null;
      auto_resuming: boolean;
      server_message?: string | null;
      message_id?: string;
      event_id?: string;
    }
  // Artifact events: the daemon's ArtifactDetector strips fenced code blocks from
  // TextDelta and emits them as separate artifact_start / artifact_content / artifact_end
  // events (see ArtifactDetector in crates/jeikcode-daemon/src/lib.rs). Without handling
  // these, code block content is silently lost in the WebUI while the TUI sees it fine.
  | { type: 'artifact_start'; id: string; artifact_type: string; language?: string | null; title?: string | null; fence_len?: number | null }
  | { type: 'artifact_content'; id: string; content: string }
  | { type: 'artifact_end'; id: string }
  | { type: 'session_renamed'; session_id: string; name: string }
  | { type: 'session_status'; session_id?: string; status: string }
  | { type: 'command_output'; text: string }
  /** 本会话待发卡片队列的权威全量快照（`push_to_session_queue` 等带内来源）。 */
  | { type: 'queue_updated'; session_id: string; items: QueuedMessageApiItem[]; revision?: number }
  /** 跨端待处理转向（registry 回放 / live 视图同步）。 */
  | { type: 'steer_pending'; text: string; display_text?: string; client_input_id?: string }
  | { type: 'steer_cancelled'; text?: string; client_input_id?: string }
  | {
      type: 'visible_system_event';
      message_id: string;
      text: string;
      system_event: SystemEventMeta;
      turn_root_message_id?: string;
      created_at_ms?: number;
    }
  | SessionMutationEvent;

export interface ModelInfo {
  /** Selection id / 模型别名（配置键）。 */
  provider: string;
  /** 可选展示名（跨账号同名模型在界面保留一致名称，底层通过 selection id 绑定账号）。 */
  display_name?: string | null;
  /** Wire model id（上游模型 ID）。 */
  model: string;
  /** 所属提供商账号 id。 */
  account?: string;
  provider_type: string;
  is_default: boolean;
  /** Whether this model accepts reasoning_effort control. */
  effort_applicable: boolean;
  /** Current effort: 'low' | 'medium' | 'high' | 'xhigh' | 'max' | null (model default). */
  reasoning_effort: string | null;
  /** Available reasoning effort levels for this model. */
  reasoning_levels?: string[];
  /** Whether this is a reasoning model. */
  reasoning_model?: boolean | null;
  /** Model-level thinking history policy. */
  reasoning_history?: 'include' | 'exclude' | null;
  supports_vision?: boolean | null;
  supports_video?: boolean | null;
  supports_audio?: boolean | null;
  supports_rich_media?: boolean | null;
  context_window?: number;
  /** Configured thinking budget in tokens, if any. */
  thinking_budget?: number | null;
  /** Configured max output tokens, if any. */
  max_tokens?: number | null;
  /** Last active timestamp (ms epoch), if recorded. */
  last_used_at?: number | null;
  /** Added/created timestamp (ms epoch), if recorded. */
  created_at?: number | null;
  /** Cumulative usage count, if recorded. */
  use_count?: number | null;
}

export interface SessionRequestParams {
  model: string;
  context_window: number;
  reasoning_history: 'include' | 'exclude';
  context_window_source: 'session' | 'model';
  reasoning_history_source: 'session' | 'model';
}

export async function getSessionRequestParams(
  sessionId: string,
  provider?: string,
): Promise<SessionRequestParams | Record<string, SessionRequestParams>> {
  const query = new URLSearchParams({ session_id: sessionId });
  if (provider) query.set('provider', provider);
  const response = await apiFetch(`/chat/session_request_params?${query.toString()}`, {
    headers: authHeaders(),
  });
  if (!response.ok) throw new Error(`get session request params failed: ${response.status}`);
  const body = await response.json() as {
    ok?: boolean;
    request_params: SessionRequestParams | Record<string, SessionRequestParams>;
    error?: string;
  };
  if (body.ok === false) throw new Error(body.error ?? 'get session request params failed');
  return body.request_params;
}

export interface SessionRequestParamsPatch {
  context_window?: number;
  reasoning_history?: 'include' | 'exclude';
  clear_context_window?: boolean;
  clear_reasoning_history?: boolean;
}

export interface SessionRequestParamSeed {
  context_window?: number;
  reasoning_history?: 'include' | 'exclude';
}

export async function patchSessionRequestParams(
  sessionId: string,
  provider: string,
  patch: SessionRequestParamsPatch,
): Promise<{ request_params: SessionRequestParams; queued?: boolean; deferred?: boolean }> {
  const response = await apiFetch('/chat/session_request_params', {
    method: 'PATCH',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ session_id: sessionId, provider, ...patch }),
  });
  const body = await response.json() as {
    ok?: boolean;
    request_params: SessionRequestParams;
    queued?: boolean;
    deferred?: boolean;
    error?: string;
  };
  if (!response.ok || body.ok === false) {
    throw new Error(body.error ?? `patch session request params failed: ${response.status}`);
  }
  return body;
}

export async function getModels(): Promise<ModelInfo[]> {
  const r = await apiFetch('/models', { headers: authHeaders() });
  if (!r.ok) throw new Error(`list models failed: ${r.status}`);
  const body: unknown = await r.json();
  if (!Array.isArray(body)) throw new Error('list models returned an invalid payload');
  return body as ModelInfo[];
}

/** A base64-encoded image attachment (no data-URL prefix). */
export interface ImageData {
  media_type: string;
  data: string;
}

export interface SessionMutationEvent {
  type: 'session_mutation';
  session_id: string;
  revision: number;
  action: 'patch' | 'delete' | 'truncate';
  message_id?: string;
  source_index?: number;
  text?: string;
  images?: ImageData[];
  delete_turn?: boolean;
  truncate_after?: boolean;
  target_index?: number;
  target_message_id?: string;
  ts?: number;
}

export interface ContextReference { project_hash: string; session_id?: string }

export interface StreamChatBody {
  context_references?: ContextReference[];
  message: string;
  session_id?: string;
  request_id?: string;
  working_dir?: string;
  provider?: string;
  images?: ImageData[];
  approval_mode?: ApprovalMode;
  session_request_params?: Record<string, SessionRequestParamSeed>;
  /** 落地页新建会话首轮携带的思考强度（仅写入新会话 meta，不改写 provider 全局默认）。 */
  reasoning_effort?: string | null;
  /** 落地页新建会话首轮携带的思考预算（配合 reasoning_effort 使用）。 */
  thinking_budget?: number | null;
}

export interface PromptAck {
  status: 'admitted' | string;
  operation_id: string;
  session_id: string;
}

/**
 * Stateless prompt submission (OpenCode Single Event Bus architecture).
 * Submits the prompt to the backend engine and returns immediately with 202 Accepted.
 * The client does NOT read the stream from the response; all events (user, reasoning,
 * text, tools, steer, terminal) are broadcast exclusively over the single event bus
 * (`watchChatSession`).
 */
export async function postChatPrompt(
  body: StreamChatBody,
  signal?: AbortSignal,
): Promise<PromptAck> {
  const resp = await apiFetch('/chat', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'Accept': 'application/json',
      ...authHeaders(),
    },
    body: JSON.stringify(body),
    signal,
  });

  if (!resp.ok) {
    let errText = '';
    let errCode = '';
    try {
      const errJson = await resp.json();
      errText = errJson.error || errJson.message || '';
      errCode = errJson.code || '';
    } catch {}
    const err = new Error(errText || `HTTP ${resp.status} ${resp.statusText}`);
    (err as any).status = resp.status;
    (err as any).code = errCode;
    throw err;
  }

  try {
    return (await resp.json()) as PromptAck;
  } catch {
    return { status: 'admitted', operation_id: '', session_id: body.session_id || '' };
  }
}

export interface StopChatResult {
  success: boolean;
  /**
   * 权威释放结论：目标槽位已确认空闲，调用方可以紧接着投递一个新回合。
   * 旧版 daemon 缺该字段时按 true 兼容处理（保持旧行为）。
   */
  released: boolean;
  /** Daemon 原文。`was not running` 表示这条别名本来就没占槽。 */
  message?: string;
}

/**
 * Stop the running turn of a session (or of a raw request alias).
 *
 * `released` is the daemon's verdict — not a guess: the compat registry slot is
 * free and no native-runtime turn still occupies the session. "Send now" only
 * delivers after `released`, which is what removes the 409-then-requeue flash.
 */
export async function stopChat(requestId: string): Promise<StopChatResult> {
  const resp = await apiFetch('/chat/stop', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ session_id: requestId }),
  });
  if (!resp.ok) throw new Error(`stop chat failed: ${resp.status}`);
  try {
    const body = (await resp.json()) as Partial<StopChatResult>;
    return {
      success: body.success !== false,
      released: body.released !== false,
      message: typeof body.message === 'string' ? body.message : '',
    };
  } catch {
    // Older daemons answered without a body field set; keep the optimistic
    // contract so a stale binary cannot wedge send-now into never delivering.
    return { success: true, released: true };
  }
}

/** Durably reserve the steer intent + steering queue card on the server. */
export async function admitChatSteer(
  sessionId: string,
  message: string,
  images?: ImageData[],
  clientInputId?: string,
  createdAt?: number,
  approvalMode?: ApprovalMode,
  contextReferences?: ContextReference[],
  referenceLabels?: (ContextReference & { label: string })[],
): Promise<void> {
  await postChatSteerEndpoint(
    '/chat/steer/admit',
    sessionId,
    message,
    images,
    clientInputId,
    createdAt,
    approvalMode,
    contextReferences,
    referenceLabels,
  );
}

/** Fold a queued follow-up into the running `/chat` turn at the next step (or preempt immediately when `urgent`). */
export async function postChatSteer(
  sessionId: string,
  message: string,
  images?: ImageData[],
  clientInputId?: string,
  createdAt?: number,
  approvalMode?: ApprovalMode,
  contextReferences?: ContextReference[],
  referenceLabels?: (ContextReference & { label: string })[],
  urgent?: boolean,
): Promise<void> {
  await postChatSteerEndpoint(
    '/chat/steer',
    sessionId,
    message,
    images,
    clientInputId,
    createdAt,
    approvalMode,
    contextReferences,
    referenceLabels,
    urgent,
  );
}

async function postChatSteerEndpoint(
  path: '/chat/steer' | '/chat/steer/admit',
  sessionId: string,
  message: string,
  images?: ImageData[],
  clientInputId?: string,
  createdAt?: number,
  approvalMode?: ApprovalMode,
  contextReferences?: ContextReference[],
  referenceLabels?: (ContextReference & { label: string })[],
  urgent?: boolean,
): Promise<void> {
  const resp = await apiFetch(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      session_id: sessionId,
      message,
      ...(images && images.length ? { images } : {}),
      ...(contextReferences && contextReferences.length
        ? { context_references: contextReferences }
        : {}),
      ...(referenceLabels && referenceLabels.length
        ? { reference_labels: referenceLabels }
        : {}),
      ...(clientInputId ? { client_input_id: clientInputId } : {}),
      ...(createdAt ? { created_at: createdAt } : {}),
      ...(approvalMode ? { approval_mode: approvalMode } : {}),
      ...(urgent ? { urgent: true } : {}),
    }),
  });
  let body: { accepted?: boolean; error?: string } = {};
  try {
    body = await resp.json();
  } catch {
    body = {};
  }
  if (!resp.ok || body.accepted === false) {
    throw new Error(body.error || `steer failed: ${resp.status}`);
  }
}

/** Cancel a pending steer that was queued into the running turn before it gets folded. */
export async function cancelChatSteer(
  sessionId: string,
  message?: string,
  clientInputId?: string,
): Promise<void> {
  const resp = await apiFetch('/chat/steer/cancel', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      session_id: sessionId,
      ...(message ? { message } : {}),
      ...(clientInputId ? { client_input_id: clientInputId } : {}),
    }),
  }).catch(() => null);
  if (!resp || !resp.ok) {
    // Fallback: also try DELETE /chat/steer
    await apiFetch('/chat/steer', {
      method: 'DELETE',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify({
        session_id: sessionId,
        ...(message ? { message } : {}),
      }),
    }).catch(() => {});
  }
}

export interface ShellOpenError extends Error {
  unavailable?: boolean;
}

async function postShellPath(endpoint: '/fs/reveal' | '/fs/open', path: string, cwd?: string): Promise<any> {
  const resp = await apiFetch(endpoint, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ path, cwd }),
  });
  if (!resp.ok) {
    const body = await resp.json().catch(() => ({}));
    const err = new Error((body as any).error || `HTTP ${resp.status}`) as ShellOpenError;
    if ((body as any).unavailable) err.unavailable = true;
    throw err;
  }
  return resp.json();
}

export async function revealInFileExplorer(path: string, cwd?: string): Promise<{ success: boolean; is_dir?: boolean }> {
  return postShellPath('/fs/reveal', path, cwd);
}

/**
 * 统一的资源管理器定位入口：仅在本机回环且服务端具备图形桌面环境时呼起；
 * 异地 WebUI、SSH 隧道或无图形环境自动回退到前端预览逻辑。
 */
export async function revealInFileExplorerWithFallback(opts: {
  isLoopback: boolean;
  path: string;
  cwd?: string;
  onRevealed?: () => void;
  onFallback: () => void;
  onError?: (error: unknown) => void;
  reveal?: (path: string, cwd?: string) => Promise<{ success: boolean; is_dir?: boolean }>;
}): Promise<void> {
  if (!opts.isLoopback) {
    opts.onFallback();
    return;
  }
  try {
    await (opts.reveal ?? revealInFileExplorer)(opts.path, opts.cwd);
    opts.onRevealed?.();
  } catch (err: any) {
    if (err?.unavailable) {
      opts.onFallback();
      return;
    }
    if (opts.onError) {
      opts.onError(err);
    }
  }
}

export async function openFileWithOs(path: string, cwd?: string): Promise<{ success: boolean }> {
  return postShellPath('/fs/open', path, cwd);
}

export function getFsRawUrl(filePath: string): string {
  return `/fs/raw?path=${encodeURIComponent(filePath)}`;
}

export interface QueuedMessageApiItem {
  id: number | string;
  /** Stable client correlation id: the atomic queue-claim key and the eventual
   *  prompt id. Minted when the card is created; absent on legacy cards. */
  client_input_id?: string;
  text: string;
  context_references?: ContextReference[];
  reference_labels?: (ContextReference & { label: string })[];
  images?: ImageData[];
  kind: 'queue' | 'steering' | 'steer';
  approval_mode?: ApprovalMode;
  /** 卡片创建时间（epoch ms）：跨端 / 刷新恢复保留原始排队时间。 */
  createdAt?: number;
  /** 立即发送已画上气泡、但当时投递被退回：drain 必须照发。 */
  forceSend?: boolean;
}

export interface ChatQueueSnapshot {
  revision: number;
  items: QueuedMessageApiItem[];
}

export async function getChatQueue(sessionId: string): Promise<ChatQueueSnapshot> {
  const resp = await apiFetch(`/chat/queue?session_id=${encodeURIComponent(sessionId)}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) return { revision: 0, items: [] };
  try {
    const data = await resp.json();
    // New daemons return `{ revision, items }`; accept the legacy bare array too.
    if (Array.isArray(data)) return { revision: 0, items: data };
    return {
      revision: typeof data?.revision === 'number' ? data.revision : 0,
      items: Array.isArray(data?.items) ? data.items : [],
    };
  } catch {
    return { revision: 0, items: [] };
  }
}

export async function saveChatQueue(
  sessionId: string,
  items: QueuedMessageApiItem[],
  baseRevision?: number,
): Promise<{ revision: number; conflict: boolean; items?: QueuedMessageApiItem[] }> {
  const resp = await apiFetch('/chat/queue', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      session_id: sessionId,
      items,
      ...(typeof baseRevision === 'number' ? { base_revision: baseRevision } : {}),
    }),
  }).catch(() => null);
  if (!resp) return { revision: baseRevision ?? 0, conflict: false };
  const data = await resp.json().catch(() => null);
  if (resp.status === 409) {
    return {
      revision: typeof data?.revision === 'number' ? data.revision : 0,
      conflict: true,
      items: Array.isArray(data?.items) ? data.items : [],
    };
  }
  return {
    revision: typeof data?.revision === 'number' ? data.revision : (baseRevision ?? 0),
    conflict: false,
  };
}

/** Atomically take ownership of one queued card. Exactly one tab can win. */
export async function claimChatQueue(
  sessionId: string,
  clientInputId: string,
  item?: QueuedMessageApiItem,
): Promise<boolean> {
  const resp = await apiFetch('/chat/queue/claim', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      session_id: sessionId,
      client_input_id: clientInputId,
      ...(item ? { item } : {}),
    }),
  });
  if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
  const data = (await resp.json().catch(() => ({}))) as { claimed?: boolean };
  return data.claimed === true;
}

/** Return a claim when delivery failed; the card is restored for a later drain. */
export async function releaseChatQueue(
  sessionId: string,
  clientInputId: string,
  item?: QueuedMessageApiItem,
): Promise<void> {
  await apiFetch('/chat/queue/release', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      session_id: sessionId,
      client_input_id: clientInputId,
      ...(item ? { item } : {}),
    }),
  }).catch(() => {});
}

export interface RuntimeSessionInfo {
  session_id: string;
  working_dir: string;
  activity: string;
  last_terminal?: string | null;
  terminal_seq?: number;
}

function cleanWorkingDirField(value: unknown): string {
  return typeof value === 'string' ? stripExtendedPathPrefix(value) : '';
}

function normalizeProjectInfo(p: ProjectInfo): ProjectInfo {
  const working_dir = cleanWorkingDirField(p?.working_dir);
  return working_dir === p?.working_dir ? p : { ...p, working_dir };
}

function normalizeProjectState(p: ProjectState): ProjectState {
  if (!p) return p;
  const working_dir = cleanWorkingDirField(p.working_dir);
  const previous_dir =
    typeof p.previous_dir === 'string' ? stripExtendedPathPrefix(p.previous_dir) : p.previous_dir;
  const recent_dirs = Array.isArray(p.recent_dirs)
    ? p.recent_dirs.map((d) => cleanWorkingDirField(d))
    : p.recent_dirs;
  return { ...p, working_dir, previous_dir, recent_dirs };
}

function normalizeSessionRow<T extends { working_dir?: string }>(row: T): T {
  if (!row || typeof row.working_dir !== 'string') return row;
  const clean = stripExtendedPathPrefix(row.working_dir);
  return clean === row.working_dir ? row : { ...row, working_dir: clean };
}

function normalizeRuntimeRow(row: RuntimeSessionInfo): RuntimeSessionInfo {
  const clean = cleanWorkingDirField(row?.working_dir);
  return clean === row?.working_dir ? row : { ...row, working_dir: clean };
}

/** Live runners across sessions, including the latest terminal label. */
export async function getRuntimeSessions(): Promise<RuntimeSessionInfo[]> {
  const resp = await apiFetch('/runtime/sessions', { headers: authHeaders() });
  if (!resp.ok) throw new Error(`runtime sessions failed: ${resp.status}`);
  const body: unknown = await resp.json();
  if (!Array.isArray(body)) throw new Error('runtime sessions returned an invalid payload');
  return (body as RuntimeSessionInfo[]).map(normalizeRuntimeRow);
}

/** Trigger built-in backend alert sound on background notification events. */
export async function postSystemNotify(input: {
  title: string;
  body: string;
  tag?: string;
  sessionId?: string;
  approvalId?: string;
}): Promise<void> {
  const resp = await apiFetch('/system-notify', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      title: input.title,
      body: input.body,
      tag: input.tag,
      session_id: input.sessionId,
      approval_id: input.approvalId,
    }),
  });
  if (!resp.ok && resp.status !== 400) {
    throw new Error(`system notify failed: ${resp.status}`);
  }
}

export async function getActiveChatSessions(): Promise<string[]> {
  const resp = await apiFetch('/chat/active', { headers: authHeaders() });
  if (!resp.ok) throw new Error(`active chats failed: ${resp.status}`);
  const body: unknown = await resp.json();
  if (!Array.isArray(body) || !body.every((entry) => typeof entry === 'string')) {
    throw new Error('active chats returned an invalid payload');
  }
  return body;
}

/**
 * 会话级服务端权威运行态（`chat` / `live` / `loop` / `goal` 并集）。
 *
 * `/chat/active` 只是一个 id 列表，且口径只覆盖「有回合在执行」；`/loop` 在两次
 * 唤醒之间没有执行中的回合，却仍有控制器在续轮。WebUI 的 busy 只认这份快照，
 * 不再用本地启发式猜「是不是已经停下来了」。
 */
export async function getChatRuntime(sessionId: string): Promise<ServerChatRuntime> {
  const resp = await apiFetch(
    `/chat/runtime?session_id=${encodeURIComponent(sessionId)}`,
    { headers: authHeaders() },
  );
  if (!resp.ok) throw new Error(`chat runtime failed: ${resp.status}`);
  const data = (await resp.json()) as ServerChatRuntime;
  observeServerTime(data.server_ts);
  return data;
}

/** Unanswered interactive prompts for an active turn (Build / AcceptEdits / Plan).
 *  Restores approval / user-input cards after refresh or session switch when the
 *  original SSE edge was missed. Auto (bypass) never parks here. */
export interface ChatPendingInteractive {
  active: boolean;
  permission: {
    type: 'permission_request';
    session_id: string;
    approval_id: string;
    tool_name: string;
    reason: string;
    call_id: string;
    arguments: unknown;
  } | null;
  user_input: UserInputRequestEvent | null;
}

export async function getChatPending(sessionId: string): Promise<ChatPendingInteractive> {
  const resp = await apiFetch(
    `/chat/pending?session_id=${encodeURIComponent(sessionId)}`,
    { headers: authHeaders() },
  );
  if (!resp.ok) throw new Error(`chat pending failed: ${resp.status}`);
  const body = (await resp.json()) as {
    success?: boolean;
    active?: boolean;
    permission?: ChatPendingInteractive['permission'];
    user_input?: UserInputRequestEvent | null;
  };
  return {
    active: body.active === true,
    permission: body.permission ?? null,
    user_input: body.user_input ?? null,
  };
}

/**
 * 获取或分配当前浏览器标签页（Window Tab）专属的唯一客户端 ID。
 * 存放在 sessionStorage 中，单标签页刷新保持不变（防止同端重复注册），多标签页/多设备各具唯一性（避免多端待机互踢）。
 */
export function getTabClientId(): string {
  if (typeof window === 'undefined' || !window.sessionStorage) return 'default_client';
  try {
    let id = window.sessionStorage.getItem('jeikcode_tab_client_id');
    if (!id) {
      id = typeof crypto !== 'undefined' && crypto.randomUUID ? crypto.randomUUID() : `client_${Date.now().toString(36)}`;
      window.sessionStorage.setItem('jeikcode_tab_client_id', id);
    }
    return id;
  } catch {
    return 'default_client';
  }
}

/**
 * Reattach to a turn started by another client (OpenAI API / another tab).
 * Same SSE `ChatEvent` frames as `POST /chat`.
 */
export async function watchChatSession(
  sessionId: string,
  /** 回放帧带 `seq` 游标，调用方据此推进断点续传游标（见 `SeqTaggedFrame`）。 */
  onEvent: (event: SSEEvent & SeqTaggedFrame) => void,
  signal?: AbortSignal,
  opts?: { standbyOnly?: boolean; afterSeq?: number; clientId?: string },
): Promise<void> {
  const effectiveClientId = opts?.clientId || getTabClientId();

  // 优先走单连接 `/stream/ws` 多路复用，避免占用 HTTP/1.1 同源 6 连接上限
  if (canUseStreamMux() && !isMuxFallbackActive()) {
    try {
      await muxWatchChatSession(
        () => currentWebuiToken(),
        sessionId,
        onEvent,
        signal,
        {
          standbyOnly: opts?.standbyOnly,
          afterSeq: opts?.afterSeq,
          clientId: effectiveClientId,
        },
      );
      return;
    } catch (err: any) {
      if (err?.name !== 'MuxUnavailableError') {
        throw err;
      }
    }
  }

  let nextAfterSeq = opts?.afterSeq;
  const wrappedOnEvent = (ev: SSEEvent & SeqTaggedFrame) => {
    if (typeof ev.seq === 'number' && Number.isInteger(ev.seq)) {
      nextAfterSeq = ev.seq;
    }
    onEvent(ev);
  };

  while (!signal?.aborted) {
    if (opts?.standbyOnly && typeof document !== 'undefined' && document.hidden) {
      await waitUntilVisible(signal);
      if (signal?.aborted) break;
    }

    const params = new URLSearchParams({ session_id: sessionId });
    if (opts?.standbyOnly) params.set('standby', 'true');
    if (nextAfterSeq !== undefined) params.set('after_seq', String(nextAfterSeq));
    if (effectiveClientId) params.set('client_id', effectiveClientId);

    const streamAbort = new AbortController();
    let hiddenPaused = false;
    const onParentAbort = () => streamAbort.abort();
    if (signal) {
      if (signal.aborted) streamAbort.abort();
      else signal.addEventListener('abort', onParentAbort, { once: true });
    }
    const onVisibilityChange = () => {
      if (opts?.standbyOnly && typeof document !== 'undefined' && document.hidden) {
        hiddenPaused = true;
        streamAbort.abort();
      }
    };
    if (opts?.standbyOnly && typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibilityChange);
    }

    let lastActivity = Date.now();
    // 活性看门狗：后端每 15 秒发送一次 ping 心跳。
    // 若超过 25 秒没有任何网络数据（含 15s keepalive ping），判定连接底层假死，主动 abort 中断当前 reader。
    const watchdog = setInterval(() => {
      if (Date.now() - lastActivity > 25000) {
        streamAbort.abort();
      }
    }, 4000);

    try {
      const resp = await apiFetch(
        `/chat/watch?${params.toString()}`,
        { headers: authHeaders(), signal: streamAbort.signal },
      );
      if (!resp.ok) {
        throw new Error(`HTTP ${resp.status} ${resp.statusText}`);
      }
      const reader = resp.body!.getReader();
      const decoder = new TextDecoder();
      let buffer = '';
      let terminalSeen = false;
      let resyncRequested = false;

      const emit = (event: SSEEvent & SeqTaggedFrame) => {
        observeServerTime(event.server_ts);
        if (event.type === 'resync') {
          resyncRequested = true;
          return;
        }
        if (event.type === 'done' || event.type === 'stopped' || event.type === 'error') {
          terminalSeen = true;
        }
        wrappedOnEvent(event);
      };

      while (true) {
        const { done, value } = await reader.read();
        lastActivity = Date.now();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        const parts = buffer.split('\n\n');
        buffer = parts.pop() ?? '';
        for (const part of parts) {
          const dataLine = part.split('\n').find((line) => line.startsWith('data:'));
          if (!dataLine) continue;
          const jsonStr = dataLine.slice('data:'.length).trim();
          if (!jsonStr) continue;
          try {
            emit(JSON.parse(jsonStr) as SSEEvent & SeqTaggedFrame);
          } catch {
            /* keep-alive */
          }
        }
      }

      if (buffer.trim()) {
        const dataLine = buffer.split('\n').find((line) => line.startsWith('data:'));
        if (dataLine) {
          const jsonStr = dataLine.slice('data:'.length).trim();
          if (jsonStr) {
            try {
              emit(JSON.parse(jsonStr) as SSEEvent & SeqTaggedFrame);
            } catch {
              /* ignore */
            }
          }
        }
      }

      if (signal?.aborted) {
        const error = new Error('chat watch aborted');
        error.name = 'AbortError';
        throw error;
      }
      if (hiddenPaused) {
        continue;
      }
      if (resyncRequested && !terminalSeen) {
        throw new Error('watch_resync');
      }
      if (!terminalSeen) {
        onEvent({
          type: 'done',
          tokens: 0,
          tool_calls: 0,
          session_id: sessionId,
          stop_reason: 'watch_closed',
        } as SSEEvent);
      }
      return;
    } catch (err) {
      if (hiddenPaused && !signal?.aborted) {
        continue;
      }
      throw err;
    } finally {
      clearInterval(watchdog);
      if (signal) signal.removeEventListener('abort', onParentAbort);
      if (opts?.standbyOnly && typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
    }
  }
}

/**
 * Explicitly cancel a detached /chat turn (local abort + POST /chat/stop).
 *
 * Use only when the user intends to stop the turn (e.g. Stop button on a
 * detached_active session). Do NOT call this on sidebar session switches —
 * switching views must leave the daemon turn running so the user can return
 * and reattach via /chat/active (same as a page refresh).
 */
export async function cancelDetachedChat(
  requestId: string,
  controller: AbortController,
): Promise<void> {
  controller.abort();
  await stopChat(requestId);
}

export async function streamChat(
  body: StreamChatBody,
  onEvent: (event: SSEEvent) => void,
  signal?: AbortSignal,
  onAccepted?: () => void,
): Promise<void> {
  const resp = await apiFetch('/chat', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      ...authHeaders(),
    },
    body: JSON.stringify(body),
    signal,
  });

  if (!resp.ok) {
    throw new Error(`HTTP ${resp.status} ${resp.statusText}`);
  }

  const reader = resp.body!.getReader();
  onAccepted?.();
  const decoder = new TextDecoder();
  let buffer = '';
  let terminalSeen = false;

  const emit = (event: SSEEvent) => {
    // Guarded: some unit tests transpile this function in isolation, where the
    // module-scope server-clock helper is intentionally absent.
    if (typeof observeServerTime === 'function') {
      observeServerTime((event as SSEEvent & SeqTaggedFrame).server_ts);
    }
    if (event.type === 'done' || event.type === 'stopped' || event.type === 'error') {
      terminalSeen = true;
    }
    onEvent(event);
  };

  while (true) {
    const { done, value } = await reader.read();
    if (done) break;

    buffer += decoder.decode(value, { stream: true });

    // Split on double-newline (SSE event boundaries)
    const parts = buffer.split('\n\n');
    // The last part may be an incomplete event — keep it in buffer
    buffer = parts.pop() ?? '';

    for (const part of parts) {
      // Find the data: line within the event block
      const dataLine = part
        .split('\n')
        .find((line) => line.startsWith('data:'));
      if (!dataLine) continue;

      const jsonStr = dataLine.slice('data:'.length).trim();
      if (!jsonStr) continue;

      try {
        const parsed = JSON.parse(jsonStr) as SSEEvent;
        emit(parsed);
      } catch {
        // Ignore malformed lines (keep-alive comments, etc.)
      }
    }
  }

  // Process any trailing content in the buffer
  if (buffer.trim()) {
    const dataLine = buffer
      .split('\n')
      .find((line) => line.startsWith('data:'));
    if (dataLine) {
      const jsonStr = dataLine.slice('data:'.length).trim();
      if (jsonStr) {
        try {
          const parsed = JSON.parse(jsonStr) as SSEEvent;
          emit(parsed);
        } catch {
          // Ignore
        }
      }
    }
  }

  if (signal?.aborted) {
    const error = new Error('chat stream aborted');
    error.name = 'AbortError';
    throw error;
  }
  if (!terminalSeen) {
    throw new Error('chat stream ended before an authoritative terminal event');
  }
}

/**
 * Hard upper bound for a decision POST. Approval delivery is a tiny request, but
 * the card latches its buttons while it is in flight: a half-open connection
 * (long-idle NAT/relay drop, suspended desktop webview) that never answers would
 * otherwise leave the card permanently unclickable with no error.
 */
const PERMISSION_DECISION_TIMEOUT_MS = 15_000;

function permissionDecisionSignal(): AbortSignal | undefined {
  if (typeof AbortSignal === 'undefined') return undefined;
  const AbortSignalAny = AbortSignal as unknown as { timeout?: (ms: number) => AbortSignal };
  if (typeof AbortSignalAny.timeout === 'function') {
    return AbortSignalAny.timeout(PERMISSION_DECISION_TIMEOUT_MS);
  }
  if (typeof AbortController === 'undefined') return undefined;
  const controller = new AbortController();
  setTimeout(() => controller.abort(), PERMISSION_DECISION_TIMEOUT_MS);
  return controller.signal;
}

export async function respondPermission(
  sessionId: string,
  approvalId: string,
  decision: 'allow' | 'deny' | 'always_allow' | 'allow_persist',
  toolName?: string,
): Promise<PermissionDecisionResult> {
  const resp = await apiFetch('/chat/permission', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      ...authHeaders(),
    },
    body: JSON.stringify({ session_id: sessionId, approval_id: approvalId, decision, tool_name: toolName }),
    signal: permissionDecisionSignal(),
  });
  // The daemon answers every decision with a JSON verdict (success / expired /
  // already_resolved). A non-JSON body is a transport-level surprise, not a
  // verdict — surface it as a retryable failure instead of guessing.
  const text = await resp.text();
  let body: unknown = null;
  if (text) {
    try {
      body = JSON.parse(text);
    } catch {
      body = null;
    }
  }
  if (body && typeof body === 'object') {
    const verdict = body as {
      success?: unknown;
      already_resolved?: unknown;
      applied?: unknown;
      expired?: unknown;
      error?: unknown;
    };
    return {
      success: verdict.success === true,
      already_resolved: verdict.already_resolved === true,
      applied: typeof verdict.applied === 'string' ? verdict.applied : undefined,
      expired: verdict.expired === true,
      error: typeof verdict.error === 'string' ? verdict.error : undefined,
    };
  }
  throw new Error(
    resp.ok ? 'permission decision returned an invalid payload' : `permission decision failed: HTTP ${resp.status}`,
  );
}

// --- Session types ---

export interface SessionMeta {
  id: string;
  name: string;
  working_dir: string;
  created_at: number;
  updated_at: number;
  message_count: number;
  file_size?: number;
  approval_mode?: ApprovalMode | null;
  preferred_model?: string | null;
  /** Per-session reasoning effort; absent means "inherit the provider default". */
  reasoning_effort?: string | null;
  thinking_budget?: number | null;
  origin?: 'manual' | 'scheduled' | 'protocol' | string;
  is_scheduled?: boolean;
  /** First user request timestamp (ms or unix sec), falls back to `created_at` when absent. */
  first_request_at?: number;
}

export interface SessionMetaWithProject extends SessionMeta {
  project_hash: string;
}

export interface ToolCallInfo {
  id: string;
  name: string;
  arguments: string;
  display: string;
  /** Persisted execution anchors (session `toolmetrics.jsonl` join). */
  started_at?: number;
  finished_at?: number;
  duration_ms?: number;
  switch_ms?: number;
  /** Authoritative lifecycle from the metrics sidecar (cold-start display). */
  status?: 'running' | 'done' | 'error' | 'incomplete' | 'promoted' | 'detached';
  task_id?: string;
  background_kind?: TaskKind;
}

export interface ToolResultInfo {
  call_id: string;
  success: boolean;
  summary: string;
  line_count: number;
  started_at?: number;
  finished_at?: number;
  duration_ms?: number;
  switch_ms?: number;
  status?: 'running' | 'done' | 'error' | 'incomplete' | 'promoted' | 'detached';
  task_id?: string;
  background_kind?: TaskKind;
}

export interface SessionMessage {
  role: 'system' | 'user' | 'assistant' | 'tool';
  content: string;
  /** Stable per-message identity from the pipeline (`Message.id`). Absent on
   *  older daemons; UI then falls back to positional identity. */
  id?: string;
  /** Durable client-input correlation id (`SessionInput.id`) for user rows.
   *  Lets a reloaded bubble match its queued steer card by identity. */
  client_input_id?: string;
  /** v4 display order cursor (`seq`). Additive; absent for snapshot-only rows. */
  seq?: number;
  /** Server-rendered user-facing text (already unwrapped / stripped). */
  display_text?: string;
  /** Server-authored visibility flag: hide this row from the transcript. */
  internal?: boolean;
  /** Server-authored mutation permission; false = archive/presentation row. */
  editable?: boolean;
  /** Persisted kernel turn id (display/session detail). Absent on older daemons
   *  and backfilled rows; the timer falls back to steer-root penetration then. */
  turn_id?: number;
  /** Model reasoning/thinking for assistant messages (persisted losslessly;
   *  previously dropped at the API boundary so a reload lost all earlier
   *  thinking). Rendered as a collapsible thinking block before the text. */
  reasoning?: string;
  synthetic?: boolean;
  internal_origin?: string;
  internalOrigin?: string;
  is_steer?: boolean;
  tool_calls?: ToolCallInfo[];
  tool_result?: ToolResultInfo;
  artifacts?: unknown;
  images?: ImageData[];
  /** Epoch ms this message was authored (PR #562 send-time labels). Absent
   *  on older daemons and on live/snapshot turns (the webui injects Date.now()
   *  there). Optional + `?` so historical payloads without it still parse. */
  created_at?: number;
  /** Whole user-turn wall-clock duration in ms (user send → final answer).
   *  Survives refresh / session switch. Not a single LLM round. */
  elapsed_ms?: number;
  /** True when `elapsed_ms` came from persisted server TurnStat (already pause-adjusted). */
  elapsed_authoritative?: boolean;
  /** Display-only `Switch to <model>` marker for this assistant round. */
  switch_to?: string;
  /** Optional reasoning effort paired with `switch_to` (e.g. `high`). */
  switch_effort?: string | null;
  /** v5 结构化显示通知元数据（事件 id / 因果锚点 / 状态与修订号）。 */
  notice?: MessageNoticeInfo;
  /** 后台调度产生的强类型系统事件元数据（五色系统事件卡及只读隔离基准）。 */
  system_event?: SystemEventMeta;
  /** 同场用户提问根消息 UUID（与内核 turn_id 独立）。 */
  turn_root_message_id?: string;
}

export interface SessionTurnOutline {
  /** Stable ordinal among real user questions. Absent on older daemons. */
  ordinal?: number;
  /** Absolute index in the full transcript (not the returned window). */
  index: number;
  /** Stable persisted message id; primary dedupe identity when available. */
  id?: string;
  /** Short rail label. Full question text comes from the loaded messages. */
  label: string;
  /** Admitted but not yet folded/persisted (durable input log). */
  pending?: boolean;
  /** Local live row not yet confirmed by the authoritative server outline. */
  provisional?: boolean;
  /** Admission sequence from the input log. */
  seq?: number;
}

export interface SessionDetail {
  id: string;
  name: string;
  working_dir: string;
  created_at: number;
  updated_at: number;
  /** Total messages on disk (not the returned window size). */
  message_count: number;
  /** 会话权威版本（内核 `cache_epoch`）。每次显式变更（编辑/删除/回溯）自增。
   *  客户端用它给缓存写入设闸门：旧快照永远不能覆盖新快照。旧 daemon 缺省为 0。 */
  revision?: number;
  /** Identity-first paging cursor (oldest display seq in this window). */
  cursor?: { oldest_seq?: number; total: number };
  /** 本 daemon 的能力集（`id` / `revision` / `seq` / `session_mutated`）。
   *  声明了 `id` 就关闭客户端所有文本兜底。旧 daemon 缺省为空。 */
  /** 旧 daemon 的兼容声明字段已废弃；新契约始终身份优先。 */
  /** Index of `messages[0]` in the full transcript. Absent on older daemons.
   *  When `pinned_user_index` is set, `messages[0]` is that pinned question and
   *  `offset` is the index of `messages[1]`. */
  offset?: number;
  /** Absolute index of the user question pinned in front of a mid-turn tail page.
   *  The rows between it and `offset` are not in this page. */
  pinned_user_index?: number;
  /** All user questions for the right-rail outline. Independent of the message window. */
  turns?: SessionTurnOutline[];
  /** Daemon capability negotiation (`id`, `revision`, `terminal_operation_id`, ...). */
  caps?: string[];
  /** Highest durable input-log sequence. Pass back as `after_seq` to fetch only
   *  newly admitted prompt/steer rows. */
  input_cursor?: number;
  messages: SessionMessage[];
  /** Per-session model selection. Absent on older sessions. */
  preferred_model?: string | null;
  /** Per-session approval mode ("build" | "accept_edits" | "bypass" | "plan"). Absent on older sessions. */
  approval_mode?: ApprovalMode | null;
  /** Per-session reasoning effort; absent means "inherit the provider default". */
  reasoning_effort?: string | null;
  thinking_budget?: number | null;
  /** Last-request occupancy for the footer (persists across restart). Not turn-cumulative billing. */
  token_usage?: SessionTokenUsage | null;
  /** `manual` / `scheduled` / `protocol`. Protocol sessions are observed in Auto. */
  origin?: 'manual' | 'scheduled' | 'protocol';
  /** Authoritative active todo list from backend transcript. */
  todos?: Array<{ id?: string; content: string; status: 'pending' | 'in_progress' | 'completed' }>;
  /** Monotonic server revision of `todos`; lower revisions must never overwrite higher ones. */
  todos_revision?: number;
  /** Process-unique daemon instance. Todo revisions restart with the daemon. */
  daemon_instance_id?: string;
}

/** Token footer snapshot from session turn_stats (GET /projects/:hash/sessions/:id).
 *  `prompt` is last-request occupancy (`used_tokens`), not summed model_usage. */
export interface SessionTokenUsage {
  prompt: number;
  completion: number;
  total: number;
  cached: number;
  cached_estimated?: boolean;
  ctx_window?: number;
  ttft_ms?: number;
  output_tps?: number;
  /** 本轮（最近一个用户提问）累计输出；旧 daemon 缺省。 */
  turn_output?: number;
  /** 本轮累计计费 Tokens（未命中缓存输入 + 输出）；旧 daemon 缺省。 */
  turn_billable?: number;
  /** 上述本轮累计值所属的 kernel turn id。 */
  turn_id?: number;
  /** 本轮输出三桶估算（与实时流结算同口径，刷新/跨实例直接恢复）。 */
  turn_reasoning?: number;
  turn_tool?: number;
  turn_body?: number;
  /** 最近一次请求的输入构成（可选，mock / 新 daemon 可提供以在刷新后直接展示）。 */
  context_breakdown?: {
    prompt: number;
    system_prompt: number;
    user_prompt: number;
    skills_prompt?: number;
    mcp_prompt?: number;
    tool_defs: number;
    user_request: number;
    model_output: number;
    tool_result: number;
    cold_summary: number;
    other: number;
  };
}

// NOTE: `/sessions` caps at the 50 most-recent sessions ACROSS ALL projects.
// For a project's full history use listProjectSessions; for finding a session
// anywhere use searchSessions. This capped list is only for cross-project
// lookups where 50 is enough (e.g. URL-restore of a recent session).
export async function listSessions(): Promise<SessionMetaWithProject[]> {
  const resp = await apiFetch('/sessions', { headers: authHeaders() });
  if (!resp.ok) throw new Error(`list sessions failed: ${resp.status}`);
  const data: unknown = await resp.json();
  if (!Array.isArray(data)) throw new Error('list sessions returned an invalid payload');
  return (data as SessionMetaWithProject[]).map(normalizeSessionRow);
}

// A single project's sessions, UNCAPPED (reads one bucket directly). This is
// what the sidebar shows — the global `/sessions` cap would otherwise starve a
// project of its own history when many other projects have newer sessions.
// The endpoint returns bare SessionMeta; every row is in `projectHash`, so we
// stamp it back on for the client's project-scoped dedup/filter.
export async function listProjectSessions(projectHash: string): Promise<SessionMetaWithProject[]> {
  const cached = projectSessionsEtagCache.get(projectHash);
  const headers = {
    ...authHeaders(),
    ...(cached ? { 'If-None-Match': cached.etag } : {}),
  };
  const resp = await apiFetch(`/projects/${encodeURIComponent(projectHash)}/sessions`, {
    headers,
  });
  if (resp.status === 304 && cached) return cached.rows;
  if (!resp.ok) throw new Error(`list project sessions failed: ${resp.status}`);
  const list: unknown = await resp.json();
  if (!Array.isArray(list)) throw new Error('list project sessions returned an invalid payload');
  const rows = (list as SessionMeta[]).map((m) => normalizeSessionRow({ ...m, project_hash: projectHash }));
  const etag = resp.headers.get('ETag');
  if (etag) projectSessionsEtagCache.set(projectHash, { etag, rows });
  return rows;
}

/**
 * 广播「该会话已被用户打开」：其它标签页 / 浏览器收到 `session_seen` 后
 * 熄灭该会话的绿色「刚完成」徽标。徽标由全局 `activity` 点亮，
 * 熄灭必须走同一条全局总线，否则只清当前实例会留下幽灵勾。
 */
export async function postSessionSeen(sessionId: string): Promise<void> {
  const resp = await apiFetch(`/sessions/${encodeURIComponent(sessionId)}/seen`, {
    method: 'POST',
    headers: authHeaders(),
  });
  if (!resp.ok) throw new Error(`mark session seen failed: ${resp.status}`);
}

import type { SearchContentMatch, SearchContentPartKind } from './lib/canvasSearch';
export type { SearchContentMatch, SearchContentPartKind };

export interface SessionSearchHit extends SessionMetaWithProject {
  title_match?: boolean;
  match_count?: number;
  matches?: SearchContentMatch[];
}

// Cross-project session search by name, UNCAPPED. Backs the search modal so it
// can find a session in ANY project (the sidebar list itself is per-project).
export async function searchSessions(
  q: string,
  signal?: AbortSignal,
): Promise<SessionMetaWithProject[]> {
  const resp = await apiFetch(`/sessions/search?q=${encodeURIComponent(q)}`, {
    headers: authHeaders(),
    signal,
  });
  if (!resp.ok) throw new Error(`search sessions failed: ${resp.status}`);
  const data: unknown = await resp.json();
  if (!Array.isArray(data)) throw new Error('search sessions returned an invalid payload');
  return (data as SessionMetaWithProject[]).map(normalizeSessionRow);
}

export interface SearchSessionsFilterParams {
  status?: 'running' | 'idle';
  timeField?: 'first_request' | 'last_active';
  startAtMs?: number;
  endAtMs?: number;
}

/**
 * 跨全部项目穿透搜索（同时覆盖会话标题与对话内所有部件：提问/正文/思考/工具/子任务）。
 * 若对端为尚未升级的旧 daemon（忽略 include_content），自动兼容回落为仅标题结果。
 */
export async function searchSessionsDeep(
  q: string,
  filters?: SearchSessionsFilterParams,
  signal?: AbortSignal,
): Promise<SessionSearchHit[]> {
  const params = new URLSearchParams({
    q,
    include_content: '1',
  });
  if (filters?.status === 'running' || filters?.status === 'idle') {
    params.set('status', filters.status);
  }
  if (filters?.timeField === 'first_request' || filters?.timeField === 'last_active') {
    params.set('time_field', filters.timeField);
  }
  if (typeof filters?.startAtMs === 'number' && Number.isFinite(filters.startAtMs)) {
    params.set('start_at', String(Math.trunc(filters.startAtMs)));
  }
  if (typeof filters?.endAtMs === 'number' && Number.isFinite(filters.endAtMs)) {
    params.set('end_at', String(Math.trunc(filters.endAtMs)));
  }
  const resp = await apiFetch(`/sessions/search?${params.toString()}`, {
    headers: authHeaders(),
    signal,
  });
  if (!resp.ok) throw new Error(`search sessions deep failed: ${resp.status}`);
  const data: unknown = await resp.json();
  if (!Array.isArray(data)) throw new Error('search sessions deep returned an invalid payload');
  return (data as SessionSearchHit[]).map((row) => ({
    ...normalizeSessionRow(row),
    title_match: typeof row.title_match === 'boolean' ? row.title_match : undefined,
    match_count: typeof row.match_count === 'number' ? row.match_count : 0,
    matches: Array.isArray(row.matches) ? row.matches : [],
  }));
}

// Resolve a (short) session id to its full record across all projects, UNCAPPED.
// URL-restore only has a short id from the address bar; the capped `/sessions`
// can't locate an older session. Returns null when nothing matches.
export async function resolveSession(id: string): Promise<SessionMetaWithProject | null> {
  const resp = await apiFetch(`/sessions/resolve/${encodeURIComponent(id)}`, {
    headers: authHeaders(),
  });
  if (resp.status === 404) return null;
  if (!resp.ok) throw new Error(`resolve session failed: ${resp.status}`);
  const row = (await resp.json()) as SessionMetaWithProject;
  return normalizeSessionRow(row);
}

export interface CreateSessionResponse {
  id: string;
  name: string;
  working_dir: string;
  project_hash: string;
  created_at: number;
}

export async function createSession(
  workingDir?: string,
  title?: string,
): Promise<CreateSessionResponse> {
  const body: Record<string, string> = {};
  if (workingDir) body.working_dir = stripExtendedPathPrefix(workingDir);
  if (title) body.title = title;
  const resp = await apiFetch('/sessions', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  if (!resp.ok) throw new Error(`create session failed: ${resp.status}`);
  const created = (await resp.json()) as CreateSessionResponse;
  return normalizeSessionRow(created);
}

export async function renameSession(
  projectHash: string,
  sessionId: string,
  name: string,
): Promise<void> {
  const resp = await apiFetch(
    `/projects/${encodeURIComponent(projectHash)}/sessions/${encodeURIComponent(sessionId)}/rename`,
    {
      method: 'PATCH',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify({ name }),
    },
  );
  if (!resp.ok) throw new Error(`rename failed: ${resp.status}`);
}

export class DeleteSessionError extends Error {
  readonly code?: string;

  constructor(message: string, code?: string) {
    super(message);
    this.name = 'DeleteSessionError';
    this.code = code;
  }
}

export async function deleteSession(
  projectHash: string,
  sessionId: string,
): Promise<void> {
  const resp = await apiFetch(
    `/projects/${encodeURIComponent(projectHash)}/sessions/${encodeURIComponent(sessionId)}`,
    { method: 'DELETE', headers: authHeaders() },
  );
  if (!resp.ok) {
    const payload: unknown = await resp.json().catch(() => undefined);
    const errorValue =
      payload && typeof payload === 'object' && 'error' in payload
        ? (payload as { error: unknown }).error
        : undefined;
    const codeValue =
      payload && typeof payload === 'object' && 'code' in payload
        ? (payload as { code: unknown }).code
        : undefined;
    const detail =
      typeof payload === 'string'
        ? payload
        : typeof errorValue === 'string'
          ? errorValue
          : undefined;
    const code = typeof codeValue === 'string' ? codeValue : undefined;
    throw new DeleteSessionError(detail || `delete failed: ${resp.status}`, code);
  }
}

export async function patchSessionMessage(
  projectHash: string,
  sessionId: string,
  index: number,
  params: {
    text: string;
    images?: ImageData[];
    expected_text?: string;
    expected_message_id?: string;
    expected_role?: 'user' | 'assistant';
    /** Edit = rewrite: remove every message after this row from context/disk. */
    truncate_after?: boolean;
  },
): Promise<{ success: boolean; revision: number; source_index: number; message_count?: number; truncated?: boolean }> {
  const resp = await apiFetch(
    `/projects/${encodeURIComponent(projectHash)}/sessions/${encodeURIComponent(sessionId)}/messages/${index}`,
    {
      method: 'PATCH',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify(params),
    },
  );
  return readApiJson(resp);
}

export async function deleteSessionMessage(
  projectHash: string,
  sessionId: string,
  index: number,
  params?: {
    delete_turn?: boolean;
    expected_text?: string;
    expected_message_id?: string;
    expected_role?: 'user' | 'assistant';
  },
): Promise<{ success: boolean; revision: number; source_index?: number; notFound?: boolean }> {
  const q = new URLSearchParams();
  if (params?.delete_turn) q.set('delete_turn', 'true');
  if (params?.expected_text) q.set('expected_text', params.expected_text);
  if (params?.expected_message_id) q.set('expected_message_id', params.expected_message_id);
  if (params?.expected_role) q.set('expected_role', params.expected_role);
  const qs = q.toString() ? `?${q.toString()}` : '';
  const resp = await apiFetch(
    `/projects/${encodeURIComponent(projectHash)}/sessions/${encodeURIComponent(sessionId)}/messages/${index}${qs}`,
    {
      method: 'DELETE',
      headers: authHeaders(),
    },
  );
  return readApiJson(resp);
}

export async function truncateSession(
  projectHash: string,
  sessionId: string,
  params: {
    target_index: number;
    target_message_id?: string;
    expected_text?: string;
    expected_role?: 'user' | 'assistant';
    inclusive?: boolean;
  },
): Promise<{ success: boolean; revision: number; target_index?: number; notFound?: boolean }> {
  const resp = await apiFetch(
    `/projects/${encodeURIComponent(projectHash)}/sessions/${encodeURIComponent(sessionId)}/truncate`,
    {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify(params),
    },
  );
  return readApiJson(resp);
}

export interface ForkSessionResult {
  success: boolean;
  id: string;
  name: string;
  parent_id: string;
  root_id: string;
  working_dir: string;
  project_hash: string;
  message_count: number;
  turn_count: number;
  created_at: number;
  source_deleted?: boolean;
}

export async function forkSession(
  projectHash: string,
  sessionId: string,
  params: {
    target_index?: number;
    target_message_id?: string;
    expected_text?: string;
    expected_role?: 'user' | 'assistant';
    inclusive?: boolean;
    title?: string;
    working_dir?: string;
    exclude_active_reply?: boolean;
    mode?: 'copy' | 'move';
  },
): Promise<ForkSessionResult> {
  const payload = params.working_dir
    ? { ...params, working_dir: stripExtendedPathPrefix(params.working_dir) }
    : params;
  const resp = await apiFetch(
    `/projects/${encodeURIComponent(projectHash)}/sessions/${encodeURIComponent(sessionId)}/fork`,
    {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify(payload),
    },
  );
  const res = await readApiJson<ForkSessionResult>(resp);
  return normalizeSessionRow(res);
}

// --- Config types ---

export interface AccountInfo {
  id: string;
  provider?: string;
  type: string;
  protocol?: string;
  default_endpoint?: string;
  base_url?: string;
  has_api_key: boolean;
  skip_tls_verify?: boolean;
  last_used_at?: number | null;
  created_at?: number | null;
  use_count?: number | null;
}

export interface EndpointInfo {
  id: string;
  account: string;
  protocol: string;
  base_url: string;
  display_name?: string | null;
  full_url?: boolean;
}

export interface ProviderDefaultEndpoint {
  protocol: string;
  base_url: string;
}

export interface ProviderDescriptor {
  id: string;
  display_name: string;
  default_protocol: string;
  default_base_url?: string | null;
  default_endpoints?: ProviderDefaultEndpoint[];
  default_anthropic_auth_mode?: string | null;
  auth_kind: string;
  api_key_env?: string | null;
  model_source: string;
}

export interface ProtocolDescriptor {
  id: string;
  display_name: string;
  provider_type: string;
}

export interface ProviderCatalog {
  providers: ProviderDescriptor[];
  protocols: ProtocolDescriptor[];
}

export interface ProviderSetupAccount {
  id: string;
  provider?: string;
  protocol?: string;
  api_key?: string;
  base_url?: string;
  skip_tls_verify?: boolean;
}

export interface ProviderSetupEndpoint {
  id: string;
  account: string;
  protocol: string;
  base_url: string;
  display_name?: string;
  full_url?: boolean;
}

export interface ProviderSetupModel {
  name: string;
  model: string;
  endpoint?: string;
  account?: string;
  display_name?: string;
  context_window?: number;
  max_tokens?: number;
  reasoning_effort?: string;
  reasoning_history?: string;
  reasoning_levels?: string[];
  reasoning_model?: boolean;
  supports_vision?: boolean;
  supports_video?: boolean;
  supports_audio?: boolean;
  supports_rich_media?: boolean;
  thinking_enabled?: boolean;
  thinking_budget?: number;
}

export interface ProviderSetupRequest {
  account: ProviderSetupAccount;
  endpoints?: ProviderSetupEndpoint[];
  models?: ProviderSetupModel[];
  set_default?: boolean;
}

export interface ProviderSetupResult {
  account_id: string;
  endpoint_ids: string[];
  model_ids: string[];
  default_model?: string;
}

export interface ProviderInfo {
  name: string;
  display_name?: string | null;
  type: string;
  model: string;
  account?: string;
  provider_id?: string;
  endpoint?: string;
  context_window_override?: number | null;
  base_url?: string;
  has_api_key: boolean;
  requires_login?: boolean;
  is_default: boolean;
  context_window?: number;
  max_tokens?: number;
  thinking_enabled?: boolean | null;
  thinking_budget?: number | null;
  thinking_type?: string | null;
  thinking_keep?: string | null;
  reasoning_history?: string | null;
  reasoning_effort?: string | null;
  reasoning_levels?: string[] | null;
  skip_tls_verify?: boolean;
  supports_vision?: boolean | null;
  clear_supports_vision?: boolean;
  supports_video?: boolean | null;
  clear_supports_video?: boolean;
  supports_audio?: boolean | null;
  clear_supports_audio?: boolean;
  supports_rich_media?: boolean | null;
  clear_supports_rich_media?: boolean;
  reasoning_model?: boolean | null;
  last_used_at?: number | null;
  created_at?: number | null;
  use_count?: number | null;
}

export interface ConfigInfo {
  path: string;
  default_provider: string;
  default_workdir?: string;
  providers: ProviderInfo[];
  accounts?: AccountInfo[];
  endpoints?: EndpointInfo[];
  /** "en", "vi-VN", or "zh-CN". Missing on older servers. */
  language?: string;
  /** Whether to display the GitHub repository logo in the UI. Defaults to true. */
  github_logo?: boolean;
  update_dead?: boolean;
  /** Agent 执行完会改动分支/引用/远端的 git 命令后，是否自动向所有会话广播 Git 刷新。默认 true。 */
  auto_git_sync?: boolean;
}

let configSnapshotCache: ConfigInfo | null = null;

/** 返回最近一次成功拉取的全局配置快照（SWR 瞬时首屏渲染用，不阻断后台刷新）。 */
export function peekConfigCache(): ConfigInfo | null {
  return configSnapshotCache;
}

/** 清空配置快照缓存（配置变更 / 重载时调用）。 */
export function invalidateConfigCache(): void {
  configSnapshotCache = null;
  for (const key of [...getCache.keys()]) {
    const urlPart = key.split('|')[0] ?? '';
    const pathname = requestPathname(urlPart);
    if (pathname === '/config' || pathname === '/models' || pathname === '/api/bootstrap') {
      getCache.delete(key);
    }
  }
}

export async function getConfig(): Promise<ConfigInfo> {
  const resp = await apiFetch('/config', { headers: authHeaders() });
  const cfg = await readApiJson<ConfigInfo>(resp);
  configSnapshotCache = cfg;
  return cfg;
}

/** Persist the global language switch. */
export async function postLanguage(lang: Lang): Promise<void> {
  const language =
    lang === 'zh'
      ? 'zh-CN'
      : lang === 'zh-TW'
        ? 'zh-TW'
        : lang === 'vi'
          ? 'vi-VN'
          : lang;
  const resp = await apiFetch('/config/language', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      ...authHeaders(),
    },
    body: JSON.stringify({ language }),
  });
  if (!resp.ok) throw new Error(`set language failed: ${resp.status}`);
}

/** Persist the "auto git sync" switch (POST /config/auto-git-sync). */
export async function postAutoGitSync(enabled: boolean): Promise<void> {
  const resp = await apiFetch('/config/auto-git-sync', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ enabled }),
  });
  if (!resp.ok) throw new Error(`set auto git sync failed: ${resp.status}`);
}

export type RemoteAccessProtocol = 'http' | 'https';
export type RemoteTlsMode = 'self_signed' | 'acme' | 'custom';
export type RemoteTlsProvisioningStatus = 'idle' | 'running' | 'succeeded' | 'failed' | 'cancelled';
export type RemoteTlsLogLevel = 'info' | 'ok' | 'error' | 'stop';

export interface RemoteTlsTextEntry {
  key: string;
  params?: Record<string, string>;
  level?: RemoteTlsLogLevel | null;
  detail_entry?: RemoteTlsTextEntry | null;
  text: string;
}

export interface RemoteTlsProvisioningState {
  job_id: string;
  mode: RemoteTlsMode;
  status: RemoteTlsProvisioningStatus;
  target?: string | null;
  target_key?: string | null;
  logs: string[];
  log_entries?: RemoteTlsTextEntry[];
  started_at: number;
  updated_at: number;
  error?: string | null;
  error_entry?: RemoteTlsTextEntry | null;
}

export interface RemoteTlsStatus {
  mode: RemoteTlsMode;
  ready: boolean;
  domain?: string | null;
  cert_path?: string | null;
  key_path?: string | null;
  hosts?: string[] | null;
  expires_at?: string | null;
  error?: string | null;
  error_entry?: RemoteTlsTextEntry | null;
  provisioning?: RemoteTlsProvisioningState | null;
}

export interface RemoteAccessStatus {
  host: string;
  port: number;
  no_token: boolean;
  active: boolean;
  protocol?: RemoteAccessProtocol;
  tls?: RemoteTlsStatus | null;
  token?: string | null;
  url?: string | null;
  urls?: string[] | null;
  /** `allowed` or `prompt` when the listener is open to other devices. */
  firewall?: string | null;
  /** Saved port that differs from the socket listening now. */
  next_port?: number | null;
  /** Saved host that differs from the socket listening now. */
  next_host?: string | null;
  /** Detected local unicast IPv4 CIDR entries (excluding broadcast). */
  detected_ipv4?: string[] | null;
  /** Detected local unicast IPv6 CIDR entries (`/64` subnet and `/128` host). */
  detected_ipv6?: string[] | null;
  /** Number of chat sessions currently executing a turn. */
  active_session_count?: number;
  /** True when an idle-triggered restart is queued and waiting for tasks to finish. */
  pending_restart?: boolean;
  /** `desktop` | `systemd` | `procd` | `launchd` | `windows-logon` | `foreground` */
  launch_mode?: string;
  /** Temporary WebUI window (TUI `/webui`): settings are preview-only and cannot be saved. */
  ephemeral?: boolean;
}

async function readRemoteAccessResponse(resp: Response, fallbackLabel: string): Promise<RemoteAccessStatus> {
  if (!resp.ok) {
    let detail = '';
    try {
      const payload = await resp.json();
      detail = payload?.error || '';
    } catch {
      /* ignore */
    }
    throw new Error(detail || `${fallbackLabel}: ${resp.status}`);
  }
  return resp.json();
}

export async function getRemoteAccess(): Promise<RemoteAccessStatus> {
  const resp = await apiFetch('/api/remote-access', { headers: authHeaders() });
  return readRemoteAccessResponse(resp, 'remote access status failed');
}

export async function postRemoteAccess(
  body: {
    host: string;
    port: number;
    protocol?: RemoteAccessProtocol;
    tls_mode?: RemoteTlsMode;
    tls_domain?: string;
    tls_cert_path?: string;
    tls_key_path?: string;
    token?: string;
    no_token?: boolean;
    stop?: boolean;
    /** Save port and token for the next 0.0.0.0 launch. Same port updates the token now. */
    apply_launch?: boolean;
    /** Immediately restart the daemon process to apply new host/port. */
    restart?: boolean;
    /** Queue a restart once active chat tasks drop to zero. */
    restart_when_idle?: boolean;
    /** Cancel any queued idle restart. */
    cancel_pending_restart?: boolean;
  },
  signal?: AbortSignal,
): Promise<RemoteAccessStatus> {
  const resp = await apiFetch('/api/remote-access', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      ...authHeaders(),
    },
    body: JSON.stringify(body),
    signal,
  });
  return readRemoteAccessResponse(resp, 'remote access failed');
}

export async function postRemoteTlsCancel(): Promise<RemoteAccessStatus> {
  const resp = await apiFetch('/api/remote-access/tls/cancel', {
    method: 'POST',
    headers: authHeaders(),
  });
  return readRemoteAccessResponse(resp, 'tls provisioning cancel failed');
}

export async function postRemoteTlsRetry(): Promise<RemoteAccessStatus> {
  const resp = await apiFetch('/api/remote-access/tls/retry', {
    method: 'POST',
    headers: authHeaders(),
  });
  return readRemoteAccessResponse(resp, 'tls provisioning retry failed');
}

export type ProcessDisplayMode = 'key_details' | 'full';

export interface DesktopSettings {
  close_action: 'ask' | 'tray' | 'quit';
  agent_mode_policy?: 'memory' | 'global';
  agent_global_mode?: ApprovalMode;
  process_display_mode?: ProcessDisplayMode;
  theme?: 'light' | 'dark' | 'system';
  esc_undo_enabled?: boolean;
  chat_modified_file_action?: 'preview' | 'diff';
  header_fold_enabled?: boolean;
  github_coauthor?: boolean;
  runtime_model_switch?: boolean;
  show_provider_in_model_label?: boolean;
  autostart?: boolean;
  autostart_error?: string;
  hide_taskbar_icon?: boolean;
  /** Host platform exposes a taskbar that can be hidden (Windows/Linux). */
  hide_taskbar_icon_supported?: boolean;
  toggle_shortcut?: string;
}

export type DesktopSettingsUpdate = Partial<DesktopSettings>;

export async function getDesktopSettings(): Promise<DesktopSettings> {
  const resp = await apiFetch('/api/system/desktop-settings', { headers: authHeaders() });
  if (!resp.ok) {
    return {
      close_action: 'ask',
      agent_mode_policy: 'memory',
      agent_global_mode: 'build',
      process_display_mode: 'key_details',
      theme: 'system',
      esc_undo_enabled: true,
      chat_modified_file_action: 'preview',
      header_fold_enabled: false,
      github_coauthor: true,
      runtime_model_switch: false,
      show_provider_in_model_label: false,
      autostart: false,
      hide_taskbar_icon: false,
      hide_taskbar_icon_supported: true,
      toggle_shortcut: 'Ctrl+Alt+J',
    };
  }
  return resp.json();
}

export async function postDesktopSettings(settings: DesktopSettingsUpdate): Promise<DesktopSettings | null> {
  const resp = await apiFetch('/api/system/desktop-settings', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(settings),
  });
  if (!resp.ok) throw new Error('failed to save desktop settings');
  // The saved mode policy is now the cold-start truth; drop the short-lived
  // bootstrap snapshot so an immediate refresh cannot repaint the old state.
  invalidateBootstrapCache();
  try {
    const body = await resp.json() as { settings?: DesktopSettings };
    return body?.settings ?? null;
  } catch {
    return null;
  }
}

import {
  DEFAULT_MAX_HISTORY_IMAGE_MB,
  DEFAULT_MAX_HISTORY_IMAGES,
  DEFAULT_MAX_SINGLE_REQUEST_IMAGES,
  normalizeImageCleanScope,
  normalizeImageCompressionMode,
  normalizeMaxHistoryImageMb,
  normalizeMaxHistoryImages,
  normalizeMaxSingleRequestImages,
  normalizePrecompactLeadTokens,
  type ImageCleanScope,
  type ImageCompressionMode,
} from './lib/contextCompaction.ts';

export type CompactionStrategyMode = 'precompute' | 'legacy';
export type { ImageCleanScope, ImageCompressionMode };

export interface ContextCompactionSettings {
  /** 压缩策略：预压缩（内置智能折叠协同、热缓存保护、持久化、巨型单轮切分与静默后台）或传统（自然对话同步压缩）。 */
  compaction_strategy: CompactionStrategyMode;
  /** 标准压缩水位（0.50 ~ 0.95，支持 80% / 88% / 92% 与自定义百分比）。 */
  compact_threshold: number;
  /** 预压缩提前量（单位 Token；`0` 表示自动按模型窗口动态调整且封顶 48K，非 0 可自定义 5K ~ 200K）。 */
  precompact_lead_tokens: number;
  /** 预压缩期间的最大压缩水位（不小于标准压缩水位，上限 0.99，默认 0.95）。 */
  precompact_max_threshold: number;
  /** 预压缩最大压缩水位超限后等待预压缩结果的最大超时时间（秒，0 ~ 180，默认 10）。 */
  precompact_max_wait_secs: number;
  /** 单次压缩摘要总时间预算（秒，60 ~ 1800，默认 600）。 */
  compaction_summary_timeout_secs: number;
  /** 新鲜会话保底比例（0.00 ~ 0.50，默认 0.25；最新完整轮次无条件保留，不足则往前取至首个累计比例 >= 设定值的轮次）。 */
  fresh_keep_ratio: number;
  /** 历史清理范围：仅工具图（`synthetic_only`）或同时清理工具图与历史用户图（`all`，首轮需求图始终保留）。 */
  image_clean_scope: ImageCleanScope;
  /** 单次请求最大图片张数（单条输入或单次发送请求最多携带的图片数量，默认 10，范围 1 ~ 100）。 */
  max_single_request_images: number;
  /** 历史最大图片张数（发给模型的整段历史最多累计的图片张数，`0` 表示不限，默认 0，范围 1 ~ 500）。 */
  max_history_images: number;
  /** 历史累积图片内存上限（MB，`0` 表示不限，默认 32，范围 1 ~ 512）。 */
  max_history_image_mb: number;
  /** 图片压缩模式：自研按比例高质压缩（`auto`）或原始不压缩（`none`）。 */
  image_compression_mode: ImageCompressionMode;
}

export type ContextCompactionSettingsUpdate = Partial<ContextCompactionSettings>;

export const DEFAULT_CONTEXT_COMPACTION_SETTINGS: ContextCompactionSettings = {
  compaction_strategy: 'precompute',
  compact_threshold: 0.88,
  precompact_lead_tokens: 0,
  precompact_max_threshold: 0.95,
  precompact_max_wait_secs: 10,
  compaction_summary_timeout_secs: 600,
  fresh_keep_ratio: 0.13,
  image_clean_scope: 'synthetic_only',
  max_single_request_images: DEFAULT_MAX_SINGLE_REQUEST_IMAGES,
  max_history_images: DEFAULT_MAX_HISTORY_IMAGES,
  max_history_image_mb: DEFAULT_MAX_HISTORY_IMAGE_MB,
  image_compression_mode: 'auto',
};

function normalizeContextCompactionSettings(raw: unknown): ContextCompactionSettings {
  const obj = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
  const compactThreshold =
    typeof obj.compact_threshold === 'number' && Number.isFinite(obj.compact_threshold)
      ? Math.min(0.95, Math.max(0.5, Number(obj.compact_threshold.toFixed(2))))
      : DEFAULT_CONTEXT_COMPACTION_SETTINGS.compact_threshold;
  const precompactLeadTokens = normalizePrecompactLeadTokens(
    obj.precompact_lead_tokens,
    DEFAULT_CONTEXT_COMPACTION_SETTINGS.precompact_lead_tokens,
  );
  const rawMaxThreshold =
    typeof obj.precompact_max_threshold === 'number' && Number.isFinite(obj.precompact_max_threshold)
      ? Number(obj.precompact_max_threshold.toFixed(2))
      : DEFAULT_CONTEXT_COMPACTION_SETTINGS.precompact_max_threshold;
  const precompactMaxThreshold = Math.min(0.99, Math.max(compactThreshold, rawMaxThreshold));
  const precompactMaxWaitSecs =
    typeof obj.precompact_max_wait_secs === 'number' && Number.isFinite(obj.precompact_max_wait_secs)
      ? Math.min(180, Math.max(0, Math.round(obj.precompact_max_wait_secs)))
      : DEFAULT_CONTEXT_COMPACTION_SETTINGS.precompact_max_wait_secs;
  const compactionSummaryTimeoutSecs =
    typeof obj.compaction_summary_timeout_secs === 'number' &&
    Number.isFinite(obj.compaction_summary_timeout_secs)
      ? Math.min(1800, Math.max(60, Math.round(obj.compaction_summary_timeout_secs)))
      : DEFAULT_CONTEXT_COMPACTION_SETTINGS.compaction_summary_timeout_secs;
  const maxFreshRatio = Math.min(0.5, Number(Math.max(0.1, compactThreshold - 0.1).toFixed(2)));
  const freshKeepRatio =
    typeof obj.fresh_keep_ratio === 'number' && Number.isFinite(obj.fresh_keep_ratio)
      ? Math.min(maxFreshRatio, Math.max(0, Number(obj.fresh_keep_ratio.toFixed(2))))
      : DEFAULT_CONTEXT_COMPACTION_SETTINGS.fresh_keep_ratio;
  return {
    compaction_strategy:
      obj.compaction_strategy === 'legacy' || obj.compaction_strategy === 'precompute'
        ? obj.compaction_strategy
        : DEFAULT_CONTEXT_COMPACTION_SETTINGS.compaction_strategy,
    compact_threshold: compactThreshold,
    precompact_lead_tokens: precompactLeadTokens,
    precompact_max_threshold: precompactMaxThreshold,
    precompact_max_wait_secs: precompactMaxWaitSecs,
    compaction_summary_timeout_secs: compactionSummaryTimeoutSecs,
    fresh_keep_ratio: freshKeepRatio,
    image_clean_scope: normalizeImageCleanScope(
      obj.image_clean_scope,
      DEFAULT_CONTEXT_COMPACTION_SETTINGS.image_clean_scope,
    ),
    max_single_request_images: normalizeMaxSingleRequestImages(
      obj.max_single_request_images,
      DEFAULT_CONTEXT_COMPACTION_SETTINGS.max_single_request_images,
    ),
    max_history_images: normalizeMaxHistoryImages(
      obj.max_history_images,
      DEFAULT_CONTEXT_COMPACTION_SETTINGS.max_history_images,
    ),
    max_history_image_mb: normalizeMaxHistoryImageMb(
      obj.max_history_image_mb,
      DEFAULT_CONTEXT_COMPACTION_SETTINGS.max_history_image_mb,
    ),
    image_compression_mode: normalizeImageCompressionMode(
      obj.image_compression_mode,
      DEFAULT_CONTEXT_COMPACTION_SETTINGS.image_compression_mode,
    ),
  };
}

export async function getContextCompactionSettings(): Promise<ContextCompactionSettings> {
  const resp = await apiFetch('/api/system/context-settings', { headers: authHeaders() });
  if (!resp.ok) {
    return { ...DEFAULT_CONTEXT_COMPACTION_SETTINGS };
  }
  return normalizeContextCompactionSettings(await resp.json());
}

export async function postContextCompactionSettings(
  settings: ContextCompactionSettingsUpdate,
): Promise<ContextCompactionSettings> {
  const resp = await apiFetch('/api/system/context-settings', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(settings),
  });
  if (!resp.ok) throw new Error('failed to save context compaction settings');
  invalidateBootstrapCache();
  const body = (await resp.json()) as { settings?: ContextCompactionSettings };
  return normalizeContextCompactionSettings(body?.settings ?? settings);
}

/** Trigger a hot-reload of config from disk (POST /config/reload). */
export async function postConfigReload(): Promise<void> {
  const resp = await apiFetch('/config/reload', {
    method: 'POST',
    headers: authHeaders(),
  });
  if (!resp.ok) throw new Error(`config reload failed: ${resp.status}`);
}

export type NetworkSecurityMode = 'local' | 'intranet_https' | 'strict' | 'custom';

export interface NetworkPolicyConfig {
  mode: NetworkSecurityMode;
  allow_loopback: boolean;
  allow_private: boolean;
  allow_link_local: boolean;
  allow_cgnat: boolean;
  allow_whitelist: boolean;
  whitelist: string[];
  require_intranet_https: boolean;
  require_public_https: boolean;
}

export interface NetworkSecurityConfig {
  web_fetch: NetworkPolicyConfig;
  upstream_models: NetworkPolicyConfig;
  /** WebUI 浏览器登录态 / Token 缓存有效期（秒；0 表示不缓存，默认 604800 = 7 天）。 */
  webui_token_ttl_secs?: number;
}

export async function getNetworkSecurity(): Promise<NetworkSecurityConfig> {
  const resp = await apiFetch('/api/config/security/network', { headers: authHeaders() });
  if (!resp.ok) {
    throw new Error(`failed to load network security policy: ${resp.status}`);
  }
  const data: NetworkSecurityConfig = await resp.json();
  if (typeof data.webui_token_ttl_secs === 'number') {
    setClientWebuiTokenTtlSecs(data.webui_token_ttl_secs);
  }
  return data;
}

export async function postNetworkSecurity(
  payload: NetworkSecurityConfig,
): Promise<NetworkSecurityConfig> {
  const resp = await apiFetch('/api/config/security/network', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(payload),
  });
  if (!resp.ok) {
    const text = await resp.text().catch(() => '');
    throw new Error(text || `failed to save network security policy: ${resp.status}`);
  }
  invalidateConfigCache();
  const data: NetworkSecurityConfig = await resp.json();
  if (typeof data.webui_token_ttl_secs === 'number') {
    setClientWebuiTokenTtlSecs(data.webui_token_ttl_secs);
  }
  return data;
}

// --- Extended System Config Modules (Processes/Tools, Network, Notifications/Logs, General) ---

export type WebSearchProviderMode = 'exa' | 'duckduckgo';
export type ProxyMode = 'follow_system' | 'default_proxy' | 'no_proxy';

export interface RuntimeSettingsConfig {
  bash: {
    max_timeout_secs: number;
    wakeup_ladder_secs: [number, number, number];
    pty_pulse_interval_secs: number;
  };
  tool_timeouts: {
    search_secs: number;
    web_request_secs: number;
    mcp_secs: number;
    skill_cmd_secs: number;
    hook_secs: number;
    fs_gate_secs: number;
  };
  mcp_session_idle_ttl_secs: number;
  mcp_initial_connect_wait_secs: number;
  coding: {
    connect_timeout_secs: number;
    open_timeout_secs: number;
    ttft_secs: number;
    transition_secs: number;
    streaming_sliding_secs: number;
    first_token_timeout_retries: number;
  };
  subagent: {
    max_rounds: number;
  };
  tool_output_no_fold_tools: string[];
  web_search: {
    provider: WebSearchProviderMode;
    has_api_key: boolean;
  };
}

export interface RuntimeSettingsUpdatePayload extends Omit<RuntimeSettingsConfig, 'web_search'> {
  web_search: {
    provider: WebSearchProviderMode;
    api_key?: string | null;
    clear_api_key?: boolean;
  };
}

export const DEFAULT_RUNTIME_SETTINGS: RuntimeSettingsConfig = {
  bash: {
    max_timeout_secs: 3600,
    wakeup_ladder_secs: [60, 120, 240],
    pty_pulse_interval_secs: 30,
  },
  tool_timeouts: {
    search_secs: 30,
    web_request_secs: 72,
    mcp_secs: 180,
    skill_cmd_secs: 40,
    hook_secs: 30,
    fs_gate_secs: 36,
  },
  mcp_session_idle_ttl_secs: 600,
  mcp_initial_connect_wait_secs: 20,
  coding: {
    connect_timeout_secs: 10,
    open_timeout_secs: 240,
    ttft_secs: 240,
    transition_secs: 360,
    streaming_sliding_secs: 360,
    first_token_timeout_retries: 20,
  },
  subagent: {
    max_rounds: 300,
  },
  tool_output_no_fold_tools: ['code_explore', 'web_search'],
  web_search: {
    provider: 'exa',
    has_api_key: false,
  },
};

export interface NetworkSettingsConfig {
  proxy: {
    mode: ProxyMode;
    http: string;
    https: string;
    all: string;
    no_proxy: string;
  };
}

export const DEFAULT_NETWORK_SETTINGS: NetworkSettingsConfig = {
  proxy: {
    mode: 'follow_system',
    http: '',
    https: '',
    all: '',
    no_proxy: '',
  },
};

export interface GeneralConfigSettings {
  ai_session_naming: boolean;
  github_logo: boolean;
  auto_update: boolean;
  auto_update_interval_mins: number;
  vision_preprocessor_provider: string | null;
  evaluator_provider: string | null;
}

export const DEFAULT_GENERAL_CONFIG_SETTINGS: GeneralConfigSettings = {
  ai_session_naming: true,
  github_logo: true,
  auto_update: false,
  auto_update_interval_mins: 30,
  vision_preprocessor_provider: null,
  evaluator_provider: null,
};

async function getJsonEndpoint<T>(url: string, label: string): Promise<T> {
  const resp = await apiFetch(url, { headers: authHeaders() });
  if (!resp.ok) {
    throw new Error(`failed to load ${label}: ${resp.status}`);
  }
  return resp.json();
}

async function postJsonEndpoint<TReq, TRes>(url: string, payload: TReq, label: string): Promise<TRes> {
  const resp = await apiFetch(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(payload),
  });
  if (!resp.ok) {
    const text = await resp.text().catch(() => '');
    throw new Error(text || `failed to save ${label}: ${resp.status}`);
  }
  invalidateConfigCache();
  invalidateBootstrapCache();
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent('jeikcode:config-reloaded'));
  }
  return resp.json();
}

export function getRuntimeSettings(): Promise<RuntimeSettingsConfig> {
  return getJsonEndpoint<RuntimeSettingsConfig>('/api/config/runtime', 'runtime settings');
}

export function postRuntimeSettings(
  payload: RuntimeSettingsUpdatePayload,
): Promise<RuntimeSettingsConfig> {
  return postJsonEndpoint<RuntimeSettingsUpdatePayload, RuntimeSettingsConfig>(
    '/api/config/runtime',
    payload,
    'runtime settings',
  );
}

export function getNetworkSettings(): Promise<NetworkSettingsConfig> {
  return getJsonEndpoint<NetworkSettingsConfig>('/api/config/network', 'network settings');
}

export function postNetworkSettings(payload: NetworkSettingsConfig): Promise<NetworkSettingsConfig> {
  return postJsonEndpoint<NetworkSettingsConfig, NetworkSettingsConfig>(
    '/api/config/network',
    payload,
    'network settings',
  );
}

export function getGeneralConfigSettings(): Promise<GeneralConfigSettings> {
  return getJsonEndpoint<GeneralConfigSettings>('/api/config/general', 'general settings');
}

export function postGeneralConfigSettings(
  payload: Partial<GeneralConfigSettings>,
): Promise<GeneralConfigSettings> {
  return postJsonEndpoint<Partial<GeneralConfigSettings>, GeneralConfigSettings>(
    '/api/config/general',
    payload,
    'general settings',
  );
}

// --- Projects types ---

export interface ProjectInfo {
  hash: string;
  name: string;
  working_dir: string;
  description?: string;
  session_count: number;
  created_at: number;
  last_updated: number;
}

export async function getProjects(): Promise<ProjectInfo[]> {
  const resp = await apiFetch('/projects', { headers: authHeaders() });
  if (!resp.ok) throw new Error(`list projects failed: ${resp.status}`);
  const body: unknown = await resp.json();
  if (!Array.isArray(body)) throw new Error('list projects returned an invalid payload');
  return (body as ProjectInfo[]).map(normalizeProjectInfo);
}

export interface SidebarProjects {
  hidden: string[];
  pinned: ProjectInfo[];
  pinned_projects?: Record<string, number>;
  pinned_sessions?: Record<string, number>;
  locked_projects?: Record<string, number>;
  locked_sessions?: Record<string, number>;
}

let sidebarBroadcastChannel: BroadcastChannel | null = null;
function getSidebarBroadcastChannel(): BroadcastChannel | null {
  if (typeof window === 'undefined' || typeof BroadcastChannel === 'undefined') return null;
  if (!sidebarBroadcastChannel) {
    try {
      sidebarBroadcastChannel = new BroadcastChannel('jeikcode_sidebar_projects');
    } catch {
      /* BroadcastChannel unavailable in some sandbox contexts */
    }
  }
  return sidebarBroadcastChannel;
}

/** Same-browser tabs plus a refetch hint. Other machines follow `/events` `sidebar_projects`. */
export function broadcastSidebarProjects(): void {
  if (typeof window === 'undefined') return;
  window.dispatchEvent(new CustomEvent('jeikcode:sidebar_projects'));
  try {
    getSidebarBroadcastChannel()?.postMessage({ type: 'refresh' });
  } catch {
    /* ignore */
  }
}

export async function getSidebarProjects(): Promise<SidebarProjects> {
  const resp = await apiFetch('/projects/sidebar', { headers: authHeaders() });
  if (!resp.ok) throw new Error(`sidebar projects failed: ${resp.status}`);
  const body = await resp.json() as Partial<SidebarProjects>;
  return parseSidebarProjects(body);
}

function parsePinRecord(raw: unknown): Record<string, number> {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return {};
  const out: Record<string, number> = {};
  for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
    if (k && typeof v === 'number' && Number.isFinite(v) && v > 0) {
      out[k] = v;
    }
  }
  return out;
}

function parseLockRecord(raw: unknown): Record<string, number> | undefined {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return undefined;
  const out: Record<string, number> = {};
  for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
    if (k && typeof v === 'number' && Number.isFinite(v) && v >= 0) {
      out[k] = Math.round(v);
    }
  }
  return out;
}

function parseSidebarProjects(body: Partial<SidebarProjects> | null | undefined): SidebarProjects {
  return {
    hidden: Array.isArray(body?.hidden) ? body.hidden.filter((h) => typeof h === 'string') : [],
    pinned: Array.isArray(body?.pinned) ? body.pinned.map(normalizeProjectInfo) : [],
    pinned_projects: parsePinRecord(body?.pinned_projects),
    pinned_sessions: parsePinRecord(body?.pinned_sessions),
    ...(body && 'locked_projects' in body
      ? { locked_projects: parseLockRecord(body.locked_projects) ?? {} }
      : {}),
    ...(body && 'locked_sessions' in body
      ? { locked_sessions: parseLockRecord(body.locked_sessions) ?? {} }
      : {}),
  };
}

export interface PurgeSidebarProjectResponse {
  ok: boolean;
  job_id: string;
  status: 'purging' | 'completed';
  queued_sessions: number;
  stopped_chats: number;
  stopped_bg_tasks: number;
  stopped_fg_tasks: number;
  sidebar: SidebarProjects;
}

export async function hideSidebarProject(hash: string): Promise<SidebarProjects> {
  const resp = await apiFetch('/projects/sidebar/hide', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ hash }),
  });
  if (!resp.ok) throw new Error(`hide project failed: ${resp.status}`);
  const body = await resp.json() as Partial<SidebarProjects>;
  broadcastSidebarProjects();
  return parseSidebarProjects(body);
}

/**
 * 从侧栏移除项目并异步并发清空该项目内全部会话，强制停止与取消
 * 关联的活跃对话、磁盘会话数据以及全部前/后台任务（非阻塞立即返回）。
 */
export async function purgeSidebarProject(hash: string): Promise<PurgeSidebarProjectResponse> {
  projectSessionsEtagCache.delete(hash);
  invalidateApiGetCache('/sessions');
  invalidateApiGetCache('/projects');
  const resp = await apiFetch('/projects/sidebar/purge', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ hash, clear_sessions: true, force_stop: true }),
  });
  if (!resp.ok) throw new Error(`purge project failed: ${resp.status}`);
  const body = await resp.json() as Partial<PurgeSidebarProjectResponse>;
  broadcastSidebarProjects();
  return {
    ok: body.ok !== false,
    job_id: typeof body.job_id === 'string' ? body.job_id : '',
    status: body.status === 'completed' ? 'completed' : 'purging',
    queued_sessions: Number(body.queued_sessions) || 0,
    stopped_chats: Number(body.stopped_chats) || 0,
    stopped_bg_tasks: Number(body.stopped_bg_tasks) || 0,
    stopped_fg_tasks: Number(body.stopped_fg_tasks) || 0,
    sidebar: parseSidebarProjects(body.sidebar),
  };
}

/** Pin a directory into the shared sidebar and clear any hide flag. */
export async function showSidebarProject(path: string): Promise<ProjectInfo> {
  const resp = await apiFetch('/projects/sidebar/show', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ path: stripExtendedPathPrefix(path) }),
  });
  if (!resp.ok) {
    const e = await resp.json().catch(() => ({})) as { error?: string };
    throw new Error(e.error || `show project failed: ${resp.status}`);
  }
  const body = await resp.json() as ProjectInfo;
  if (body.working_dir) body.working_dir = stripExtendedPathPrefix(body.working_dir);
  broadcastSidebarProjects();
  return body;
}

/** Put a hidden project back. Used when a session in it is still running. */
export async function revealSidebarProject(hash: string): Promise<SidebarProjects> {
  const resp = await apiFetch('/projects/sidebar/reveal', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ hash }),
  });
  if (!resp.ok) throw new Error(`reveal project failed: ${resp.status}`);
  const body = await resp.json() as Partial<SidebarProjects>;
  broadcastSidebarProjects();
  return parseSidebarProjects(body);
}

/** Pin or unpin a project in the shared sidebar (independent from session pins). */
export async function pinSidebarProject(hash: string, pinned: boolean): Promise<SidebarProjects> {
  const resp = await apiFetch('/projects/sidebar/pin-project', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ hash, pinned }),
  });
  if (!resp.ok) throw new Error(`pin project failed: ${resp.status}`);
  const body = await resp.json() as Partial<SidebarProjects>;
  broadcastSidebarProjects();
  return parseSidebarProjects(body);
}

/** Pin or unpin a session in the shared sidebar (independent from project pins). */
export async function pinSidebarSession(sessionId: string, pinned: boolean): Promise<SidebarProjects> {
  const resp = await apiFetch('/projects/sidebar/pin-session', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ session_id: sessionId, pinned }),
  });
  if (!resp.ok) throw new Error(`pin session failed: ${resp.status}`);
  const body = await resp.json() as Partial<SidebarProjects>;
  broadcastSidebarProjects();
  return parseSidebarProjects(body);
}

/** Persist custom order within the pinned projects or pinned sessions zone. */
export async function reorderSidebarPins(opts: {
  pinned_projects?: Record<string, number>;
  pinned_sessions?: Record<string, number>;
}): Promise<SidebarProjects | null> {
  const resp = await apiFetch('/projects/sidebar/reorder-pins', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(opts),
  });
  if (resp.status === 404 || resp.status === 405) return null;
  if (!resp.ok) throw new Error(`reorder sidebar pins failed: ${resp.status}`);
  const body = await resp.json() as Partial<SidebarProjects>;
  broadcastSidebarProjects();
  return parseSidebarProjects(body);
}

/** Persist locked slot positions for unpinned projects or sessions across instances. */
export async function updateSidebarLockedSlots(opts: {
  locked_projects?: Record<string, number>;
  locked_sessions?: Record<string, number>;
}): Promise<SidebarProjects | null> {
  const resp = await apiFetch('/projects/sidebar/lock-slots', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(opts),
  });
  if (resp.status === 404 || resp.status === 405) return null;
  if (!resp.ok) throw new Error(`update sidebar locked slots failed: ${resp.status}`);
  const body = await resp.json() as Partial<SidebarProjects>;
  broadcastSidebarProjects();
  return parseSidebarProjects(body);
}

// --- Current project state ---

export interface ProjectState {
  working_dir: string;
  previous_dir?: string;
  recent_dirs?: string[];
  name?: string;
  // Physical session-bucket hash for `working_dir`. The sidebar scopes its
  // list by this (not the mutable `working_dir` string) so sessions whose
  // stored working_dir was restamped can't leak across projects.
  project_hash?: string;
}

export async function getProject(): Promise<ProjectState> {
  const resp = await apiFetch('/project', { headers: authHeaders() });
  if (!resp.ok) throw new Error(`get project failed: ${resp.status}`);
  return normalizeProjectState((await resp.json()) as ProjectState);
}

// --- MCP server status ---

export interface McpServerInfo {
  name: string;
  status: string;
  tool_count?: number;
  error?: string;
}

export interface McpStatusInfo {
  servers: McpServerInfo[];
  /** Whether the current project is trusted for MCP. Absent on older daemons — treat as untrusted. */
  trusted?: boolean;
  /** Names of MCP servers withheld because the project is untrusted. Absent on older daemons — treat as empty. */
  blocked?: string[];
}

export async function getMcpStatus(
  workingDir?: string,
  scope?: SettingsConfigScope,
): Promise<McpStatusInfo> {
  const params = new URLSearchParams();
  if (scope) params.set('scope', scope);
  if (workingDir && scope !== 'global') {
    params.set('working_dir', stripExtendedPathPrefix(workingDir));
  }
  const qs = params.toString();
  const resp = await apiFetch(`/mcp/status${qs ? `?${qs}` : ''}`, { headers: authHeaders() });
  if (!resp.ok) throw new Error(`mcp status failed: ${resp.status}`);
  return resp.json();
}

/** Re-read mcp.json and remount MCP servers (POST /mcp/reload). */
export async function postMcpReload(
  workingDir?: string,
): Promise<{ ok: boolean; status?: string; runtime_reloaded?: boolean; deferred?: boolean }> {
  const cleanWd = workingDir ? stripExtendedPathPrefix(workingDir) : undefined;
  const resp = await apiFetch('/mcp/reload', {
    method: 'POST',
    headers: cleanWd ? { 'Content-Type': 'application/json', ...authHeaders() } : authHeaders(),
    ...(cleanWd ? { body: JSON.stringify({ working_dir: cleanWd }) } : {}),
  });
  const data = await resp.json().catch(() => null);
  if (!resp.ok) throw new Error(data?.error || `mcp reload failed: ${resp.status}`);
  invalidateCapabilitiesCache();
  return data ?? { ok: true };
}

/** Trust the target (or current) project for MCP servers, then rebuild the MCP registry. */
export async function postLiveMcpTrust(
  workingDir?: string,
): Promise<{ ok: boolean; trusted?: boolean; reloaded?: boolean; deferred?: boolean; error?: string }> {
  const cleanWd = workingDir ? stripExtendedPathPrefix(workingDir) : undefined;
  const resp = await apiFetch('/chat/mcp/trust', {
    method: 'POST',
    headers: cleanWd ? { 'Content-Type': 'application/json', ...authHeaders() } : authHeaders(),
    ...(cleanWd ? { body: JSON.stringify({ working_dir: cleanWd }) } : {}),
  });
  const data = await resp.json().catch(() => null);
  if (!resp.ok) {
    return { ok: false, error: data?.error || `HTTP ${resp.status}` };
  }
  invalidateCapabilitiesCache();
  return data ?? { ok: true };
}

// --- User-invocable skills (for the input "+" attach menu) ---

export interface SkillInfo {
  name: string;
  description: string;
}

export async function getSkills(workingDir?: string): Promise<SkillInfo[]> {
  const params = new URLSearchParams();
  if (workingDir) params.set('working_dir', stripExtendedPathPrefix(workingDir));
  const qs = params.toString();
  const resp = await apiFetch(`/skills${qs ? `?${qs}` : ''}`, { headers: authHeaders() });
  if (!resp.ok) throw new Error(`get skills failed: ${resp.status}`);
  const data: unknown = await resp.json();
  if (!Array.isArray(data)) throw new Error('get skills returned an invalid payload');
  return data as SkillInfo[];
}

// --- User-invoked slash commands (custom `commands/*.md`) ---

export type CommandArgsRequirement = 'required' | 'optional' | 'none';

export interface CommandInfo {
  name: string;
  description: string;
  args_requirement: CommandArgsRequirement;
}

export async function getCommands(workingDir?: string): Promise<CommandInfo[]> {
  const params = new URLSearchParams();
  if (workingDir) params.set('working_dir', stripExtendedPathPrefix(workingDir));
  const qs = params.toString();
  const resp = await apiFetch(`/commands${qs ? `?${qs}` : ''}`, { headers: authHeaders() });
  if (!resp.ok) throw new Error(`get commands failed: ${resp.status}`);
  const data: unknown = await resp.json();
  if (!Array.isArray(data)) throw new Error('get commands returned an invalid payload');
  return data as CommandInfo[];
}

// --- Unified capabilities (MCP servers + skills, GLOBAL + PROJECT scopes) ---

export type CapKind = 'mcp' | 'skill';
export type CapScope = 'global' | 'project';

export interface CapabilityItem {
  kind: CapKind;
  /** Stable identity for the toggle endpoint (MCP server name / skill registry name). */
  id: string;
  /** Human-facing name (skills show the bare name). */
  name: string;
  description: string;
  global_disabled: boolean;
  project_disabled: boolean;
  /** Explicit project override (`true` disabled, `false` enabled, `null` inherits global). */
  project_override?: boolean | null;
  /** The state the runtime applies (project override wins over global). */
  effective_disabled: boolean;
  /** MCP only: connection status (connected / connecting / error / disconnected). */
  status?: string;
  /** MCP only: tool count when connected. */
  tool_count?: number;
  /** MCP only: connection error. */
  error?: string;
  /** Skills only: the folder that owns the skill (for "reveal in explorer"). */
  dir?: string;
  /** Skills only: absolute path to SKILL.md (for opening in right-side PreviewPanel). */
  skill_file?: string;
  /** Owning configuration scope (`global`, `workspace`, or `plugin`). */
  source_scope?: 'global' | 'workspace' | 'plugin';
  /** False for read-only installed plugin skills. */
  editable?: boolean;
  /** Added/updated epoch-ms timestamp used for newest-first sorting. */
  updated_at?: number;
  /** Skills only: the project-scope state file IS the global one (home project).
   *  Both toggles would edit one file, so the project toggle is hidden. */
  project_scope_shared?: boolean;
}

/** GET /capabilities — one unified list for the sidebar's MCP + skills menus. */
/**
 * Unified MCP + skills inventory. `workingDir` asks about the project of the
 * session being VIEWED — after a restart the daemon's own project may still be
 * its launch directory, and without this the panel would show (and toggle)
 * another project's servers and skills.
 */
export async function getCapabilities(workingDir?: string): Promise<CapabilityItem[]> {
  const cleanWd = workingDir ? stripExtendedPathPrefix(workingDir) : '';
  const q = cleanWd ? `?working_dir=${encodeURIComponent(cleanWd)}` : '';
  const resp = await apiFetch(`/capabilities${q}`, { headers: authHeaders() });
  if (!resp.ok) throw new Error(`capabilities failed: ${resp.status}`);
  const body = await resp.json() as { items?: CapabilityItem[] };
  return body.items ?? [];
}

/**
 * POST /capabilities/toggle — persist a capability's disabled flag at one scope and
 * rebuild capabilities so the change lands in the very next prompt.
 */
export async function toggleCapability(
  kind: CapKind,
  id: string,
  scope: CapScope,
  disabled: boolean,
  workingDir?: string,
): Promise<{ ok: boolean; error?: string; runtime_reloaded?: boolean }> {
  const cleanWd = workingDir ? stripExtendedPathPrefix(workingDir) : workingDir;
  const resp = await apiFetch('/capabilities/toggle', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ kind, id, scope, disabled, working_dir: cleanWd }),
  });
  const data = await resp.json().catch(() => null);
  if (!resp.ok) {
    return { ok: false, error: data?.error || `toggle failed: ${resp.status}` };
  }
  invalidateCapabilitiesCache();
  return data ?? { ok: true };
}

// --- Settings Visual Editors: MCP, Skills & Prompts ---

export type SettingsConfigScope = 'global' | 'workspace';

export interface McpServerConfigEntry {
  name: string;
  transport: 'stdio' | 'http';
  command?: string;
  args?: string[];
  env?: Record<string, string>;
  url?: string;
  headers?: Record<string, string>;
  auth?: unknown;
  disabled?: boolean;
  trust?: boolean;
  autoApprove?: string[];
  maxConcurrentCalls?: number;
  scope?: 'project' | 'session' | 'global';
  timeout_ms?: number;
  description?: string;
  addedAt?: number;
  extra?: Record<string, unknown>;
}

export interface McpConfigResponse {
  scope: SettingsConfigScope;
  path: string;
  working_dir?: string;
  stamp?: string;
  exists: boolean;
  raw_json: string;
  servers: McpServerConfigEntry[];
  statuses?: Record<string, { status: string; tool_count?: number; error?: string }>;
  trusted?: boolean;
  blocked?: string[];
  parse_error?: string;
}

export async function getMcpStamp(
  scope: SettingsConfigScope,
  workingDir?: string,
): Promise<{ stamp: string }> {
  const params = new URLSearchParams({ scope });
  if (workingDir && scope !== 'global') params.set('working_dir', stripExtendedPathPrefix(workingDir));
  const resp = await apiFetch(`/api/mcp/stamp?${params.toString()}`, { headers: authHeaders() });
  if (!resp.ok) throw new Error(`get mcp stamp failed: ${resp.status}`);
  return resp.json();
}

export async function getMcpConfig(
  scope: SettingsConfigScope,
  workingDir?: string,
  opts?: { defaults?: boolean },
): Promise<McpConfigResponse> {
  const params = new URLSearchParams({ scope });
  if (workingDir && scope !== 'global') params.set('working_dir', stripExtendedPathPrefix(workingDir));
  if (opts?.defaults) params.set('defaults', '1');
  const resp = await apiFetch(`/api/mcp/config?${params.toString()}`, { headers: authHeaders() });
  if (!resp.ok) throw new Error(`get mcp config failed: ${resp.status}`);
  return resp.json();
}

export async function saveMcpConfig(
  scope: SettingsConfigScope,
  payload: { raw_json?: string; servers?: McpServerConfigEntry[] },
  workingDir?: string,
): Promise<{ ok: boolean; error?: string; config?: McpConfigResponse }> {
  const resp = await apiFetch('/api/mcp/config', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      scope,
      working_dir: workingDir ? stripExtendedPathPrefix(workingDir) : undefined,
      ...payload,
    }),
  });
  const data = await resp.json().catch(() => null);
  if (!resp.ok) throw new Error(data?.error || `save mcp config failed: ${resp.status}`);
  invalidateCapabilitiesCache();
  return data;
}

export interface SkillFileInfo {
  id: string;
  name: string;
  description: string;
  dir: string;
  skill_file: string;
  source_scope: 'global' | 'workspace' | 'plugin';
  editable: boolean;
  content: string;
  global_disabled: boolean;
  project_disabled: boolean;
  project_override?: boolean | null;
  effective_disabled: boolean;
  updated_at?: number;
}

export interface SkillsConfigResponse {
  scope: SettingsConfigScope;
  path: string;
  working_dir?: string;
  stamp?: string;
  project_scope_shared?: boolean;
  exists: boolean;
  raw_json: string;
  disabled: string[];
  enabled?: string[];
  skills: SkillFileInfo[];
}

export async function getSkillsStamp(
  scope: SettingsConfigScope,
  workingDir?: string,
): Promise<{ stamp: string }> {
  const params = new URLSearchParams({ scope });
  if (workingDir && scope !== 'global') params.set('working_dir', stripExtendedPathPrefix(workingDir));
  const resp = await apiFetch(`/api/skills/stamp?${params.toString()}`, { headers: authHeaders() });
  if (!resp.ok) throw new Error(`get skills stamp failed: ${resp.status}`);
  return resp.json();
}

export async function getSkillsConfig(
  scope: SettingsConfigScope,
  workingDir?: string,
  opts?: { defaults?: boolean },
): Promise<SkillsConfigResponse> {
  const params = new URLSearchParams({ scope });
  if (workingDir && scope !== 'global') params.set('working_dir', stripExtendedPathPrefix(workingDir));
  if (opts?.defaults) params.set('defaults', '1');
  const resp = await apiFetch(`/api/skills/config?${params.toString()}`, { headers: authHeaders() });
  if (!resp.ok) throw new Error(`get skills config failed: ${resp.status}`);
  return resp.json();
}

export async function saveSkillsConfig(
  scope: SettingsConfigScope,
  payload: { raw_json?: string; disabled?: string[]; enabled?: string[] },
  workingDir?: string,
): Promise<{ ok: boolean; error?: string; config?: SkillsConfigResponse }> {
  const resp = await apiFetch('/api/skills/config', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      scope,
      working_dir: workingDir ? stripExtendedPathPrefix(workingDir) : undefined,
      ...payload,
    }),
  });
  const data = await resp.json().catch(() => null);
  if (!resp.ok) throw new Error(data?.error || `save skills config failed: ${resp.status}`);
  invalidateCapabilitiesCache();
  return data;
}

export async function saveSkillMarkdown(
  payload: { scope: SettingsConfigScope; id?: string; name: string; content: string; working_dir?: string; create?: boolean },
): Promise<{ ok: boolean; error?: string; config?: SkillsConfigResponse }> {
  const resp = await apiFetch('/api/skills/file', {
    method: payload.create ? 'POST' : 'PUT',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      ...payload,
      working_dir: payload.working_dir ? stripExtendedPathPrefix(payload.working_dir) : undefined,
    }),
  });
  const data = await resp.json().catch(() => null);
  if (!resp.ok) throw new Error(data?.error || `save skill file failed: ${resp.status}`);
  invalidateCapabilitiesCache();
  return data;
}

export async function deleteMcpServer(
  name: string,
  opts?: { global?: boolean; workingDir?: string },
): Promise<{ ok: boolean; error?: string; removed?: boolean }> {
  const params = new URLSearchParams();
  if (typeof opts?.global === 'boolean') params.set('global', String(opts.global));
  if (opts?.workingDir) params.set('project_dir', stripExtendedPathPrefix(opts.workingDir));
  const qs = params.toString();
  const resp = await apiFetch(`/api/mcp/${encodeURIComponent(name)}${qs ? `?${qs}` : ''}`, {
    method: 'DELETE',
    headers: authHeaders(),
  });
  const data = await resp.json().catch(() => null);
  if (!resp.ok) {
    throw new Error(data?.error || `delete mcp server failed: ${resp.status}`);
  }
  invalidateCapabilitiesCache();
  return data ?? { ok: true, removed: true };
}

export async function deleteSkillFile(
  payload: { scope: SettingsConfigScope; id: string; working_dir?: string },
): Promise<{ ok: boolean; error?: string; config?: SkillsConfigResponse }> {
  const resp = await apiFetch('/api/skills/file', {
    method: 'DELETE',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      ...payload,
      working_dir: payload.working_dir ? stripExtendedPathPrefix(payload.working_dir) : undefined,
    }),
  });
  const data = await resp.json().catch(() => null);
  if (!resp.ok) throw new Error(data?.error || `delete skill failed: ${resp.status}`);
  invalidateCapabilitiesCache();
  return data;
}

export async function importSkillPackage(
  payload: { source_dir: string; scope?: SettingsConfigScope; working_dir?: string },
): Promise<{ ok: boolean; imported_name?: string; error?: string; config?: SkillsConfigResponse }> {
  const resp = await apiFetch('/api/skills/import', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      ...payload,
      source_dir: stripExtendedPathPrefix(payload.source_dir),
      working_dir: payload.working_dir ? stripExtendedPathPrefix(payload.working_dir) : undefined,
    }),
  });
  const data = await resp.json().catch(() => null);
  if (!resp.ok) throw new Error(data?.error || `import skill failed: ${resp.status}`);
  invalidateCapabilitiesCache();
  return data;
}

export interface PromptBlockItem {
  id: string;
  label: string;
  tag?: string;
  role: 'system' | 'user';
  kind: 'core_locked' | 'core_editable' | 'context_file' | 'runtime_readonly' | 'custom';
  source: 'builtin' | 'global' | 'workspace' | 'runtime';
  file_path?: string;
  readonly: boolean;
  deletable: boolean;
  resettable?: boolean;
  enabled: boolean;
  content: string;
  default_content?: string;
}

export interface UserInputWrapTemplate {
  file_path: string;
  source: 'global' | 'workspace' | 'builtin';
  content: string;
}

export interface FirstUserQueryTemplate {
  file_path: string;
  source: 'global' | 'workspace' | 'builtin';
  content?: string;
  prefix: string;
  suffix: string;
  system_reminder_preview: string;
}

export interface PromptsConfigResponse {
  scope: SettingsConfigScope;
  working_dir?: string;
  stamp?: string;
  system_blocks: PromptBlockItem[];
  user_input_wrap?: UserInputWrapTemplate;
  user_blocks: PromptBlockItem[];
  first_user_query: FirstUserQueryTemplate;
}

export async function getPromptsStamp(
  scope: SettingsConfigScope,
  workingDir?: string,
): Promise<{ stamp: string }> {
  const params = new URLSearchParams({ scope });
  if (workingDir) params.set('working_dir', stripExtendedPathPrefix(workingDir));
  const resp = await apiFetch(`/api/prompts/stamp?${params.toString()}`, { headers: authHeaders() });
  if (!resp.ok) throw new Error(`get prompts stamp failed: ${resp.status}`);
  return resp.json();
}

export async function getPromptsConfig(
  scope: SettingsConfigScope,
  workingDir?: string,
  opts?: { defaults?: boolean },
): Promise<PromptsConfigResponse> {
  const params = new URLSearchParams({ scope });
  if (workingDir) params.set('working_dir', stripExtendedPathPrefix(workingDir));
  if (opts?.defaults) params.set('defaults', '1');
  const resp = await apiFetch(`/api/prompts/config?${params.toString()}`, { headers: authHeaders() });
  if (!resp.ok) throw new Error(`get prompts config failed: ${resp.status}`);
  return resp.json();
}

export async function savePromptsConfig(
  scope: SettingsConfigScope,
  payload: {
    system_blocks: PromptBlockItem[];
    user_input_wrap?: { content: string };
    user_blocks: PromptBlockItem[];
    first_user_query: { content?: string; prefix: string; suffix: string };
  },
  workingDir?: string,
): Promise<{ ok: boolean; error?: string; config?: PromptsConfigResponse }> {
  const resp = await apiFetch('/api/prompts/config', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      scope,
      working_dir: workingDir ? stripExtendedPathPrefix(workingDir) : undefined,
      ...payload,
    }),
  });
  const data = await resp.json().catch(() => null);
  if (!resp.ok) throw new Error(data?.error || `save prompts config failed: ${resp.status}`);
  invalidateCapabilitiesCache();
  return data;
}

// --- Remote access (蒲公英 / Oray PGY) status ---

export interface PgyInfo {
  installed: boolean;
  ipv4: string | null;
}

export interface TunnelStatus {
  bind_host: string;
  port: number;
  /** server bound to a non-loopback address (reachable by other devices) */
  reachable: boolean;
  pgy: PgyInfo;
  /** ready-to-use remote URL (蒲公英 ip + token); null when not usable */
  remote_url: string | null;
  /** SVG string of the QR code for remote_url; null when not usable */
  qr_svg: string | null;
}

export async function getTunnelStatus(): Promise<TunnelStatus> {
  const resp = await apiFetch('/tunnel/status', { headers: authHeaders() });
  if (!resp.ok) throw new Error(`tunnel status failed: ${resp.status}`);
  return resp.json();
}

// --- Provider CRUD ---

export interface CreateProviderBody {
  name: string;
  type: string; // chat-completions | responses | anthropic | gemini (plus legacy aliases)
  model: string;
  account?: string;
  endpoint?: string;
  allow_duplicate?: boolean;
  api_key?: string;
  base_url?: string;
  context_window?: number;
  max_tokens?: number | null;
  supports_vision?: boolean;
  supports_video?: boolean;
  supports_audio?: boolean;
  supports_rich_media?: boolean;
  reasoning_model?: boolean;
  reasoning_effort?: string | null;
  reasoning_levels?: string[] | null;
  reasoning_history?: string | null;
  thinking_enabled?: boolean | null;
  thinking_type?: string | null;
  thinking_budget?: number | null;
  set_default?: boolean;
}

export async function createProvider(body: CreateProviderBody): Promise<ProviderInfo> {
  const r = await apiFetch('/providers', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  if (!r.ok) { const e = await r.json().catch(() => ({})); throw new Error((e as any).error || `HTTP ${r.status}`); }
  return r.json();
}

export async function getProviderCatalog(): Promise<ProviderCatalog> {
  const r = await apiFetch('/provider-catalog', { headers: authHeaders() });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
  return r.json();
}

export async function setupProvider(body: ProviderSetupRequest): Promise<ProviderSetupResult> {
  const r = await apiFetch('/provider-setup', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
  return r.json();
}

export async function getProviderEndpoints(): Promise<EndpointInfo[]> {
  const r = await apiFetch('/provider-endpoints', { headers: authHeaders() });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
  const data = await r.json();
  return Array.isArray(data?.endpoints) ? data.endpoints as EndpointInfo[] : [];
}

export async function createProviderEndpoint(body: ProviderSetupEndpoint & { set_default?: boolean }): Promise<{ id: string }> {
  const r = await apiFetch('/provider-endpoints', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
  return r.json();
}

export async function updateProviderEndpoint(id: string, body: ProviderSetupEndpoint & { set_default?: boolean }): Promise<void> {
  const r = await apiFetch(`/provider-endpoints/${encodeURIComponent(id)}`, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
}

export async function deleteProviderEndpoint(id: string): Promise<void> {
  const r = await apiFetch(`/provider-endpoints/${encodeURIComponent(id)}`, {
    method: 'DELETE',
    headers: authHeaders(),
  });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
}

/** POST /providers/:name/clone —— 服务端 1:1 复制模型配置（保留隐藏字段，自动追加 `-2` 等后缀）。 */
export async function cloneProvider(name: string): Promise<ProviderInfo> {
  const r = await apiFetch(`/providers/${encodeURIComponent(name)}/clone`, {
    method: 'POST',
    headers: authHeaders(),
  });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
  return r.json();
}

export async function deleteProvider(name: string): Promise<void> {
  const r = await apiFetch(`/providers/${encodeURIComponent(name)}`, { method: 'DELETE', headers: authHeaders() });
  if (!r.ok) { const e = await r.json().catch(() => ({})); throw new Error((e as any).error || `HTTP ${r.status}`); }
}

export interface UpdateProviderBody {
  name?: string;
  allow_duplicate?: boolean;
  type?: string;
  model?: string;
  account?: string;
  endpoint?: string | null;
  clear_context_window?: boolean;
  api_key?: string;
  base_url?: string;
  context_window?: number;
  max_tokens?: number | null;
  clear_max_tokens?: boolean;
  supports_vision?: boolean | null;
  clear_supports_vision?: boolean;
  supports_video?: boolean | null;
  clear_supports_video?: boolean;
  supports_audio?: boolean | null;
  clear_supports_audio?: boolean;
  supports_rich_media?: boolean | null;
  clear_supports_rich_media?: boolean;
  reasoning_model?: boolean | null;
  reasoning_effort?: string | null;
  reasoning_levels?: string[] | null;
  reasoning_history?: string | null;
  thinking_enabled?: boolean | null;
  thinking_type?: string | null;
  thinking_budget?: number | null;
}

/** PATCH /providers/:name —— 部分更新已有 provider（可改名：body.name 传新名）。 */
export async function updateProvider(name: string, body: UpdateProviderBody): Promise<ProviderInfo> {
  const r = await apiFetch(`/providers/${encodeURIComponent(name)}`, {
    method: 'PATCH',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  if (!r.ok) { const e = await r.json().catch(() => ({})); throw new Error((e as any).error || `HTTP ${r.status}`); }
  return r.json();
}

export interface CreateOrUpdateAccountBody {
  id?: string;
  deduplicate?: boolean;
  type?: string;
  provider?: string;
  protocol?: string;
  default_endpoint?: string;
  base_url?: string;
  api_key?: string;
  clear_api_key?: boolean;
  clear_base_url?: boolean;
  skip_tls_verify?: boolean;
}

/** POST /provider-accounts —— 新建提供商账号，若同名已存在由服务端自动追加 `-2` 后缀。 */
export async function createAccount(body: CreateOrUpdateAccountBody): Promise<AccountInfo> {
  const r = await apiFetch('/provider-accounts', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
  return r.json();
}

export async function createOrUpdateAccount(
  id: string,
  body: CreateOrUpdateAccountBody,
): Promise<AccountInfo> {
  const r = await apiFetch(`/provider-accounts/${encodeURIComponent(id)}`, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
  return r.json();
}

/** POST /provider-accounts/:id/clone —— 服务端 1:1 复制提供商账号、端点与模型（不暴露 API Key）。 */
export async function cloneAccount(id: string): Promise<AccountInfo> {
  const r = await apiFetch(`/provider-accounts/${encodeURIComponent(id)}/clone`, {
    method: 'POST',
    headers: authHeaders(),
  });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
  return r.json();
}

export async function deleteAccount(id: string): Promise<void> {
  const r = await apiFetch(`/provider-accounts/${encodeURIComponent(id)}`, {
    method: 'DELETE',
    headers: authHeaders(),
  });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
}

export type CapabilitySource =
  | 'vendor_list'
  | 'models_dev'
  | 'name_inference'
  | 'unknown';

export interface UpstreamModel {
  id: string;
  name?: string;
  context_window?: number;
  max_output_tokens?: number;
  input_modalities?: string[];
  output_modalities?: string[];
  reasoning_levels?: string[];
  reasoning_model?: boolean;
  supported_endpoints?: string[];
  /** Whether this endpoint is the recommended route for the model. */
  recommended_endpoint?: boolean;
}

export interface ModelCapabilities {
  context_window: number | null;
  max_output_tokens: number | null;
  supports_vision: boolean | null;
  supports_video: boolean | null;
  supports_audio: boolean | null;
  supports_rich_media: boolean | null;
  reasoning_model: boolean | null;
  reasoning_levels: string[] | null;
  context_window_source: CapabilitySource;
  max_output_tokens_source: CapabilitySource;
  supports_vision_source: CapabilitySource;
  supports_video_source: CapabilitySource;
  supports_audio_source: CapabilitySource;
  supports_rich_media_source: CapabilitySource;
  reasoning_model_source: CapabilitySource;
  reasoning_levels_source: CapabilitySource;
}

/** POST /providers/upstream-models — 拉取 chat-completions/responses/anthropic/gemini 上游模型列表。 */
export async function fetchUpstreamModels(body: {
  protocol?: string;
  base_url?: string;
  api_key?: string;
  /** 已有提供商账号：表单密钥为空时由服务端继承账号密钥。 */
  account?: string;
  endpoint?: string;
  provider_name?: string;
  skip_tls_verify?: boolean;
}): Promise<UpstreamModel[]> {
  const r = await apiFetch('/providers/upstream-models', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
  const data = await r.json();
  if (Array.isArray(data?.entries)) return data.entries as UpstreamModel[];
  return Array.isArray(data?.models)
    ? (data.models as unknown[]).filter((id): id is string => typeof id === 'string').map((id) => ({ id }))
    : [];
}

/** POST /providers/model-capabilities — 纯本地查询选中模型的能力推荐，不发额外网络请求。 */
export async function fetchModelCapabilities(body: {
  protocol?: string;
  base_url?: string;
  account?: string;
  endpoint?: string;
  provider_name?: string;
  skip_tls_verify?: boolean;
  model: string;
}): Promise<ModelCapabilities> {
  const r = await apiFetch('/providers/model-capabilities', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  const data = await r.json().catch(() => ({}));
  if (!r.ok) {
    throw new Error((data as any)?.error || `HTTP ${r.status}`);
  }
  return data as ModelCapabilities;
}

export interface UpstreamProbeResult {
  ok: boolean;
  latency_ms: number;
  error?: string;
}

/** POST /providers/upstream-models {probe:true} — 用当前账号的 key/url 按协议发一次极小「Hi」探活。 */
export async function probeUpstreamModel(body: {
  protocol?: string;
  base_url?: string;
  api_key?: string;
  /** 已有提供商账号：服务端继承其 key / base_url / 协议。 */
  account?: string;
  endpoint?: string;
  provider_name?: string;
  skip_tls_verify?: boolean;
  model: string;
}): Promise<UpstreamProbeResult> {
  const r = await apiFetch('/providers/upstream-models', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ ...body, probe: true }),
  });
  const data = await r.json().catch(() => ({}));
  if (!r.ok) {
    throw new Error((data as any)?.error || `HTTP ${r.status}`);
  }
  return {
    ok: data?.ok === true,
    latency_ms: typeof data?.latency_ms === 'number' ? data.latency_ms : 0,
    error: typeof data?.error === 'string' ? data.error : undefined,
  };
}

/** POST /providers/:name/default —— 设为默认 provider。 */
export async function setDefaultProvider(name: string): Promise<unknown> {
  const r = await apiFetch(`/providers/${encodeURIComponent(name)}/default`, {
    method: 'POST',
    headers: authHeaders(),
  });
  if (!r.ok) { const e = await r.json().catch(() => ({})); throw new Error((e as any).error || `HTTP ${r.status}`); }
  return r.json();
}

// --- Filesystem browsing ---

export interface FsShortcut {
  id: string;
  name: string;
  path: string;
}

export interface FsListResult {
  path: string;
  dirs: string[];
  /** Regular files in the directory (webui file picker). */
  files?: string[];
  /** Available storage drives/partitions (e.g. C:, D: on Windows, / on Unix). */
  drives?: string[];
  /** System quick access shortcuts (Home, Desktop, Downloads, Documents). */
  shortcuts?: FsShortcut[];
}

export async function listDir(
  path: string,
  opts?: { includeHidden?: boolean },
): Promise<FsListResult> {
  const clean = stripExtendedPathPrefix(path);
  const hiddenParam = opts?.includeHidden ? '&include_hidden=1' : '';
  const resp = await apiFetch('/fs/list?path=' + encodeURIComponent(clean) + hiddenParam, {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const e = await resp.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${resp.status}`);
  }
  const body = await resp.json() as FsListResult;
  if (body && typeof body.path === 'string') {
    body.path = stripExtendedPathPrefix(body.path);
  }
  return body;
}

// --- Create directory ---

export async function mkdir(path: string): Promise<{ path: string }> {
  const r = await apiFetch('/fs/mkdir', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ path: stripExtendedPathPrefix(path) }),
  });
  if (!r.ok) { const e = await r.json().catch(() => ({})); throw new Error((e as any).error || `HTTP ${r.status}`); }
  const body = await r.json() as { path: string };
  if (body && typeof body.path === 'string') body.path = stripExtendedPathPrefix(body.path);
  return body;
}

export interface NativePickDirResult {
  path: string | null;
  canceled: boolean;
  unavailable?: boolean;
  in_flight?: boolean;
}

export async function pickNativeDirectory(): Promise<NativePickDirResult> {
  const r = await apiFetch('/fs/pick_dir', {
    method: 'POST',
    headers: { ...authHeaders() },
  });
  if (!r.ok) {
    const e = await r.json().catch(() => ({}));
    throw new Error((e as any).error || `HTTP ${r.status}`);
  }
  return r.json();
}

/**
 * 统一的目录选择入口：本机回环呼起系统原生文件夹对话框，远端访问、无图形环境或原生接口报错时回退到网页端目录浏览器。
 * 通过 `inFlightRef` 防止用户重复点击导致原生弹窗叠开。
 */
export async function pickDirectoryWithFallback(opts: {
  isLoopback: boolean;
  inFlightRef: { current: boolean };
  onPicked: (path: string) => void | Promise<void>;
  onFallback: () => void;
  pickNative?: () => Promise<NativePickDirResult>;
}): Promise<void> {
  if (!opts.isLoopback) {
    opts.onFallback();
    return;
  }
  if (opts.inFlightRef.current) return;
  opts.inFlightRef.current = true;
  try {
    const res = await (opts.pickNative ?? pickNativeDirectory)();
    if (res.unavailable) {
      opts.onFallback();
      return;
    }
    if (!res.canceled && res.path) {
      await opts.onPicked(res.path);
    }
  } catch (err) {
    console.warn('Native folder pick failed:', err);
    opts.onFallback();
  } finally {
    opts.inFlightRef.current = false;
  }
}

export type UploadProgress = {
  current: number;
  total: number;
  fileName: string;
  percent: number;
};

/** POST /fs/upload — save non-image attachments under `{cwd}/.jeikcode_store`.
 *  Called only when the user sends, so removed pending files never hit disk.
 *  Large files are streamed one-by-one with upload progress. */
export async function uploadSessionFiles(
  workingDir: string,
  files: File[],
  onProgress?: (info: UploadProgress) => void,
): Promise<string[]> {
  const paths: string[] = [];
  for (let i = 0; i < files.length; i++) {
    const file = files[i]!;
    onProgress?.({
      current: i + 1,
      total: files.length,
      fileName: file.name || 'upload.bin',
      percent: 0,
    });
    const path = await uploadOneFile(workingDir, file, (loaded, total) => {
      onProgress?.({
        current: i + 1,
        total: files.length,
        fileName: file.name || 'upload.bin',
        percent: total > 0 ? Math.min(100, Math.round((loaded / total) * 100)) : 0,
      });
    });
    paths.push(path);
  }
  return paths;
}

function uploadOneFile(
  workingDir: string,
  file: File,
  onProgress?: (loaded: number, total: number) => void,
): Promise<string> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open('POST', '/fs/upload');
    xhr.withCredentials = true;
    for (const [key, value] of Object.entries(authHeaders())) {
      xhr.setRequestHeader(key, value);
    }
    xhr.upload.onprogress = (event) => {
      if (event.lengthComputable) onProgress?.(event.loaded, event.total);
    };
    xhr.onload = () => {
      let errorText = `upload failed: ${xhr.status}`;
      try {
        const body = JSON.parse(xhr.responseText) as { paths?: unknown; error?: string };
        if (xhr.status >= 200 && xhr.status < 300) {
          if (Array.isArray(body.paths) && typeof body.paths[0] === 'string') {
            resolve(body.paths[0]);
            return;
          }
          reject(new Error('upload returned an invalid payload'));
          return;
        }
        if (body.error) errorText = body.error;
      } catch {
        /* keep status text */
      }
      reject(new Error(errorText));
    };
    xhr.onerror = () => reject(new Error('upload failed'));
    xhr.onabort = () => reject(new Error('upload aborted'));
    const body = new FormData();
    body.append('working_dir', stripExtendedPathPrefix(workingDir));
    body.append('files', file, file.name || 'upload.bin');
    xhr.send(body);
  });
}

export interface FsCheckPathResult {
  ok: boolean;
  path: string;
  name: string;
  is_dir: boolean;
  size: number;
  code?: 'permission_denied' | 'not_found' | 'io_error';
  message?: string;
}

/** POST /fs/check_path — verify host readability (including macOS TCC directory enumeration). */
export async function checkFsPath(path: string): Promise<FsCheckPathResult> {
  const resp = await apiFetch('/fs/check_path', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ path: stripExtendedPathPrefix(path) }),
  });
  if (!resp.ok) {
    const body = await resp.json().catch(() => ({})) as { error?: string };
    throw new Error(body.error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

/** POST /fs/stage_local — copy a local host file into `{cwd}/.jeikcode_store` without browser re-upload. */
export async function stageLocalSessionFile(workingDir: string, sourcePath: string): Promise<string> {
  const resp = await apiFetch('/fs/stage_local', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      working_dir: stripExtendedPathPrefix(workingDir),
      paths: [stripExtendedPathPrefix(sourcePath)],
    }),
  });
  const body = await resp.json().catch(() => ({})) as { paths?: unknown; error?: string; code?: string };
  if (!resp.ok) {
    const err = new Error(body.error || `stage failed: ${resp.status}`) as Error & { code?: string; status?: number };
    err.status = resp.status;
    if (typeof body.code === 'string') err.code = body.code;
    throw err;
  }
  if (Array.isArray(body.paths) && typeof body.paths[0] === 'string') {
    return body.paths[0];
  }
  throw new Error('stage returned an invalid payload');
}

interface DesktopDroppedFilePayload {
  name: string;
  mime: string;
  base64: string;
  size: number;
}

/**
 * Read a file recently dropped into the Tauri desktop window via the allowlisted
 * `desktop_read_dropped_file` IPC command. Returns null outside Tauri runtime.
 */
export async function readDesktopDroppedFile(path: string): Promise<File | null> {
  const w = typeof window !== 'undefined'
    ? (window as unknown as {
        __TAURI__?: { core?: { invoke?: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T> } };
        __TAURI_INTERNALS__?: { invoke?: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T> };
      })
    : undefined;
  const invoke = w?.__TAURI__?.core?.invoke ?? w?.__TAURI_INTERNALS__?.invoke;
  if (!invoke) return null;
  try {
    const payload = await invoke<DesktopDroppedFilePayload>('desktop_read_dropped_file', { path });
    return base64ToFile(payload.base64, payload.name, payload.mime);
  } catch (raw) {
    const msg = raw instanceof Error ? raw.message : String(raw);
    const err = new Error(msg) as Error & { code?: string; limitMb?: string };
    const sep = msg.indexOf(':');
    if (sep > 0) {
      const code = msg.slice(0, sep).trim();
      err.code = code;
      if (code === 'too_large') {
        err.limitMb = msg.slice(sep + 1).trim();
      }
    }
    throw err;
  }
}

// --- Change working directory ---

export interface CdResponse {
  success: boolean;
  message: string;
  current_dir: string;
  project_hash: string;
}

/** Switch the daemon's current working directory.
 *  Always updates the live project state (so a webui switch survives refresh);
 *  `setDefault` also persists it as the configured default (across restarts). */
export async function changeDir(path: string, setDefault = false): Promise<CdResponse> {
  const resp = await apiFetch('/cd', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      ...authHeaders(),
    },
    body: JSON.stringify({ path: stripExtendedPathPrefix(path), set_default: setDefault }),
  });
  const res = (await resp.json()) as CdResponse;
  return typeof res?.current_dir === 'string'
    ? { ...res, current_dir: stripExtendedPathPrefix(res.current_dir) }
    : res;
}

/** Delete a historical project and its sessions catalog. */
export async function deleteProject(hash: string): Promise<void> {
  const resp = await apiFetch(`/projects/${hash}`, {
    method: 'DELETE',
    headers: authHeaders(),
  });
  if (!resp.ok) {
    throw new Error(`deleteProject failed: ${resp.status}`);
  }
}


// --- Session detail (messages endpoint exists) ---

/** File size and mtime only. No message bodies. */
export async function getSessionFreshness(
  projectHash: string,
  sessionId: string,
): Promise<{ bytes: number; mtime_ms: number; running: boolean }> {
  const resp = await apiFetch(
    `/projects/${projectHash}/sessions/${sessionId}/freshness`,
    { headers: authHeaders() },
  );
  if (!resp.ok) throw new Error(`session freshness failed: ${resp.status}`);
  return resp.json();
}

const SESSION_DETAIL_CACHE_MAX = 8;
const sessionDetailEtagCache = new Map<
  string,
  { etag: string; detail: SessionDetail }
>();

export async function getSession(
  projectHash: string,
  sessionId: string,
  opts?: {
    tail?: number;
    offset?: number;
    limit?: number;
    afterSeq?: number;
    /** Older-history cursor (exclusive): rows with `seq < beforeSeq`. */
    beforeSeq?: number;
    /** Jump to the page containing this record id. */
    around?: string;
    /** Outline-only: skip the transcript (server returns turns + metadata). */
    turnsOnly?: boolean;
    signal?: AbortSignal;
  },
): Promise<SessionDetail> {
  const q = new URLSearchParams();
  if (opts?.tail != null) q.set('tail', String(opts.tail));
  if (opts?.offset != null) q.set('offset', String(opts.offset));
  if (opts?.limit != null) q.set('limit', String(opts.limit));
  if (opts?.afterSeq != null) q.set('after_seq', String(opts.afterSeq));
  if (opts?.beforeSeq != null && Number.isInteger(opts.beforeSeq) && opts.beforeSeq > 0) {
    q.set('before_seq', String(opts.beforeSeq));
  }
  if (opts?.around != null) q.set('around', opts.around);
  if (opts?.turnsOnly) q.set('turns_only', 'true');
  const qs = q.toString();
  const path = `/projects/${projectHash}/sessions/${sessionId}`;
  const requestPath = qs ? `${path}?${qs}` : path;
  // 放开 `tail` 首屏窗口的 ETag 条件缓存（与服务端强指纹匹配），同时继续保持增量 `after_seq` 与大纲模式直取最新。
  const cacheable = opts?.afterSeq == null && opts?.turnsOnly !== true;
  const cached = cacheable ? sessionDetailEtagCache.get(requestPath) : undefined;
  const headers = authHeaders();
  if (cached?.etag) headers['If-None-Match'] = cached.etag;
  const resp = await apiFetch(requestPath, {
    headers,
    signal: opts?.signal,
  });
  // Cold-start clock alignment: the header is present on 200 and 304 alike and
  // keeps the body/ETag stable while still letting persisted tool anchors paint
  // the same live elapsed time on a skewed client clock.
  observeServerTime(Number(resp.headers.get('x-jeikcode-server-time')) || undefined);
  // Conditional hit: reuse the exact previous body without re-parsing or
  // transferring it. The cache is tiny and keyed by the full window query.
  if (resp.status === 304 && cached) {
    sessionDetailEtagCache.delete(requestPath);
    sessionDetailEtagCache.set(requestPath, cached);
    return normalizeSessionTodoSnapshot(cached.detail);
  }
  if (!resp.ok) {
    throw new Error(`getSession failed with status ${resp.status}`);
  }
  const rawDetail = (await resp.json()) as SessionDetail;
  const detail = normalizeSessionTodoSnapshot(normalizeSessionRow(rawDetail));
  const etag = resp.headers.get('ETag');
  if (cacheable && etag) {
    sessionDetailEtagCache.delete(requestPath);
    sessionDetailEtagCache.set(requestPath, { etag, detail });
    while (sessionDetailEtagCache.size > SESSION_DETAIL_CACHE_MAX) {
      const oldest = sessionDetailEtagCache.keys().next().value;
      if (!oldest) break;
      sessionDetailEtagCache.delete(oldest);
    }
  } else {
    sessionDetailEtagCache.delete(requestPath);
  }
  return detail;
}

// --- Live session (multi-tab real-time sync) ---

/** Approval mode: 'build' = interactive approval, 'plan' = read-only exploration,
 *  'bypass' = Auto (auto-approve everything). Mirrors the daemon `ApprovalMode`
 *  while preserving the established wire value. */
export type ApprovalMode = 'build' | 'plan' | 'bypass' | 'accept_edits';

export interface ApprovalModeResponse {
  ok: boolean;
  mode: ApprovalMode;
  /** 全局模式开关当前是否开启（所有会话统一跟随 `mode`）。 */
  global: boolean;
}

/**
 * 跨实例增量事件（`GET /events`）。
 *
 * 与「失效信号→整表重拉」不同，每条都自带 payload：客户端按 id 就地 upsert/
 * 删除自己的缓存；`sync` 只是冷启动对齐信号（客户端仍只做一次既有拉取）。
 */
export type GlobalWireEvent =
  | { type: 'sync' }
  | { type: 'session_upsert'; session: SessionMetaWithProject }
  | { type: 'session_deleted'; session_id: string; project_hash: string }
  | {
      type: 'project_purged';
      project_hash: string;
      job_id: string;
      deleted_session_ids: string[];
      stopped_chats: number;
      stopped_bg_tasks: number;
      stopped_fg_tasks: number;
      elapsed_ms?: number;
    }
  /** 某会话已被某个实例打开/查看：其它实例熄灭该会话的「刚完成」徽标。 */
  | { type: 'session_seen'; session_id: string }
  /**
   * 会话转录被显式变更（编辑 / 删除单条 / 回溯 / 压缩）：
   * 全局失效信号，只带 revision。客户端据此作废本地缓存（低版本）并对
   * 正在显示的会话做一次定向重取；**绝不**用增量帧套用 mutation。
   */
  | { type: 'session_mutated'; session_id: string; revision: number }
  /** 一条展示记录已落盘（压缩边界/警告）；客户端做一次定向磁盘对账。 */
  | { type: 'display_appended'; session_id: string }
  | { type: 'activity'; session_id: string; running: boolean; terminal?: 'completed' | 'stopped' | 'failed'; status?: string }
  /**
   * 执行态的权威快照（带 revision/owner/phase）。新客户端只按它更新
   * Compacting/Busy；`activity` 仅作旧客户端兼容与侧栏活动列表。
   */
  | {
      type: 'runtime_activity';
      session_id: string;
      revision: number;
      running: boolean;
      phase?: string | null;
      phase_started_at?: number | null;
      owner?: string | null;
    }
  /** 该会话弹出了审批/提问卡：对该会话做一次定向 pending 拉取（单会话小请求）。 */
  | { type: 'review_asked'; session_id: string }
  /** 待交互已解决：按 id 就地从所有实例的通知卡片中移除。 */
  | { type: 'review_resolved'; session_id: string; approval_id?: string; request_id?: number }
  /**
   * 该会话的待发卡片队列（排队 / 转向中 / 转向已排队）发生变化：
   * 创建、点转向、取消、被内核消费都算。只带会话 id，客户端对该会话做一次
   * 定向 `/chat/queue` 拉取并就地更新本地卡片，不做整表重拉。
   */
  | { type: 'queue_updated'; session_id: string }
  /**
   * 中途转向已被内核 fold（即将在下一轮请求生效）：携带权威输入。
   * 活跃视图由 `/chat/watch` 的 `steered` 帧落笔（带光标与归位锚点）；
   * 本事件用于**其它会话/其它客户端**把这条提问提前写进该会话的本地画布缓存，
   * 保证切过去或冷启动时用户气泡已经在里面。
   */
  | {
      type: 'steer_folded';
      session_id: string;
      /** 只带文本/身份：图片本体可能是一整张 base64，绝不进全局通道。 */
      inputs: Array<{ text: string; message_id?: string; has_images?: boolean }>;
      client_input_ids?: Array<string | null>;
      timestamps?: Array<number | null>;
      anchor_message_id?: string;
    }
  /**
   * 模型配置变更（会话聊天模型 / 提供商 / 模型 id / 思考强度 / 思考预算）。
   * `effort` 存在时两字段都是快照（`null` = 继承模型默认）；
   * `deferred` = 本轮仍在跑，参数已落盘、下一轮生效。
   */
  | {
      type: 'model_config';
      session_id?: string | null;
      provider?: string;
      effort?: { reasoning_effort: string | null; thinking_budget: number | null };
      request_params?: SessionRequestParams;
      /** Only request parameters changed; do not switch the active model. */
      request_params_only?: boolean;
      deferred?: boolean;
    }
  /** 全局配置热重载信号（如 CLI 执行 jeikcode ghimg 或后台配置更新）。 */
  | { type: 'config_reloaded' }
  /** 侧栏项目可见性与独立置顶/锁定排序状态变更，跨实例就地对齐。 */
  | {
      type: 'sidebar_projects';
      hidden: string[];
      pinned?: ProjectInfo[];
      pinned_projects?: Record<string, number>;
      pinned_sessions?: Record<string, number>;
      locked_projects?: Record<string, number>;
      locked_sessions?: Record<string, number>;
    }
  /** Git 仓库变更（discard / stage / commit / pull / fetch 等），跨实例全量广播 */
  | { type: 'git_updated'; cwd: string; fetch?: boolean }
  /** 终端会话变更（创建 / 关闭 / 清空），跨实例项目级全量广播 */
  | { type: 'terminal_updated'; cwd: string }
  /** 会话审批模式变更（跨实例全局广播） */
  | { type: 'session_mode'; session_id?: string | null; mode: ApprovalMode }
  /** 全局模式开关变更：开启后所有会话统一跟随 `mode`。 */
  | { type: 'mode_global'; enabled: boolean; mode: ApprovalMode }
  /** MCP / 技能等能力开关或信任状态变更（跨实例广播）。 */
  | { type: 'capabilities_changed'; working_dir?: string | null }
  /** Prompt 块 / order.json / preferences/user-wrap.md 变更（激活页即时同步）。 */
  | { type: 'prompts_changed'; scope: string; working_dir?: string | null }
  /** Desktop/runtime settings changed in another instance. */
  | { type: 'desktop_settings'; settings: DesktopSettings }
  /** 上下文与压缩设置在其他端保存后广播同步。 */
  | { type: 'context_settings'; settings: ContextCompactionSettings }
  /** Scheduled task configs/status changed, notify all clients to refresh schedules. */
  | { type: 'schedules_updated' }
  /** Remote access configuration or TLS provisioning state changed across instances. */
  | { type: 'remote_access_updated'; status: RemoteAccessStatus }
  /** Session background tasks changed (promoted, completed, killed). */
  | { type: 'tasks_changed'; session_id: string }
  /** Announcement center state changed (new announcement / read / prefs). */
  | { type: 'notifications_updated' };

const GLOBAL_EVENTS_IDLE_TIMEOUT_MS = 30_000;

/** 跨实例增量流。优先复用单条 `/stream/ws`，降级时使用 SSE Leader 选主。 */
export async function streamGlobalEvents(
  onEvent: (event: GlobalWireEvent) => void,
  signal?: AbortSignal,
): Promise<void> {
  if (canUseStreamMux() && !isMuxFallbackActive()) {
    try {
      await muxStreamGlobalEvents(() => currentWebuiToken(), onEvent, signal);
      return;
    } catch (err: any) {
      if (err?.name !== 'MuxUnavailableError') {
        throw err;
      }
    }
  }

  await runSseGlobalLeader(onEvent, signal, async (emit, sseSignal) => {
    const streamAbort = new AbortController();
    const onParentAbort = () => streamAbort.abort();
    if (sseSignal.aborted) streamAbort.abort();
    else sseSignal.addEventListener('abort', onParentAbort, { once: true });

    let lastActivity = Date.now();
    // 活性看门狗：后端 /events 每 15 秒发送一次 ping 心跳。
    // 若超过 30 秒没有任何网络数据（含 15s keepalive ping），判定底层 TCP 连接已处于半开假死状态，
    // 主动 abort 中断当前 reader，促使外部自动重连并触发 Sync 增量校准。
    const watchdog = setInterval(() => {
      if (Date.now() - lastActivity > GLOBAL_EVENTS_IDLE_TIMEOUT_MS) {
        streamAbort.abort();
      }
    }, 4000);
    if (typeof (watchdog as any).unref === 'function') {
      (watchdog as any).unref();
    }

    // 视口唤醒自愈：设备从休眠/熄屏恢复时立即检测是否超时，不等下一次 4s interval tick
    const checkWakeup = () => {
      if (typeof document !== 'undefined' && !document.hidden) {
        if (Date.now() - lastActivity > GLOBAL_EVENTS_IDLE_TIMEOUT_MS) {
          streamAbort.abort();
        }
      }
    };
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', checkWakeup);
    }
    if (typeof window !== 'undefined') {
      window.addEventListener('focus', checkWakeup);
      window.addEventListener('online', checkWakeup);
    }

    let readerCancelHandler: (() => void) | null = null;
    try {
      const resp = await apiFetch('/events', { headers: authHeaders(), signal: streamAbort.signal });
      if (!resp.ok) {
        const error = new Error(`HTTP ${resp.status} ${resp.statusText}`);
        // 凭据被拒时重连只会反复 401；交给全局认证遮罩引导用户换 token。
        if (resp.status === 401) error.name = 'AuthExpiredError';
        throw error;
      }
      const reader = resp.body!.getReader();
      readerCancelHandler = () => {
        try {
          reader.cancel().catch(() => {});
        } catch {}
      };
      streamAbort.signal.addEventListener('abort', readerCancelHandler, { once: true });
      const decoder = new TextDecoder();
      let buffer = '';
      while (true) {
        const { done, value } = await reader.read();
        lastActivity = Date.now();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        const parts = buffer.split('\n\n');
        buffer = parts.pop() ?? '';
        for (const part of parts) {
          const dataLine = part.split('\n').find((line) => line.startsWith('data:'));
          if (!dataLine) continue;
          const jsonStr = dataLine.slice('data:'.length).trim();
          if (!jsonStr) continue;
          try {
            emit(JSON.parse(jsonStr) as GlobalWireEvent);
          } catch {
            /* keep-alive / malformed frame */
          }
        }
      }
      if (sseSignal.aborted) {
        const error = new Error('global events aborted');
        error.name = 'AbortError';
        throw error;
      }
    } finally {
      clearInterval(watchdog);
      sseSignal.removeEventListener('abort', onParentAbort);
      if (readerCancelHandler) {
        streamAbort.signal.removeEventListener('abort', readerCancelHandler);
      }
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', checkWakeup);
      }
      if (typeof window !== 'undefined') {
        window.removeEventListener('focus', checkWakeup);
        window.removeEventListener('online', checkWakeup);
      }
    }
  });
}

/** Sync-mode model switch: notify the daemon immediately when the dropdown
 *  changes (not just on send), so the TUI header and other tabs follow. */
export async function postLiveProvider(
  provider: string,
  sessionId?: string | null,
): Promise<{ ok: boolean; activeTurn: boolean; queued: boolean; error?: string }> {
  const resp = await apiFetch('/chat/provider', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ provider, ...(sessionId ? { session_id: sessionId } : {}) }),
  });
  if (!resp.ok) throw new Error(`switch live provider failed: ${resp.status}`);
  // A business rejection (e.g. active_turn) is NOT thrown — the caller reverts its
  // optimistic selection and shows a notice. Only transport failures throw.
  const body = await resp.json() as {
    ok?: boolean;
    active_turn?: boolean;
    deferred?: boolean;
    queued?: boolean;
    error?: string;
  };
  return {
    ok: body.ok === true,
    activeTurn: body.active_turn === true || body.deferred === true,
    queued: body.queued === true,
    error: body.error,
  };
}

// --- /command endpoint ---

export type CommandResult =
  | { kind: 'undo'; undone: number }
  | { kind: 'remember'; scope: 'global' | 'project' }
  | { kind: 'forget'; removed: string[] }
  | { kind: 'memory'; global: string[]; project: string[] }
  | { kind: 'context'; used_tokens: number; total_messages: number; ctx_window: number; utilization: number; ctx_name: string }
  | { kind: 'compact'; applied: boolean; removed_messages: number; before_tokens: number; after_tokens: number }
  | { kind: 'whoami'; logged_in: boolean; username?: string; name?: string; email?: string }
  | { kind: 'status'; logged_in: boolean; username?: string; provider: string; model: string; working_dir: string; config_path: string; text: string }
  | { kind: 'config'; path: string; provider: string }
  | { kind: 'diff'; stat: string }
  | { kind: 'cost'; total_tokens: number; turn_count: number }
  | { kind: 'todo'; items: { status: string; content: string }[] }
  | { kind: 'error'; message: string };

export async function postCommand(body: {
  command: string;
  arg?: string;
  session_id?: string;
  working_dir?: string;
  project_hash?: string;
  provider?: string;
}): Promise<CommandResult> {
  const resp = await apiFetch('/command', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
  });
  if (!resp.ok) throw new Error(`command failed: ${resp.status}`);
  return resp.json();
}

let modeBroadcastChannel: BroadcastChannel | null = null;
function getModeBroadcastChannel(): BroadcastChannel | null {
  if (typeof window === 'undefined' || typeof BroadcastChannel === 'undefined') return null;
  if (!modeBroadcastChannel) {
    try {
      modeBroadcastChannel = new BroadcastChannel('jeikcode_approval_mode');
    } catch {
      // BroadcastChannel unavailable in some sandbox contexts
    }
  }
  return modeBroadcastChannel;
}

export function broadcastApprovalMode(
  mode: ApprovalMode,
  sessionId?: string | null,
  global?: boolean,
): void {
  if (typeof window !== 'undefined') {
    window.dispatchEvent(
      new CustomEvent('jeikcode:approval_mode_changed', {
        detail: { mode, session_id: sessionId ?? undefined, global },
      }),
    );
    try {
      getModeBroadcastChannel()?.postMessage({
        type: 'mode',
        mode,
        session_id: sessionId ?? undefined,
        global,
      });
    } catch {
      // ignore
    }
  }
}

/** Switch the approval mode (build / accept_edits / bypass / plan). Runtime
 *  session state — the next turn's PermissionDecider follows it; broadcast to
 *  other tabs. `global` toggles the cross-session override switch. */
export async function postLiveMode(
  mode: ApprovalMode,
  sessionId?: string | null,
  global?: boolean,
): Promise<ApprovalMode> {
  const resp = await apiFetch('/approval_mode', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      mode,
      session_id: sessionId || undefined,
      global: global === undefined ? undefined : global,
    }),
  });
  if (!resp.ok) throw new Error(`switch mode failed: ${resp.status}`);
  const body = (await resp.json()) as ApprovalModeResponse;
  if (!body.ok) throw new Error('live runtime rejected the mode switch');
  // The backend persists the global policy before answering; drop the 2s
  // bootstrap snapshot so an immediate refresh cannot paint the previous mode
  // before the authoritative `/approval_mode` round-trip lands.
  invalidateBootstrapCache();
  broadcastApprovalMode(body.mode, sessionId, body.global);
  return body.mode;
}

export async function getApprovalMode(sessionId?: string | null): Promise<ApprovalMode> {
  return (await getApprovalModeState(sessionId)).mode;
}

/** Mode + global-switch state in one round-trip (cold start / focus / switch). */
export async function getApprovalModeState(
  sessionId?: string | null,
): Promise<{ mode: ApprovalMode; global: boolean }> {
  const url = sessionId
    ? `/approval_mode?session_id=${encodeURIComponent(sessionId)}`
    : '/approval_mode';
  const resp = await apiFetch(url, { headers: authHeaders() });
  if (!resp.ok) throw new Error(`get mode failed: ${resp.status}`);
  const body = (await resp.json()) as ApprovalModeResponse;
  return { mode: body.mode, global: !!body.global };
}

/** Set the `reasoning_effort` and optional `thinking_budget` for a provider.
 *  Persists to the provider config so the next turn picks it up. */
export async function postLiveReasoningEffort(
  effort: string | null,
  provider?: string,
  thinkingBudget?: number | null,
  clearThinkingBudget?: boolean,
  sessionId?: string | null,
): Promise<{ deferred?: boolean; queued?: boolean }> {
  const resp = await apiFetch('/chat/reasoning_effort', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      reasoning_effort: effort,
      ...(provider ? { provider } : {}),
      ...(sessionId ? { session_id: sessionId } : {}),
      ...(thinkingBudget !== undefined && thinkingBudget !== null ? { thinking_budget: thinkingBudget } : {}),
      ...(clearThinkingBudget ? { clear_thinking_budget: true } : {}),
    }),
  });
  if (!resp.ok) throw new Error(`set live reasoning effort failed: ${resp.status}`);
  const body = await resp.json() as {
    ok?: boolean;
    error?: string;
    deferred?: boolean;
    queued?: boolean;
  };
  if (!body.ok) throw new Error(body.error ?? 'live runtime rejected reasoning effort');
  return { deferred: body.deferred, queued: body.queued };
}

export interface UserInputQuestion {
  header: string;
  question: string;
  mode: 'single' | 'multiple' | 'text';
  options: { label: string; description?: string }[];
  /** Offer the "type your own answer" row (single/multiple). Absent ⇒ true. */
  custom?: boolean;
}

export interface UserInputResponseBody {
  declined: boolean;
  selected: string[];
  text: string | null;
  images?: ImageData[];
}

export interface UserInputRequestEvent {
  type: 'user_input_request';
  request_id: number;
  /** Present on the `/chat` path; `/live` is already bound to one session. */
  session_id?: string;
  header: string;
  question: string;
  mode: 'single' | 'multiple' | 'text';
  options: { label: string; description?: string }[];
  /// Present for a multi-question batch; the webui steps through these and posts
  /// one batched answer. Omitted for a single question (use the flat fields above).
  questions?: UserInputQuestion[];
  /// Offer the "type your own answer" row for a single question. Absent ⇒ true.
  custom?: boolean;
}

export function isUserInputBatch(req: UserInputRequestEvent): boolean {
  return Array.isArray(req.questions) && req.questions.length > 0;
}

export type UserInputAnswer =
  | ({ request_id: number } & UserInputResponseBody)
  | { request_id: number; responses: UserInputResponseBody[] };

export async function postLiveUserInput(
  body: UserInputAnswer,
  sessionId?: string | null,
): Promise<UserInputSubmitResult> {
  const resp = await apiFetch('/chat/user-input', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      ...body,
      ...(sessionId ? { session_id: sessionId } : {}),
    }),
  });
  if (!resp.ok) throw new Error(`answer live user input failed: ${resp.status}`);
  const result = await resp.json() as UserInputSubmitResult;
  if (!result.accepted) {
    if (result.expired) {
      throw new UserInputRetiredError(
        result.error ?? 'live runtime did not accept the user input answer (expired)',
      );
    }
    throw new Error(result.error ?? 'live runtime did not accept the user input answer');
  }
  return result;
}

export async function postChatUserInput(
  sessionId: string,
  body: UserInputAnswer,
): Promise<UserInputSubmitResult> {
  const resp = await apiFetch('/chat/user-input', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ session_id: sessionId, ...body }),
  });
  if (!resp.ok) throw new Error(`answer chat user input failed: ${resp.status}`);
  const result = await resp.json() as UserInputSubmitResult;
  if (!result.accepted) {
    if (result.expired) {
      throw new UserInputRetiredError(
        result.error ?? 'chat runtime did not accept the user input answer (expired)',
      );
    }
    throw new Error(result.error ?? 'chat runtime did not accept the user input answer');
  }
  return result;
}

// ============================================================================
// Git API (Source Control & Branch Graph)
// ============================================================================

export interface GitRepoInfo {
  root: string;
  name: string;
  relative_path: string;
  current_branch?: string | null;
  is_root: boolean;
}

export interface GitReposResponse {
  repos: GitRepoInfo[];
}

export async function fetchGitRepos(cwd?: string, signal?: AbortSignal): Promise<GitReposResponse> {
  const query = cwd ? `?cwd=${encodeURIComponent(cwd)}` : '';
  const resp = await apiFetch(`/git/repos${query}`, {
    headers: authHeaders(),
    signal,
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export interface GitBranchesResponse {
  is_repo: boolean;
  repo_root?: string | null;
  remote_url?: string | null;
  current?: string | null;
  local: string[];
  remote: string[];
}

export interface GitCommitItem {
  hash: string;
  short_hash: string;
  parents: string[];
  author_name: string;
  author_email: string;
  timestamp: number;
  message: string;
  refs: string[];
  total_files?: number;
  total_additions?: number;
  total_deletions?: number;
}

export interface GitGraphResponse {
  is_repo: boolean;
  current_branch?: string | null;
  remote_url?: string | null;
  commits: GitCommitItem[];
}

export interface GitCheckoutResponse {
  success: boolean;
  branch: string;
  message: string;
}

export async function fetchGitBranches(cwd?: string, signal?: AbortSignal): Promise<GitBranchesResponse> {
  const query = cwd ? `?cwd=${encodeURIComponent(cwd)}` : '';
  const resp = await apiFetch(`/git/branches${query}`, {
    headers: authHeaders(),
    signal,
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function fetchGitGraph(options?: {
  cwd?: string;
  branch?: string;
  limit?: number;
  signal?: AbortSignal;
}): Promise<GitGraphResponse> {
  const params = new URLSearchParams();
  if (options?.cwd) params.set('cwd', options.cwd);
  if (options?.branch) params.set('branch', options.branch);
  if (options?.limit) params.set('limit', String(options.limit));
  const query = params.toString() ? `?${params.toString()}` : '';
  const resp = await apiFetch(`/git/graph${query}`, {
    headers: authHeaders(),
    signal: options?.signal,
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function checkoutGitBranch(branch: string, cwd?: string): Promise<GitCheckoutResponse> {
  const resp = await apiFetch('/git/checkout', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ branch, cwd }),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export interface GitCommitFile {
  path: string;
  status: string; // 'M' | 'A' | 'D' | 'R'
  additions: number;
  deletions: number;
}

export interface GitCommitDetailResponse {
  hash: string;
  files: GitCommitFile[];
  total_files?: number;
  total_additions?: number;
  total_deletions?: number;
}

export interface GitFileDiffResponse {
  hash: string;
  path: string;
  diff: string;
}

export async function fetchGitCommitDetail(hash: string, cwd?: string): Promise<GitCommitDetailResponse> {
  const params = new URLSearchParams({ hash });
  if (cwd) params.set('cwd', cwd);
  const resp = await apiFetch(`/git/commit-detail?${params.toString()}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function fetchGitFileDiff(hash: string, path: string, cwd?: string): Promise<GitFileDiffResponse> {
  const params = new URLSearchParams({ hash, path });
  if (cwd) params.set('cwd', cwd);
  const resp = await apiFetch(`/git/file-diff?${params.toString()}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export interface GitStatusItem {
  path: string;
  status: string; // 'M' | 'A' | 'D' | 'R' | '?'
  staged: boolean;
}

export interface GitStatusResponse {
  is_repo: boolean;
  current_branch?: string | null;
  tracking_branch?: string | null;
  ahead: number;
  behind: number;
  staged: GitStatusItem[];
  unstaged: GitStatusItem[];
  untracked: GitStatusItem[];
}

export async function fetchGitStatus(cwd?: string, signal?: AbortSignal): Promise<GitStatusResponse> {
  const query = cwd ? `?cwd=${encodeURIComponent(cwd)}` : '';
  const resp = await apiFetch(`/git/status${query}`, {
    headers: authHeaders(),
    signal,
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function gitStage(options: { path?: string; all?: boolean; cwd?: string }): Promise<{ success: boolean }> {
  const resp = await apiFetch('/git/stage', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(options),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function gitUnstage(options: { path?: string; all?: boolean; cwd?: string }): Promise<{ success: boolean }> {
  const resp = await apiFetch('/git/unstage', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(options),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function gitDiscard(options: { path: string; isUntracked?: boolean; cwd?: string }): Promise<{ success: boolean }> {
  const resp = await apiFetch('/git/discard', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ path: options.path, is_untracked: options.isUntracked, cwd: options.cwd }),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export interface GitCommitResult {
  success: boolean;
  message: string;
  files_changed?: number;
  insertions?: number;
  deletions?: number;
}

export async function gitCommit(options: { message: string; amend?: boolean; cwd?: string }): Promise<GitCommitResult> {
  const resp = await apiFetch('/git/commit', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(options),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function gitPush(options?: { branch?: string; remote?: string; setUpstream?: boolean; cwd?: string }): Promise<{ success: boolean; message: string }> {
  const resp = await apiFetch('/git/push', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({
      branch: options?.branch,
      remote: options?.remote,
      set_upstream: options?.setUpstream,
      cwd: options?.cwd,
    }),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function gitPull(options?: { branch?: string; remote?: string; cwd?: string }): Promise<{ success: boolean; message: string }> {
  const resp = await apiFetch('/git/pull', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(options || {}),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function gitFetch(options?: { remote?: string; prune?: boolean; cwd?: string; signal?: AbortSignal }): Promise<{ success: boolean; message: string; has_remote?: boolean }> {
  const { signal, ...body } = options || {};
  const resp = await apiFetch('/git/fetch', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(body),
    signal,
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export const fetchGitFetch = gitFetch;

export async function fetchGitWorkingDiff(path: string, staged?: boolean, cwd?: string): Promise<GitFileDiffResponse> {
  const params = new URLSearchParams({ path });
  if (staged) params.set('staged', 'true');
  if (cwd) params.set('cwd', cwd);
  const resp = await apiFetch(`/git/working-diff?${params.toString()}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function gitAction(options: {
  action:
    | 'checkout'
    | 'create_branch'
    | 'create_tag'
    | 'cherry_pick'
    | 'revert'
    | 'delete_branch'
    | 'delete_remote_branch'
    | 'rename_branch'
    | 'merge_branch'
    | 'push_branch';
  target: string;
  name?: string;
  cwd?: string;
}): Promise<{ success: boolean; message: string }> {
  const resp = await apiFetch('/git/action', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(options),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

// --- Update & Config Sync API ---

export interface UpdateVersionEntry {
  version: string;
  notes?: string | null;
  released_at?: string | null;
}

export interface DesktopHostUpdateInfo {
  shell_version?: string | null;
  legacy_shell: boolean;
  bundle_type: string;
  native_updater_supported: boolean;
  signed_updater_ready: boolean;
  binary_writable: boolean;
  min_shell_version?: string | null;
  latest_shell_version?: string | null;
  shell_changed: boolean;
  shell_has_update: boolean;
  shell_update_required: boolean;
  updater_json_url?: string | null;
  installer_url?: string | null;
  installer_sha256?: string | null;
  installer_size?: number | null;
  proxy_url?: string | null;
}

export interface UpdateCheckResponse {
  current_version: string;
  latest_version: string;
  has_update: boolean;
  is_desktop: boolean;
  release_notes?: string | null;
  download_url?: string | null;
  released_at?: string | null;
  channel?: 'stable' | 'beta';
  /** Channel history, newest first. */
  versions?: UpdateVersionEntry[];
  desktop_host?: DesktopHostUpdateInfo | null;
}

export interface UpdateStatus {
  status: 'idle' | 'downloading' | 'ready' | 'installing' | 'done' | 'error';
  progress: number;
  bytes: number;
  total: number;
  error?: string | null;
  /** Stable backend failure code; the dialog localizes `update.error.<code>`. */
  error_code?: string | null;
  /** 已完成校验的桌面安装包绝对路径 */
  installer_path?: string | null;
}

export interface ConfigDiffItem {
  relative_path: string;
  description: string;
  target_path: string;
  source_kind?: 'builtin_asset' | 'merged_with_local' | 'local_obsolete';
  source_path?: string;
  kind: 'new' | 'modified' | 'obsolete';
  selected: boolean;
  unified_diff?: string;
}

export interface UpgradeDiffsResponse {
  should_prompt: boolean;
  bootstrapped?: boolean;
  current_version: string;
  last_seen_version?: string | null;
  diffs: ConfigDiffItem[];
}

export interface BootstrapResponse {
  project: ProjectState;
  projects: ProjectInfo[];
  sessions: SessionMetaWithProject[];
  sidebar: SidebarProjects;
  active_chat_ids: string[];
  runtime_sessions: RuntimeSessionInfo[];
  approval_mode: ApprovalModeResponse;
  desktop_settings?: DesktopSettings;
  models: ModelInfo[];
  health: HealthInfo;
}

const BOOTSTRAP_CACHE_TTL_MS = 5_000;
let bootstrapCache: { at: number; data: BootstrapResponse } | null = null;
let bootstrapInFlight: Promise<BootstrapResponse> | null = null;

export function peekBootstrapCache(): BootstrapResponse | null {
  if (!bootstrapCache) return null;
  if (Date.now() - bootstrapCache.at > BOOTSTRAP_CACHE_TTL_MS) return null;
  return bootstrapCache.data;
}

export function invalidateBootstrapCache(): void {
  bootstrapCache = null;
}

/** 聚合首屏冷启动基础数据（单次请求共享给 App / Sidebar / NotificationDock）。 */
export async function getBootstrap(opts?: { force?: boolean }): Promise<BootstrapResponse> {
  if (!opts?.force) {
    const fresh = peekBootstrapCache();
    if (fresh) return fresh;
    if (bootstrapInFlight) return bootstrapInFlight;
  }
  const req = (async () => {
    const resp = await apiFetch('/api/bootstrap', { headers: authHeaders() });
    if (!resp.ok) throw new Error(`bootstrap failed: ${resp.status}`);
    const raw = (await resp.json()) as BootstrapResponse;
    const data: BootstrapResponse = {
      ...raw,
      project: normalizeProjectState(raw.project),
      projects: Array.isArray(raw.projects) ? raw.projects.map(normalizeProjectInfo) : [],
      sessions: Array.isArray(raw.sessions) ? raw.sessions.map(normalizeSessionRow) : [],
      sidebar: parseSidebarProjects(raw.sidebar),
      runtime_sessions: Array.isArray(raw.runtime_sessions)
        ? raw.runtime_sessions.map(normalizeRuntimeRow)
        : [],
    };
    bootstrapCache = { at: Date.now(), data };
    return data;
  })().finally(() => {
    if (bootstrapInFlight === req) {
      bootstrapInFlight = null;
    }
  });
  bootstrapInFlight = req;
  return req;
}

export async function checkUpdate(
  channel?: string,
  opts?: { summary?: boolean; refresh?: boolean },
): Promise<UpdateCheckResponse> {
  const params = new URLSearchParams();
  if (channel) params.set('channel', channel);
  if (opts?.summary) params.set('summary', '1');
  if (opts?.refresh) params.set('refresh', '1');
  const qs = params.toString();
  const url = qs ? `/api/update/check?${qs}` : '/api/update/check';
  const resp = await apiFetch(url, {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function fetchReleaseNotes(tag: string): Promise<string | null> {
  const resp = await apiFetch(`/api/update/notes?tag=${encodeURIComponent(tag)}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  const data = (await resp.json()) as { notes?: string | null };
  return typeof data?.notes === 'string' ? data.notes : null;
}

export async function getUpdateStatus(): Promise<UpdateStatus> {
  const resp = await apiFetch('/api/update/status', {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function executeUpdate(payload?: {
  channel?: string;
  version?: string;
  download_url?: string;
  force?: boolean;
  mode?: 'binary' | 'desktop_installer';
}): Promise<{ success: boolean; message: string }> {
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    ...authHeaders(),
  };
  if (payload?.mode === 'desktop_installer') {
    headers['X-JeikCode-Desktop-Window'] = '1';
  }
  const resp = await apiFetch('/api/update/execute', {
    method: 'POST',
    headers,
    body: payload ? JSON.stringify(payload) : undefined,
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function installPreparedDesktopUpdate(): Promise<{ success: boolean; message: string }> {
  const resp = await apiFetch('/api/update/desktop/install', {
    method: 'POST',
    headers: {
      ...authHeaders(),
      'X-JeikCode-Desktop-Window': '1',
    },
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).message || (err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function cancelUpdate(): Promise<{ success: boolean; status?: string; message?: string }> {
  const resp = await apiFetch('/api/update/cancel', {
    method: 'POST',
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).message || (err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export interface NotificationLatestInfo {
  id: string;
  version: number;
  title: string;
  published_at: string;
  unread: boolean;
  body_ready: boolean;
  locale: string;
  resolved_locale: string;
  default_locale: string;
  locales: string[];
  source: string;
}

export interface NotificationStateResponse {
  enabled: boolean;
  auto_popup_enabled: boolean;
  latest: NotificationLatestInfo | null;
}

export interface NotificationBodyResponse {
  id: string;
  version: number;
  title: string;
  published_at: string;
  locale: string;
  resolved_locale: string;
  fallback: boolean;
  body: string;
  locales: string[];
}

export async function getNotificationState(locale?: string): Promise<NotificationStateResponse> {
  const qs = locale ? `?locale=${encodeURIComponent(locale)}` : '';
  const resp = await apiFetch(`/api/notifications/state${qs}`, { headers: authHeaders() });
  return readApiJson<NotificationStateResponse>(resp);
}

export async function getNotificationBody(locale?: string): Promise<NotificationBodyResponse> {
  const qs = locale ? `?locale=${encodeURIComponent(locale)}` : '';
  const resp = await apiFetch(`/api/notifications/body${qs}`, { headers: authHeaders() });
  return readApiJson<NotificationBodyResponse>(resp);
}

export async function markNotificationRead(id: string): Promise<void> {
  const resp = await apiFetch('/api/notifications/read', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ id }),
  });
  if (!resp.ok) throw new Error(`mark notification read failed: ${resp.status}`);
}

export async function claimNotificationAutoPopup(id: string): Promise<{ show: boolean }> {
  const resp = await apiFetch('/api/notifications/claim-auto-popup', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ id }),
  });
  return readApiJson<{ show: boolean }>(resp);
}

export async function setNotificationAutoPopup(
  enabled: boolean,
): Promise<{ auto_popup_enabled: boolean }> {
  const resp = await apiFetch('/api/notifications/auto-popup', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ enabled }),
  });
  return readApiJson<{ auto_popup_enabled: boolean }>(resp);
}

// --- Stage 5: Content-addressed blobs & SQLite session storage migration ---

export function blobUrl(sha256: string): string {
  return `/api/blobs/${encodeURIComponent(sha256)}`;
}

export interface StorageMigrationProgress {
  phase: string;
  percent: number;
  percent_exact?: number;
  current?: number;
  total?: number;
  message: string;
  error?: string | null;
  busy: boolean;
  reset_client_cache: boolean;
}

export interface StorageStatusSnapshot {
  mode: 'legacy' | 'sqlite';
  runtime_ready: boolean;
  shard_count: number;
  legacy_session_count: number;
  legacy_total_bytes: number;
  scanning?: boolean;
  scan_done?: boolean;
  has_legacy_files?: boolean;
  estimated_seconds_min: number;
  estimated_seconds_max: number;
  dismissed: boolean;
  archive_file: string | null;
  archive_bytes: number;
  migrated_at_ms: number | null;
  progress: StorageMigrationProgress;
}

export class StorageApiError extends Error {
  status: number;
  code?: string;

  constructor(message: string, status: number, code?: string) {
    super(message);
    this.name = 'StorageApiError';
    this.status = status;
    this.code = code;
  }
}

async function throwStorageError(resp: Response, fallback: string): Promise<never> {
  let msg = `${fallback}: ${resp.status}`;
  let code: string | undefined;
  try {
    const body = (await resp.json()) as { error?: string; code?: string };
    if (body?.error) msg = body.error;
    if (body?.code) code = body.code;
  } catch {
    /* ignore non-JSON body */
  }
  throw new StorageApiError(msg, resp.status, code);
}

export async function getStorageStatus(): Promise<StorageStatusSnapshot> {
  const resp = await apiFetch('/api/system/storage-status', { headers: authHeaders() });
  if (!resp.ok) return throwStorageError(resp, 'storage status failed');
  return resp.json() as Promise<StorageStatusSnapshot>;
}

export async function startStorageMigration(): Promise<{ started: boolean }> {
  const resp = await apiFetch('/api/system/storage-migrate', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
  });
  if (!resp.ok) return throwStorageError(resp, 'storage migration failed');
  return resp.json() as Promise<{ started: boolean }>;
}

export async function startStorageRollback(): Promise<{
  rolledBack: boolean;
  resetClientCache: boolean;
}> {
  const resp = await apiFetch('/api/system/storage-rollback', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
  });
  if (!resp.ok) return throwStorageError(resp, 'storage rollback failed');
  return resp.json() as Promise<{ rolledBack: boolean; resetClientCache: boolean }>;
}

export async function dismissStorageMigration(): Promise<{ dismissed: boolean }> {
  const resp = await apiFetch('/api/system/storage-dismiss', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
  });
  if (!resp.ok) return throwStorageError(resp, 'dismiss storage migration failed');
  return resp.json() as Promise<{ dismissed: boolean }>;
}

export async function cleanStorageArchives(): Promise<{ freedBytes: number }> {
  const resp = await apiFetch('/api/system/storage-archive-clean', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
  });
  if (!resp.ok) return throwStorageError(resp, 'clean storage archives failed');
  return resp.json() as Promise<{ freedBytes: number }>;
}

export async function checkNotifications(locale?: string): Promise<NotificationStateResponse> {
  const qs = locale ? `?locale=${encodeURIComponent(locale)}` : '';
  const resp = await apiFetch(`/api/notifications/check${qs}`, {
    method: 'POST',
    headers: authHeaders(),
  });
  return readApiJson<NotificationStateResponse>(resp);
}

export async function getUpdateSourceConfig(): Promise<UpdateSourceSettings> {
  try {
    const resp = await apiFetch('/api/update/source', {
      headers: authHeaders(),
    });
    if (resp.ok) {
      const data = (await resp.json()) as Partial<UpdateSourceSettings>;
      const fallback = loadFallbackUpdateSource();
      const region: UpdateRegion = data.region === 'china' || data.region === 'global' ? data.region : fallback.region;
      const normalized: UpdateSourceSettings = {
        region,
        mirror: typeof data.mirror === 'string' && data.mirror ? data.mirror : fallback.mirror,
        custom_mirrors: Array.isArray(data.custom_mirrors) ? data.custom_mirrors : fallback.custom_mirrors,
      };
      saveFallbackUpdateSource(normalized);
      return normalized;
    }
  } catch {
    // Fall back to local persistence when running without updated backend endpoint.
  }
  return loadFallbackUpdateSource();
}

export async function saveUpdateSourceConfig(cfg: UpdateSourceSettings): Promise<UpdateSourceSettings> {
  saveFallbackUpdateSource(cfg);
  try {
    const resp = await apiFetch('/api/update/source', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify(cfg),
    });
    if (resp.ok) {
      const saved = (await resp.json()) as Partial<UpdateSourceSettings>;
      const normalized: UpdateSourceSettings = {
        region: saved.region === 'china' ? 'china' : cfg.region,
        mirror: typeof saved.mirror === 'string' && saved.mirror ? saved.mirror : cfg.mirror,
        custom_mirrors: Array.isArray(saved.custom_mirrors) ? saved.custom_mirrors : cfg.custom_mirrors,
      };
      saveFallbackUpdateSource(normalized);
      return normalized;
    }
  } catch {
    // Preserve local selection even when offline or talking to an older daemon.
  }
  return cfg;
}

export interface UpdateMirrorProbeApiResult {
  url: string;
  ok: boolean;
  latency_ms?: number | null;
}

export async function probeUpdateMirrors(urls: string[]): Promise<UpdateMirrorProbeApiResult[]> {
  try {
    const resp = await apiFetch('/api/update/source/probe', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', ...authHeaders() },
      body: JSON.stringify({ urls }),
    });
    if (resp.ok) {
      const body = (await resp.json()) as { results?: UpdateMirrorProbeApiResult[] };
      if (Array.isArray(body?.results)) {
        return body.results;
      }
    }
  } catch {
    // Fallback to direct browser probes when backend probe endpoint is unavailable.
  }

  const probed = await Promise.all(urls.map((u) => probeMirrorInBrowser(u)));
  return probed.map((entry) => ({
    url: entry.url,
    ok: entry.status === 'ok',
    latency_ms: entry.ms ?? null,
  }));
}

export async function fetchUpgradeDiffs(firstLaunch = false, force = false): Promise<UpgradeDiffsResponse> {
  const params = new URLSearchParams();
  if (firstLaunch) params.set('first_launch', 'true');
  if (force) params.set('force', 'true');
  const query = params.toString() ? `?${params.toString()}` : '';
  const resp = await apiFetch(`/api/config/upgrade-diffs${query}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function applyUpgradeDiffs(selectedPaths: string[]): Promise<{ success: boolean; applied_count: number }> {
  const resp = await apiFetch('/api/config/apply-diffs', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ selected_paths: selectedPaths }),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function dismissUpgradeDiffs(): Promise<{ success: boolean }> {
  const resp = await apiFetch('/api/config/dismiss-diffs', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

// ==========================================
// Explorer & Terminal API
// ==========================================

export interface FsEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size?: number;
  is_ignored?: boolean;
}

export interface FsTreeResponse {
  path: string;
  entries: FsEntry[];
  dirs: string[];
  files: string[];
}

export async function fetchFsTree(path?: string): Promise<FsTreeResponse> {
  const params = new URLSearchParams();
  if (path) params.set('path', path);
  const q = params.toString() ? `?${params.toString()}` : '';
  const resp = await apiFetch(`/fs/tree${q}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export interface FsReadResult {
  path: string;
  content: string;
  success: boolean;
  size?: number;
  modified_ms?: number | null;
}

export async function fetchFsRead(path: string, cwd?: string): Promise<FsReadResult> {
  const params = new URLSearchParams({ path });
  if (cwd) params.set('cwd', cwd);
  const resp = await apiFetch(`/fs/read?${params.toString()}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export interface FsStatResult {
  path: string;
  exists: boolean;
  is_file: boolean;
  size: number;
  modified_ms: number | null;
}

/** 轻量文件戳：编辑器轮询它判断磁盘是否变化，变化时才拉全文。 */
export async function fetchFsStat(
  path: string,
  cwd?: string,
  signal?: AbortSignal,
): Promise<FsStatResult> {
  const params = new URLSearchParams({ path });
  if (cwd) params.set('cwd', cwd);
  const resp = await apiFetch(`/fs/stat?${params.toString()}`, {
    headers: authHeaders(),
    signal,
  });
  if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
  return resp.json();
}

export async function fetchFsWrite(
  path: string,
  content: string,
): Promise<{ success: boolean; message?: string; size?: number; modified_ms?: number | null }> {
  const resp = await apiFetch('/fs/write', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ path, content }),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function fetchFsAction(
  action: 'create_file' | 'create_dir' | 'rename' | 'delete',
  options: { path: string; new_name?: string; content?: string },
): Promise<{ success: boolean; message?: string }> {
  const resp = await apiFetch('/fs/action', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ action, ...options }),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export interface FsSearchResult {
  file: string;
  line: number;
  content: string;
  matches?: [number, number][];
}

export interface FsLocateItem {
  name: string;
  path: string;
  rel_path: string;
  is_dir: boolean;
}

export async function fetchFsLocate(q: string, path?: string): Promise<{ query: string; results: FsLocateItem[] }> {
  const params = new URLSearchParams({ q });
  if (path) params.set('path', path);
  const resp = await apiFetch(`/fs/locate?${params.toString()}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    return { query: q, results: [] };
  }
  return resp.json();
}

export async function fetchFsSearch(q: string, path?: string): Promise<{ query: string; results: FsSearchResult[] }> {
  const params = new URLSearchParams({ q });
  if (path) params.set('path', path);
  const resp = await apiFetch(`/fs/search?${params.toString()}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function createTerminalSession(options: { shell?: string; cwd?: string } = {}): Promise<{
  success: boolean;
  terminal_id: string;
  name: string;
  cwd: string;
}> {
  const resp = await apiFetch('/terminal/create', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(options),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function fetchTerminalList(cwd?: string): Promise<{
  success: boolean;
  terminals: Array<{
    id: string;
    name: string;
    cwd: string;
    shell: string;
    history: string[];
    timestamp: number;
  }>;
  platform?: 'windows' | 'macos' | 'linux';
}> {
  const q = cwd ? `?cwd=${encodeURIComponent(cwd)}` : '';
  const resp = await apiFetch(`/terminal/list${q}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) return { success: false, terminals: [] };
  return resp.json();
}

export async function closeTerminalSession(terminalId: string): Promise<{ success: boolean }> {
  const resp = await apiFetch('/terminal/close', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ terminal_id: terminalId }),
  });
  if (!resp.ok) return { success: false };
  return resp.json();
}

export async function sendTerminalInput(
  terminalId: string,
  input: string,
): Promise<{ success: boolean; output: string }> {
  const resp = await apiFetch('/terminal/input', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify({ terminal_id: terminalId, input }),
  });
  if (!resp.ok) {
    const err = await resp.json().catch(() => ({}));
    throw new Error((err as any).error || `HTTP ${resp.status}`);
  }
  return resp.json();
}

export async function getGitBinding(projectHash: string): Promise<any> {
  const resp = await apiFetch(`/api/git/binding?project_hash=${encodeURIComponent(projectHash)}`, {
    headers: authHeaders(),
  });
  if (!resp.ok) return null;
  return resp.json();
}

export async function saveGitBinding(config: any): Promise<{ success: boolean; error?: string }> {
  const resp = await apiFetch('/api/git/binding', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(config),
  });
  if (!resp.ok) {
    let errorMsg = '';
    try {
      const err = await resp.json();
      errorMsg = err.error || err.message;
    } catch {
      errorMsg = await resp.text().catch(() => '');
    }
    return { success: false, error: errorMsg || `HTTP ${resp.status}` };
  }
  return resp.json();
}

export async function generateGitHubAppToken(payload: {
  appId: number;
  privateKeyPath?: string;
  privateKey?: string;
  repoIdentifier?: string;
  projectHash?: string;
}): Promise<{
  success: boolean;
  token?: string;
  expiresAt?: number;
  installationId?: string;
  message?: string;
  error?: string;
}> {
  const resp = await apiFetch('/api/git/generate-token', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(payload),
  });
  if (!resp.ok) {
    let errorMsg = '';
    try {
      const err = await resp.json();
      errorMsg = err.error || err.message;
    } catch {
      errorMsg = await resp.text().catch(() => '');
    }
    return { success: false, error: errorMsg || `HTTP ${resp.status}` };
  }
  return resp.json();
}

export async function testGitBinding(
  config: any
): Promise<{ success: boolean; message?: string; error?: string }> {
  const resp = await apiFetch('/api/git/test', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(config),
  });
  if (!resp.ok) {
    let errorMsg = '';
    try {
      const err = await resp.json();
      errorMsg = err.error || err.message;
    } catch {
      errorMsg = await resp.text().catch(() => '');
    }
    return { success: false, error: errorMsg || `HTTP ${resp.status}` };
  }
  return resp.json();
}

// --- Scheduled Tasks API ---

export type ScheduleRule =
  | { kind: 'calendar'; dates: string[]; weekdays: number[]; times: string[] }
  | { kind: 'interval'; every_minutes: number }
  | { kind: 'daily'; time: string }
  | { kind: 'weekly'; weekday: number; time: string }
  | { kind: 'hourly' }
  | { kind: 'cron'; expr: string };

export interface ScheduleTask {
  id: string;
  title: string;
  prompt: string;
  cwd: string;
  schedule: ScheduleRule;
  permission_mode: 'auto' | 'accept_edits' | 'plan' | 'build' | string;
  notify: string;
  enabled: boolean;
  one_shot: boolean;
  session_mode: 'isolated' | 'reuse' | string;
  reuse_session_id?: string | null;
  last_session_id?: string | null;
  model?: string | null;
  overlap_policy?: 'skip' | 'queue' | string;
  created_at: number;
  last_run_at?: number | null;
  last_status?: string | null;
  next_run_at?: number | null;
}

export interface ScheduleUpsertPayload {
  title: string;
  prompt: string;
  cwd: string;
  schedule: ScheduleRule;
  permission_mode?: 'auto' | 'accept_edits' | 'plan' | 'build' | string;
  notify?: string;
  enabled?: boolean;
  one_shot?: boolean;
  session_mode?: 'isolated' | 'reuse' | string;
  reuse_session_id?: string | null;
  model?: string | null;
  overlap_policy?: 'skip' | 'queue' | string;
}

export interface AiScheduleDialogMessage {
  role: 'user' | 'assistant';
  content: string;
}

export interface AiScheduleDialogResponse {
  reply: string;
  created_tasks: ScheduleTask[];
  created_task?: ScheduleTask | null;
}

async function readApiError(resp: Response, fallback: string): Promise<string> {
  try {
    const err = await resp.json();
    if (err && typeof err === 'object') {
      return (err as { error?: string; message?: string }).error ||
        (err as { message?: string }).message ||
        fallback;
    }
  } catch {
    const txt = await resp.text().catch(() => '');
    if (txt) return txt;
  }
  return fallback;
}

export async function listSchedules(): Promise<ScheduleTask[]> {
  const resp = await apiFetch('/api/schedules', { headers: authHeaders() });
  if (!resp.ok) throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
  const data = await resp.json();
  return Array.isArray(data) ? (data as ScheduleTask[]) : [];
}

export async function createSchedule(payload: ScheduleUpsertPayload): Promise<ScheduleTask> {
  const resp = await apiFetch('/api/schedules', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(payload),
  });
  if (!resp.ok) throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
  return resp.json();
}

export async function updateSchedule(id: string, payload: ScheduleUpsertPayload): Promise<ScheduleTask> {
  const resp = await apiFetch(`/api/schedules/${encodeURIComponent(id)}`, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(payload),
  });
  if (!resp.ok) throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
  return resp.json();
}

export async function deleteSchedule(id: string): Promise<void> {
  const resp = await apiFetch(`/api/schedules/${encodeURIComponent(id)}`, {
    method: 'DELETE',
    headers: authHeaders(),
  });
  if (!resp.ok) throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
}

export async function toggleSchedule(id: string, enabled?: boolean): Promise<ScheduleTask> {
  const resp = await apiFetch(`/api/schedules/${encodeURIComponent(id)}/toggle`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(enabled === undefined ? {} : { enabled }),
  });
  if (!resp.ok) throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
  return resp.json();
}

export async function runScheduleNow(id: string): Promise<ScheduleTask> {
  const resp = await apiFetch(`/api/schedules/${encodeURIComponent(id)}/run`, {
    method: 'POST',
    headers: authHeaders(),
  });
  if (!resp.ok) throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
  return resp.json();
}

export async function sendScheduleAiDialog(payload: {
  messages: AiScheduleDialogMessage[];
  model?: string | null;
  cwd?: string;
}): Promise<AiScheduleDialogResponse> {
  const resp = await apiFetch('/api/schedules/ai-dialog', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...authHeaders() },
    body: JSON.stringify(payload),
  });
  if (!resp.ok) throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
  return resp.json();
}

/** 查询会话当前存活的前台升级任务与常驻后台服务。 */
export async function getSessionTasks(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionTasksResponse> {
  const resp = await apiFetch(`/sessions/${encodeURIComponent(sessionId)}/tasks`, {
    headers: authHeaders(),
    signal,
  });
  observeServerTime(Number(resp.headers.get('x-jeikcode-server-time')) || undefined);
  if (!resp.ok) throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
  const data = (await resp.json()) as SessionTasksResponse;
  if (typeof data.server_now_ms === 'number') {
    observeServerTime(data.server_now_ms);
  }
  return data;
}

/** 终止单个活跃后台任务并广播看板失效通知（可选校验所属会话）。 */
export async function killSessionTask(
  taskId: string,
  sessionId?: string,
): Promise<TaskKillResponse> {
  const qs = sessionId ? `?session_id=${encodeURIComponent(sessionId)}` : '';
  const resp = await apiFetch(`/tasks/${encodeURIComponent(taskId)}/kill${qs}`, {
    method: 'POST',
    headers: authHeaders(),
  });
  if (!resp.ok) throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
  return resp.json();
}

export interface TaskInputResponse {
  ok: boolean;
  task_id?: string;
  session_id?: string;
  error?: string;
}

export interface TaskInputOwnerResponse {
  ok: boolean;
  task_id?: string;
  session_id?: string;
  input_owner?: 'agent' | 'user';
  owner_epoch?: number;
  error?: string;
}

export class TaskInputConflictError extends Error {
  readonly code: 'owner_changed' | 'input_locked_by_agent';
  readonly currentEpoch?: number;
  readonly currentOwner?: 'agent' | 'user';

  constructor(
    code: 'owner_changed' | 'input_locked_by_agent',
    message: string,
    currentEpoch?: number,
    currentOwner?: 'agent' | 'user',
  ) {
    super(message);
    this.name = 'TaskInputConflictError';
    this.code = code;
    this.currentEpoch = currentEpoch;
    this.currentOwner = currentOwner;
  }
}

/** Send user input to a user-owned (handoff) PTY task. */
export async function sendSessionTaskInput(
  taskId: string,
  data: string,
  opts?: { expectedOwnerEpoch?: number; sessionId?: string },
): Promise<TaskInputResponse & { owner_epoch?: number }> {
  const resp = await apiFetch(`/tasks/${encodeURIComponent(taskId)}/input`, {
    method: 'POST',
    headers: { ...authHeaders(), 'Content-Type': 'application/json' },
    body: JSON.stringify({
      data,
      ...(typeof opts?.expectedOwnerEpoch === 'number'
        ? { expected_owner_epoch: opts.expectedOwnerEpoch }
        : {}),
      ...(opts?.sessionId ? { session_id: opts.sessionId } : {}),
    }),
  });
  if (!resp.ok) {
    if (resp.status === 409) {
      const body = await resp.json().catch(() => null) as {
        error?: string;
        current_epoch?: number;
        current_owner?: 'agent' | 'user';
      } | null;
      if (body?.error === 'owner_changed' || body?.error === 'input_locked_by_agent') {
        throw new TaskInputConflictError(
          body.error,
          body.error,
          typeof body.current_epoch === 'number' ? body.current_epoch : undefined,
          body.current_owner === 'agent' || body.current_owner === 'user'
            ? body.current_owner
            : undefined,
        );
      }
    }
    throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
  }
  return resp.json();
}

/** Transfer PTY input control between the agent and the user. */
export async function setSessionTaskInputOwner(
  taskId: string,
  owner: 'agent' | 'user',
  sessionId?: string,
): Promise<TaskInputOwnerResponse> {
  const resp = await apiFetch(`/tasks/${encodeURIComponent(taskId)}/input-owner`, {
    method: 'POST',
    headers: { ...authHeaders(), 'Content-Type': 'application/json' },
    body: JSON.stringify({
      owner,
      ...(sessionId ? { session_id: sessionId } : {}),
    }),
  });
  if (!resp.ok) throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
  return resp.json();
}

export class TaskLogCleanedError extends Error {
  readonly code = 'log_cleaned';
  readonly logPath?: string;

  constructor(message: string, logPath?: string) {
    super(message);
    this.name = 'TaskLogCleanedError';
    this.logPath = logPath;
  }
}

/** 通过 `/stream/ws` 复用通道按 `(sessionId, taskId)` 实时订阅任务日志，避免空轮询。 */
export function subscribeSessionTaskLog(opts: {
  sessionId: string;
  taskId: string;
  afterLine: number;
  onFrame: (frame: TaskLogPushFrame) => void;
  onDrop: (err?: Error) => void;
}): () => void {
  return muxSubscribeTaskLog(getToken, opts);
}

/** 分页读取后台任务日志文件（禁止直传任意路径，仅按 task_id 寻址，默认带 15s 超时保护）。 */
export async function getSessionTaskLog(
  taskId: string,
  opts?: {
    afterLine?: number;
    limit?: number;
    sessionId?: string;
    signal?: AbortSignal;
    timeoutMs?: number;
  },
): Promise<TaskLogResponse> {
  const q = new URLSearchParams();
  if (opts?.afterLine != null) q.set('after_line', String(opts.afterLine));
  if (opts?.limit != null) q.set('limit', String(opts.limit));
  if (opts?.sessionId) q.set('session_id', opts.sessionId);
  const qs = q.toString();
  const path = `/tasks/${encodeURIComponent(taskId)}/log`;
  const timeoutMs = opts?.timeoutMs ?? DEFAULT_API_TIMEOUT_MS;
  const reqCtrl = new AbortController();
  let timedOut = false;
  const onOuterAbort = () => reqCtrl.abort();
  if (opts?.signal) {
    if (opts.signal.aborted) reqCtrl.abort();
    else opts.signal.addEventListener('abort', onOuterAbort, { once: true });
  }
  const timeoutId =
    timeoutMs > 0
      ? setTimeout(() => {
          timedOut = true;
          reqCtrl.abort();
        }, timeoutMs)
      : null;
  let resp: Response;
  try {
    resp = await apiFetch(qs ? `${path}?${qs}` : path, {
      headers: authHeaders(),
      signal: reqCtrl.signal,
    });
  } catch (err) {
    if (timedOut) {
      throw new Error(`请求超时 (${Math.round(timeoutMs / 1000)}s)`);
    }
    throw err;
  } finally {
    if (timeoutId !== null) clearTimeout(timeoutId);
    if (opts?.signal) opts.signal.removeEventListener('abort', onOuterAbort);
  }
  if (!resp.ok) {
    let body: { code?: unknown; error?: unknown; log_path?: unknown } | null = null;
    try {
      body = (await resp.clone().json()) as {
        code?: unknown;
        error?: unknown;
        log_path?: unknown;
      };
    } catch {
      body = null;
    }
    if (resp.status === 410 || body?.code === 'log_cleaned') {
      const msg = typeof body?.error === 'string' && body.error.trim()
        ? body.error
        : `HTTP ${resp.status}`;
      const lp = typeof body?.log_path === 'string' ? body.log_path : undefined;
      throw new TaskLogCleanedError(msg, lp);
    }
    throw new Error(await readApiError(resp, `HTTP ${resp.status}`));
  }
  return resp.json();
}

export type SessionViewFrame =
  | ({ type: 'view_snapshot' } & SessionViewSnapshot)
  | ({ type: 'view_delta' } & SessionViewDelta);

const SESSION_VIEW_WS_INIT_TIMEOUT_MS = 1500;

/**
 * Subscribe to the unified session view stream (snapshot first, then deltas).
 * Prefers the multiplexed `/stream/ws` socket so multi-tab browsing never
 * exhausts the browser's HTTP/1.1 per-origin 6-connection pool; falls back to
 * visibility-gated SSE only when WS is unavailable or ignored by older daemons.
 */
export async function watchSessionView(
  sessionId: string,
  onFrame: (frame: SessionViewFrame) => void,
  signal?: AbortSignal,
): Promise<void> {
  if (canUseStreamMux() && !isMuxFallbackActive()) {
    const wsOutcome = await new Promise<'fallback_sse' | 'retry_ws' | 'aborted'>((resolve) => {
      let settled = false;
      let sawInitial = false;
      let initTimer: ReturnType<typeof setTimeout> | null = null;
      let unsub: (() => void) | null = null;
      const cleanup = () => {
        if (initTimer !== null) {
          clearTimeout(initTimer);
          initTimer = null;
        }
        if (signal) signal.removeEventListener('abort', onAbort);
        if (unsub) {
          const fn = unsub;
          unsub = null;
          fn();
        }
      };
      const finish = (outcome: 'fallback_sse' | 'retry_ws' | 'aborted') => {
        if (settled) return;
        settled = true;
        cleanup();
        resolve(outcome);
      };
      const onAbort = () => finish('aborted');
      if (signal?.aborted) {
        finish('aborted');
        return;
      }
      if (signal) signal.addEventListener('abort', onAbort, { once: true });
      initTimer = setTimeout(() => {
        // 兼容旧版 daemon（忽略 subscribe_session_view）：超时未收首帧时降级到可见性门控 SSE。
        if (!sawInitial) finish('fallback_sse');
      }, SESSION_VIEW_WS_INIT_TIMEOUT_MS);
      unsub = muxSubscribeSessionView(getToken, {
        sessionId,
        onFrame: (frame) => {
          sawInitial = true;
          if (initTimer !== null) {
            clearTimeout(initTimer);
            initTimer = null;
          }
          onFrame(frame as unknown as SessionViewFrame);
        },
        onDrop: (err) => {
          if (err?.name === 'MuxUnavailableError') {
            finish('fallback_sse');
            return;
          }
          finish('retry_ws');
        },
      });
    });
    if (wsOutcome === 'aborted' || signal?.aborted) {
      const error = new Error('session view aborted');
      error.name = 'AbortError';
      throw error;
    }
    if (wsOutcome === 'retry_ws') {
      return;
    }
  }

  while (!signal?.aborted) {
    // SSE 兜底模式下，后台标签页主动让出 HTTP/1.1 连接池槽位，切回前台再恢复。
    if (typeof document !== 'undefined' && document.hidden) {
      await waitUntilVisible(signal);
      if (signal?.aborted) break;
      if (canUseStreamMux() && !isMuxFallbackActive()) {
        return;
      }
    }
    let sawAny = false;
    let hiddenPaused = false;
    const streamAbort = new AbortController();
    const onParentAbort = () => streamAbort.abort();
    if (signal) {
      if (signal.aborted) streamAbort.abort();
      else signal.addEventListener('abort', onParentAbort, { once: true });
    }
    const onVisibilityChange = () => {
      if (typeof document !== 'undefined' && document.hidden) {
        hiddenPaused = true;
        streamAbort.abort();
      }
    };
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibilityChange);
    }
    try {
      const resp = await apiFetch(`/sessions/${encodeURIComponent(sessionId)}/view`, {
        headers: authHeaders(),
        signal: streamAbort.signal,
      });
      if (!resp.ok) throw new Error(`HTTP ${resp.status} ${resp.statusText}`);
      if (!resp.body) throw new Error('session view stream has no body');
      const reader = resp.body.getReader();
      const decoder = new TextDecoder();
      let buffer = '';
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          const parts = buffer.split('\n\n');
          buffer = parts.pop() ?? '';
          for (const part of parts) {
            const dataLine = part.split('\n').find((line) => line.startsWith('data:'));
            if (!dataLine) continue;
            const jsonStr = dataLine.slice('data:'.length).trim();
            if (!jsonStr) continue;
            let frame: SessionViewFrame | null = null;
            try {
              frame = JSON.parse(jsonStr) as SessionViewFrame;
            } catch {
              frame = null; /* keep-alive / malformed frame */
            }
            if (frame && (frame.type === 'view_snapshot' || frame.type === 'view_delta')) {
              sawAny = true;
              onFrame(frame);
            }
          }
        }
      } finally {
        try {
          await reader.cancel();
        } catch {
          /* ignore */
        }
      }
    } catch (err: any) {
      if (hiddenPaused && !signal?.aborted) {
        continue;
      }
      if (err?.name === 'AbortError' || signal?.aborted) {
        const error = new Error('session view aborted');
        error.name = 'AbortError';
        throw error;
      }
      // Network/HTTP error: hand control back to the caller for backoff. A
      // 404 on older daemons is terminal (legacy polling fallback takes over).
      throw err;
    } finally {
      if (signal) signal.removeEventListener('abort', onParentAbort);
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
    }
    if (signal?.aborted) {
      const error = new Error('session view aborted');
      error.name = 'AbortError';
      throw error;
    }
    // 退避重连前若 WS 冷却已过，直接返回让外层切回 `/stream/ws` 复用通道。
    if (canUseStreamMux() && !isMuxFallbackActive()) {
      return;
    }
    // Clean stream end (server reconnect / keepalive reset): reconnect promptly.
    await new Promise((resolve) => setTimeout(resolve, sawAny ? 400 : 200));
  }
}
