import type { Plugin } from 'vite';
import fs from 'node:fs';
import fsPromises from 'node:fs/promises';
import os from 'node:os';
import pathMod from 'node:path';
import { MockSettingsStore } from './mock-settings-state';
import { MockProviderStore } from './mock-provider-store';
import {
  normalizeImageCleanScope,
  normalizeImageCompressionMode,
  normalizeMaxHistoryImageMb,
  normalizeMaxHistoryImages,
  normalizeMaxSingleRequestImages,
} from './src/lib/contextCompaction.ts';
import { extractSessionSearchMatches } from './src/lib/canvasSearch.ts';
import { clonePolicyShape } from './src/lib/networkSecurityState.ts';
import {
  DEFAULT_WEBUI_TOKEN_TTL_SECS,
  ipMatchesAnyCidr,
  ipv6Prefix64,
  isLoopbackOnlyCidrs,
  parseHostCidrList,
} from './src/lib/cidrHost.ts';

const mockSettingsStore = new MockSettingsStore();
const mockProviderStore = new MockProviderStore();

type MockToolCall = {
  id: string;
  name: string;
  arguments: string;
  display?: string;
  started_at?: number;
  finished_at?: number;
  duration_ms?: number;
  switch_ms?: number;
  status?: 'running' | 'done' | 'error' | 'incomplete' | 'promoted' | 'detached';
  task_id?: string;
  background_kind?: 'promoted_foreground' | 'detached_service';
  output?: string;
};
type MockMsg = {
  id?: string;
  role: 'user' | 'assistant' | 'system';
  content: string;
  created_at: number;
  reasoning?: string;
  tool_calls?: MockToolCall[];
  elapsed_ms?: number;
  elapsed_authoritative?: boolean;
  switch_to?: string;
  switch_effort?: string;
  internal_origin?: string;
  turn_id?: number;
  notice?: {
    event_id?: string;
    part_id?: string;
    notice_kind?: 'retry' | 'timeout' | 'rate_limit' | 'compaction' | 'truncation' | 'command' | 'error' | 'warning';
    severity?: 'info' | 'warning' | 'error';
    status?: 'active' | 'settled';
  };
  system_event?: {
    kind:
      | 'task_completed'
      | 'task_failed'
      | 'user_terminated'
      | 'external_killed'
      | 'hard_timeout'
      | 'hard_timeout_warning'
      | 'daemon_restarted'
      | 'progress_pulse';
    tasks: Array<{
      task_id: string;
      kind: 'promoted_foreground' | 'detached_service';
      command: string;
      exit_code?: number;
      duration_secs: number;
      log_path?: string;
      error_snippet?: string;
      progress_summary?: string;
    }>;
  };
};
type MockSession = {
  id: string;
  name: string;
  working_dir: string;
  project_hash: string;
  created_at: number;
  updated_at: number;
  is_scheduled?: boolean;
  origin?: 'manual' | 'scheduled' | 'protocol';
  todos?: Array<{ id?: string; content: string; status: 'pending' | 'in_progress' | 'completed' }>;
  messages: MockMsg[];
};

type MockProjectTask = {
  id: string;
  project_hash: string;
  session_id: string;
  kind: 'foreground' | 'background';
  command: string;
  pid: number;
};

const MOCK_LAN_IPS = ['192.168.5.100', '10.126.126.8', '172.19.64.1', '192.168.5.60'];
const MOCK_LAN_IPV6 = ['240e:3b1:a820:10::50'];

function mockDetectedSubnets(): { ipv4: string[]; ipv6: string[]; hostV4: string[]; hostV6: string[] } {
  const hostV4: string[] = [];
  const hostV6: string[] = [];
  const ipv4: string[] = [];
  const ipv6: string[] = [];
  const pushUnique = (list: string[], value: string) => {
    if (value && !list.includes(value)) list.push(value);
  };
  try {
    const ifaces = os.networkInterfaces();
    for (const items of Object.values(ifaces)) {
      for (const info of items ?? []) {
        if (!info || info.internal) continue;
        if (info.family === 'IPv4' || (info.family as unknown) === 4) {
          const octets = info.address.split('.');
          // 排除 255 广播与链路本地 169.254.x.x
          if (octets.length === 4 && octets[3] !== '255' && !(octets[0] === '169' && octets[1] === '254')) {
            pushUnique(hostV4, info.address);
            pushUnique(ipv4, `${octets[0]}.${octets[1]}.${octets[2]}.0/24`);
            pushUnique(ipv4, `${info.address}/32`);
          }
        } else if (info.family === 'IPv6' || (info.family as unknown) === 6) {
          const lower = info.address.toLowerCase();
          if (!lower.startsWith('fe80:') && lower !== '::1') {
            pushUnique(hostV6, lower);
            const p64 = ipv6Prefix64(lower);
            if (p64) pushUnique(ipv6, p64);
            pushUnique(ipv6, `${lower}/128`);
          }
        }
      }
    }
  } catch {
    /* fallback below */
  }
  if (hostV4.length === 0) {
    for (const ip of MOCK_LAN_IPS) {
      const octets = ip.split('.');
      pushUnique(hostV4, ip);
      pushUnique(ipv4, `${octets[0]}.${octets[1]}.${octets[2]}.0/24`);
      pushUnique(ipv4, `${ip}/32`);
    }
  }
  if (hostV6.length === 0) {
    for (const ip6 of MOCK_LAN_IPV6) {
      pushUnique(hostV6, ip6);
      const p64 = ipv6Prefix64(ip6);
      if (p64) pushUnique(ipv6, p64);
      pushUnique(ipv6, `${ip6}/128`);
    }
  }
  return { ipv4, ipv6, hostV4, hostV6 };
}

function mockShareableHostsForRule(hostRule: string): string[] {
  const cidrs = parseHostCidrList(hostRule);
  if (cidrs.length === 0) return [];
  const { hostV4, hostV6 } = mockDetectedSubnets();
  const matched: string[] = [];
  for (const ip of hostV4) {
    if (ipMatchesAnyCidr(ip, cidrs) && !matched.includes(ip)) matched.push(ip);
  }
  for (const ip6 of hostV6) {
    if (ipMatchesAnyCidr(ip6, cidrs) && !matched.includes(ip6)) matched.push(ip6);
  }
  if (matched.length === 0 && isLoopbackOnlyCidrs(cidrs)) {
    const lo: string[] = [];
    if (ipMatchesAnyCidr('127.0.0.1', cidrs)) lo.push('127.0.0.1');
    if (ipMatchesAnyCidr('::1', cidrs)) lo.push('::1');
    return lo;
  }
  return matched;
}
const MOCK_REMOTE_STATE_FILE = pathMod.join(os.tmpdir(), 'jeikcode-webui-mock-remote-access.json');
const MOCK_UPDATE_SOURCE_FILE = pathMod.join(os.tmpdir(), 'jeikcode-webui-mock-update-source.json');
const mockGlobalEventSubscribers = new Set<{ write: (chunk: string) => void }>();
const mockMuxSockets = new Set<any>();

type MockChatSubscriber = {
  onEvent: (event: any) => void;
  onEnd: () => void;
};

type MockChatStream = {
  seq: number;
  events: any[];
  subs: Set<MockChatSubscriber>;
  running: boolean;
  ended: boolean;
  operationId: string;
  messageId: string;
  userEvent: any | null;
  reasoningText: string;
  reasoningRev: number;
  reasoningPartId: string;
  textText: string;
  textRev: number;
  textPartId: string;
  timers: Array<ReturnType<typeof setTimeout>>;
  startedAt: number | null;
};

const mockChatStreams = new Map<string, MockChatStream>();

type MockSessionTokenUsage = {
  prompt: number;
  completion: number;
  total: number;
  cached: number;
  cached_estimated: boolean;
  ctx_window: number;
  turn_output: number;
  turn_billable: number;
  turn_id: number;
  context_breakdown: Record<string, number>;
};
const mockSessionTokenUsage = new Map<string, MockSessionTokenUsage>();

function recordMockTokenUsage(
  sessionId: string,
  args: {
    prompt: number;
    completion: number;
    cached: number;
    turnId: number;
    breakdown: Record<string, number>;
  },
) {
  const prev = mockSessionTokenUsage.get(sessionId);
  const prevOutput = prev && prev.turn_id === args.turnId ? prev.turn_output : 0;
  const prevBillable = prev && prev.turn_id === args.turnId ? prev.turn_billable : 0;
  mockSessionTokenUsage.set(sessionId, {
    prompt: args.prompt,
    completion: args.completion,
    total: args.prompt + args.completion,
    cached: args.cached,
    cached_estimated: false,
    ctx_window: 1_000_000,
    turn_output: prevOutput + args.completion,
    turn_billable:
      prevBillable + args.completion + Math.max(0, args.prompt - args.cached),
    turn_id: args.turnId,
    context_breakdown: args.breakdown,
  });
}

function getMockChatStream(sessionId: string): MockChatStream {
  let stream = mockChatStreams.get(sessionId);
  if (!stream) {
    stream = {
      seq: 0,
      events: [],
      subs: new Set(),
      running: false,
      ended: false,
      operationId: '',
      messageId: '',
      userEvent: null,
      reasoningText: '',
      reasoningRev: 0,
      reasoningPartId: '',
      textText: '',
      textRev: 0,
      textPartId: '',
      timers: [],
      startedAt: null,
    };
    mockChatStreams.set(sessionId, stream);
  }
  return stream;
}

function resetMockChatTurn(sessionId: string, operationId: string, messageId: string): MockChatStream {
  const stream = getMockChatStream(sessionId);
  for (const timer of stream.timers) clearTimeout(timer);
  stream.timers = [];
  stream.events = [];
  stream.running = true;
  stream.ended = false;
  stream.operationId = operationId;
  stream.messageId = messageId;
  stream.userEvent = null;
  stream.reasoningText = '';
  stream.reasoningRev = 0;
  stream.reasoningPartId = `${messageId}:1:reasoning`;
  stream.textText = '';
  stream.textRev = 0;
  stream.textPartId = `${messageId}:2:text`;
  stream.startedAt = Date.now();
  return stream;
}

function publishMockChatEvent(sessionId: string, raw: Record<string, any>) {
  const stream = getMockChatStream(sessionId);
  stream.seq += 1;
  const frame: Record<string, any> = { ...raw, seq: stream.seq };
  if (frame.replay === undefined && (frame.type === 'user' || frame.type === 'reasoning' || frame.type === 'text')) {
    frame.replay = false;
  }
  if (frame.replay === false) {
    if (frame.type === 'reasoning') stream.reasoningText += String(frame.content ?? '');
    if (frame.type === 'text') stream.textText += String(frame.content ?? '');
    if (frame.type === 'user') stream.userEvent = frame;
  }
  stream.events.push(frame);
  if (stream.events.length > 800) stream.events.splice(0, stream.events.length - 800);
  for (const sub of [...stream.subs]) {
    try {
      sub.onEvent(frame);
    } catch {}
  }
  return frame;
}

function finishMockChatTurn(sessionId: string, doneFrame: Record<string, any>) {
  const stream = getMockChatStream(sessionId);
  if (!stream.running) return;
  stream.running = false;
  stream.ended = true;
  publishMockChatEvent(sessionId, doneFrame);
  for (const sub of [...stream.subs]) {
    try {
      sub.onEnd();
    } catch {}
  }
  stream.subs.clear();
}

function subscribeMockChatStream(
  sessionId: string,
  afterSeq: number | undefined,
  sub: MockChatSubscriber,
  opts?: { standby?: boolean },
): () => void {
  const stream = getMockChatStream(sessionId);
  if (stream.running) {
    if (typeof afterSeq === 'number' && Number.isFinite(afterSeq) && afterSeq >= 0) {
      for (const ev of stream.events) {
        if (typeof ev.seq === 'number' && ev.seq > afterSeq) {
          sub.onEvent(ev);
        }
      }
    } else {
      if (stream.userEvent) {
        sub.onEvent({ ...stream.userEvent, replay: true, seq: stream.seq });
      }
      if (stream.reasoningText) {
        sub.onEvent({
          type: 'reasoning',
          content: stream.reasoningText,
          message_id: stream.messageId,
          part_id: stream.reasoningPartId,
          part_seq: 1,
          part_rev: stream.reasoningRev,
          replay: true,
          seq: stream.seq,
        });
      }
      if (stream.textText) {
        sub.onEvent({
          type: 'text',
          content: stream.textText,
          message_id: stream.messageId,
          part_id: stream.textPartId,
          part_seq: 2,
          part_rev: stream.textRev,
          replay: true,
          seq: stream.seq,
        });
      }
    }
    stream.subs.add(sub);
    return () => {
      stream.subs.delete(sub);
    };
  }
  if (opts?.standby) {
    stream.subs.add(sub);
    return () => {
      stream.subs.delete(sub);
    };
  }
  sub.onEvent({ type: 'done', tokens: 0, tool_calls: 0, session_id: sessionId, stop_reason: 'not_active' });
  sub.onEnd();
  return () => {};
}

type MockUpdateSourceState = {
  region: 'global' | 'china';
  mirror: string;
  custom_mirrors: string[];
};

function loadMockUpdateSourceState(): MockUpdateSourceState {
  const fallback: MockUpdateSourceState = {
    region: 'global',
    mirror: 'https://g.blfrp.cn',
    custom_mirrors: [],
  };
  try {
    if (!fs.existsSync(MOCK_UPDATE_SOURCE_FILE)) return fallback;
    const raw = JSON.parse(fs.readFileSync(MOCK_UPDATE_SOURCE_FILE, 'utf8'));
    return {
      region: raw?.region === 'china' ? 'china' : 'global',
      mirror: typeof raw?.mirror === 'string' && raw.mirror.trim() ? raw.mirror.trim() : fallback.mirror,
      custom_mirrors: Array.isArray(raw?.custom_mirrors)
        ? raw.custom_mirrors.filter((v: unknown): v is string => typeof v === 'string' && v.trim().length > 0)
        : [],
    };
  } catch {
    return fallback;
  }
}

function saveMockUpdateSourceState(next: MockUpdateSourceState): void {
  try {
    fs.writeFileSync(MOCK_UPDATE_SOURCE_FILE, JSON.stringify(next, null, 2), 'utf8');
  } catch {}
}

let mockUpdateStatusState: {
  status: 'idle' | 'downloading' | 'ready' | 'installing' | 'done' | 'error';
  progress: number;
  bytes: number;
  total: number;
  error?: string | null;
} = {
  status: 'idle',
  progress: 0,
  bytes: 0,
  total: 0,
};
let mockUpdateTimer: ReturnType<typeof setInterval> | null = null;

type MockTlsMode = 'self_signed' | 'acme' | 'custom';
type MockTlsProvisioningStatus = 'idle' | 'running' | 'succeeded' | 'failed' | 'cancelled';
type MockTlsLogLevel = 'info' | 'ok' | 'error' | 'stop';

type MockTlsTextEntry = {
  key: string;
  params?: Record<string, string>;
  level?: MockTlsLogLevel;
  detail_entry?: MockTlsTextEntry;
  text: string;
};

type MockTlsProvisioningState = {
  job_id: string;
  mode: MockTlsMode;
  status: MockTlsProvisioningStatus;
  target?: string;
  target_key?: string | null;
  logs: string[];
  log_entries: MockTlsTextEntry[];
  started_at: number;
  updated_at: number;
  error?: string | null;
  error_entry?: MockTlsTextEntry | null;
};

type MockRemoteAccessState = {
  host: string;
  port: number;
  protocol: 'http' | 'https';
  token: string;
  no_token: boolean;
  tls: {
    mode: MockTlsMode;
    ready: boolean;
    domain: string;
    cert_path: string;
    key_path: string;
    hosts: string[];
    error?: string;
    error_entry?: MockTlsTextEntry | null;
    provisioning?: MockTlsProvisioningState | null;
  };
};

function mockTlsEntry(
  key: string,
  text: string,
  opts?: { params?: Record<string, string>; level?: MockTlsLogLevel; detail_entry?: MockTlsTextEntry },
): MockTlsTextEntry {
  return {
    key,
    ...(opts?.params ? { params: opts.params } : {}),
    ...(opts?.level ? { level: opts.level } : {}),
    ...(opts?.detail_entry ? { detail_entry: opts.detail_entry } : {}),
    text,
  };
}

function createDefaultMockRemoteState(): MockRemoteAccessState {
  return {
    host: '0.0.0.0/0,::/0',
    port: 13461,
    protocol: 'http',
    token: 'sk-6310-18de5b5a3e2a9050',
    no_token: false,
    tls: {
      mode: 'self_signed',
      ready: false,
      domain: '',
      cert_path: '',
      key_path: '',
      hosts: [],
      provisioning: null,
    },
  };
}

function loadMockRemoteAccessState(): MockRemoteAccessState {
  const fallback = createDefaultMockRemoteState();
  try {
    if (!fs.existsSync(MOCK_REMOTE_STATE_FILE)) return fallback;
    const raw = fs.readFileSync(MOCK_REMOTE_STATE_FILE, 'utf8');
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') return fallback;
    return {
      host: typeof parsed.host === 'string' && parsed.host.trim() ? parsed.host.trim() : fallback.host,
      port: Number(parsed.port) || fallback.port,
      protocol: parsed.protocol === 'https' ? 'https' : 'http',
      token: typeof parsed.token === 'string' ? parsed.token : fallback.token,
      no_token: Boolean(parsed.no_token),
      tls: {
        mode:
          parsed.tls?.mode === 'acme' || parsed.tls?.mode === 'custom'
            ? parsed.tls.mode
            : 'self_signed',
        ready: Boolean(parsed.tls?.ready),
        domain: typeof parsed.tls?.domain === 'string' ? parsed.tls.domain : '',
        cert_path: typeof parsed.tls?.cert_path === 'string' ? parsed.tls.cert_path : '',
        key_path: typeof parsed.tls?.key_path === 'string' ? parsed.tls.key_path : '',
        hosts: Array.isArray(parsed.tls?.hosts) ? parsed.tls.hosts : [],
        error: typeof parsed.tls?.error === 'string' ? parsed.tls.error : undefined,
        provisioning:
          parsed.tls?.provisioning && parsed.tls.provisioning.status === 'running'
            ? (() => {
                const stopEntry = mockTlsEntry(
                  'remote.tlsLogRestartInterrupted',
                  '[STOP] Service restart detected; previous certificate provisioning did not finish. Click Retry.',
                  { level: 'stop' },
                );
                const errEntry = mockTlsEntry(
                  'remote.tlsErrRestartInterrupted',
                  'Previous certificate provisioning was interrupted by service restart; click Retry to continue.',
                );
                const prevEntries: MockTlsTextEntry[] = Array.isArray(parsed.tls.provisioning.log_entries)
                  ? parsed.tls.provisioning.log_entries
                  : [];
                return {
                  ...parsed.tls.provisioning,
                  status: 'cancelled',
                  error: errEntry.text,
                  error_entry: errEntry,
                  logs: [
                    ...(Array.isArray(parsed.tls.provisioning.logs)
                      ? parsed.tls.provisioning.logs
                      : []),
                    stopEntry.text,
                  ],
                  log_entries: [...prevEntries, stopEntry],
                };
              })()
            : parsed.tls?.provisioning || null,
      },
    };
  } catch {
    return fallback;
  }
}

const mockRemoteAccessState: MockRemoteAccessState = loadMockRemoteAccessState();
let mockTlsTimers: ReturnType<typeof setTimeout>[] = [];

function clearMockTlsTimers() {
  for (const timer of mockTlsTimers) {
    clearTimeout(timer);
  }
  mockTlsTimers = [];
}

function persistMockRemoteState() {
  try {
    fs.writeFileSync(MOCK_REMOTE_STATE_FILE, JSON.stringify(mockRemoteAccessState, null, 2), 'utf8');
  } catch {
    /* ignore */
  }
}

function broadcastMockGlobalEvent(event: Record<string, any>) {
  const payload = `data: ${JSON.stringify(event)}\n\n`;
  for (const sub of [...mockGlobalEventSubscribers]) {
    try {
      sub.write(payload);
    } catch {
      mockGlobalEventSubscribers.delete(sub);
    }
  }
  const wsPayload = JSON.stringify({ channel: 'global', event });
  for (const ws of [...mockMuxSockets]) {
    try {
      if (ws.readyState === 1) ws.send(wsPayload);
    } catch {
      mockMuxSockets.delete(ws);
    }
  }
}

function broadcastMockRemoteUpdate() {
  persistMockRemoteState();
  broadcastMockGlobalEvent({
    type: 'remote_access_updated',
    status: buildMockRemotePayload(),
  });
}

function buildMockRemotePayload() {
  const { host, port, protocol, token, no_token, tls } = mockRemoteAccessState;
  const q = !no_token && token ? `/?token=${encodeURIComponent(token)}` : '/';
  const baseHosts = mockShareableHostsForRule(host);
  const detected = mockDetectedSubnets();
  let urls: string[] = [];

  if (protocol === 'http') {
    urls = baseHosts.map((h) => `http://${h.includes(':') && !h.startsWith('[') ? `[${h}]` : h}:${port}${q}`);
  } else if (tls.ready) {
    if (tls.mode === 'acme' && tls.domain) {
      urls = [`https://${tls.domain}:${port}${q}`];
    } else if (tls.mode === 'custom' && tls.hosts.length > 0) {
      urls = tls.hosts.map((h) => `https://${h.includes(':') && !h.startsWith('[') ? `[${h}]` : h}:${port}${q}`);
    } else if (tls.mode === 'self_signed') {
      urls = baseHosts.map((h) => `https://${h.includes(':') && !h.startsWith('[') ? `[${h}]` : h}:${port}${q}`);
    }
  }

  return {
    active: true,
    host,
    port,
    protocol,
    token: no_token ? '' : token,
    no_token,
    urls,
    detected_ipv4: detected.ipv4,
    detected_ipv6: detected.ipv6,
    active_session_count: Number((mockRemoteAccessState as Record<string, any>).active_session_count ?? 0),
    pending_restart: Boolean((mockRemoteAccessState as Record<string, any>).pending_restart),
    launch_mode: String((mockRemoteAccessState as Record<string, any>).launch_mode ?? 'desktop'),
    tls: {
      ...tls,
      provisioning: tls.provisioning
        ? {
            ...tls.provisioning,
            logs: [...tls.provisioning.logs],
            log_entries: [...(tls.provisioning.log_entries ?? [])],
          }
        : null,
    },
  };
}

function getProvisioningPlan(mode: MockTlsMode, host: string, domain: string, certPath: string, keyPath: string) {
  const baseHosts = mockShareableHostsForRule(host);
  if (mode === 'acme') {
    if (!domain || !domain.includes('.')) {
      const errEntry = mockTlsEntry(
        'remote.tlsErrInvalidDomain',
        'Enter a valid public domain (e.g. ai.example.com); IP addresses or empty values are not allowed.',
      );
      const failLogEntry = mockTlsEntry('remote.tlsLogErrorLine', `[ERR] ${errEntry.text}`, {
        level: 'error',
        detail_entry: errEntry,
      });
      return {
        target: domain || '(domain not set)',
        targetKey: domain ? null : 'remote.tlsEmptyDomain',
        failAt: 0,
        failLogEntry,
        failErrorEntry: errEntry,
        steps: [
          mockTlsEntry(
            'remote.tlsLogAcmeInit',
            "[01/05] Initializing Let's Encrypt domain certificate provisioning…",
            { level: 'info' },
          ),
        ],
        hosts: [] as string[],
      };
    }
    if (domain.toLowerCase().includes('fail')) {
      const errEntry = mockTlsEntry(
        'remote.tlsErrAcmeFailed',
        `ACME validation failed for ${domain}; check DNS records and port 80 connectivity, then retry.`,
        { params: { domain } },
      );
      const failLogEntry = mockTlsEntry('remote.tlsLogErrorLine', `[ERR] ${errEntry.text}`, {
        level: 'error',
        detail_entry: errEntry,
      });
      return {
        target: domain,
        targetKey: null,
        failAt: 2,
        failLogEntry,
        failErrorEntry: errEntry,
        steps: [
          mockTlsEntry(
            'remote.tlsLogAcmeInit',
            "[01/05] Initializing Let's Encrypt domain certificate provisioning…",
            { level: 'info' },
          ),
          mockTlsEntry(
            'remote.tlsLogAcmeAccount',
            `[02/05] Fetching Let's Encrypt ACME directory and registering email-less account (${domain})…`,
            { params: { domain }, level: 'info' },
          ),
          mockTlsEntry(
            'remote.tlsLogAcmePort80',
            '[03/05] Started temporary HTTP-01 challenge listener on port 80; waiting for CA verification…',
            { level: 'info' },
          ),
        ],
        hosts: [domain],
      };
    }
    return {
      target: domain,
      targetKey: null,
      failAt: -1,
      failLogEntry: null as MockTlsTextEntry | null,
      failErrorEntry: null as MockTlsTextEntry | null,
      steps: [
        mockTlsEntry(
          'remote.tlsLogAcmeInit',
          "[01/05] Initializing Let's Encrypt domain certificate provisioning…",
          { level: 'info' },
        ),
        mockTlsEntry(
          'remote.tlsLogAcmeAccount',
          `[02/05] Fetching Let's Encrypt ACME directory and registering email-less account (${domain})…`,
          { params: { domain }, level: 'info' },
        ),
        mockTlsEntry(
          'remote.tlsLogAcmePort80',
          '[03/05] Started temporary HTTP-01 challenge listener on port 80; waiting for CA verification…',
          { level: 'info' },
        ),
        mockTlsEntry(
          'remote.tlsLogAcmeCsr',
          `[04/05] Domain ownership verified; submitting CSR and downloading trusted certificate (${domain})…`,
          { params: { domain }, level: 'info' },
        ),
        mockTlsEntry(
          'remote.tlsLogAcmeApply',
          '[05/05] Certificate verified and saved to ~/.jeikcode/certs/acme/; applying HTTPS listener…',
          { level: 'info' },
        ),
      ],
      hosts: [domain],
    };
  }

  if (mode === 'custom') {
    if (!certPath || !keyPath) {
      const errEntry = mockTlsEntry(
        'remote.tlsErrCustomPathsMissing',
        'Enter both certificate and private key file paths to parse the local certificate before showing access links.',
      );
      const failLogEntry = mockTlsEntry('remote.tlsLogErrorLine', `[ERR] ${errEntry.text}`, {
        level: 'error',
        detail_entry: errEntry,
      });
      return {
        target: certPath || '(path not set)',
        targetKey: certPath ? null : 'remote.tlsEmptyPath',
        failAt: 0,
        failLogEntry,
        failErrorEntry: errEntry,
        steps: [
          mockTlsEntry(
            'remote.tlsLogCustomInit',
            '[01/03] Initializing custom local certificate parser…',
            { level: 'info' },
          ),
        ],
        hosts: [] as string[],
      };
    }
    const hosts = ['custom-cert.example.com', '192.168.5.100'];
    return {
      target: certPath,
      targetKey: null,
      failAt: -1,
      failLogEntry: null as MockTlsTextEntry | null,
      failErrorEntry: null as MockTlsTextEntry | null,
      steps: [
        mockTlsEntry(
          'remote.tlsLogCustomInit',
          '[01/03] Initializing custom local certificate parser…',
          { level: 'info' },
        ),
        mockTlsEntry(
          'remote.tlsLogCustomRead',
          `[02/03] Reading and verifying PEM certificate (${certPath}) and private key (${keyPath})…`,
          { params: { cert: certPath, key: keyPath }, level: 'info' },
        ),
        mockTlsEntry(
          'remote.tlsLogCustomApply',
          `[03/03] Certificate verified (hosts: ${hosts.join(', ')}); hot-reloading HTTPS listener…`,
          { params: { hosts: hosts.join(', ') }, level: 'info' },
        ),
      ],
      hosts,
    };
  }

  const ipList = baseHosts.join(', ');
  return {
    target: ipList,
    targetKey: null,
    failAt: -1,
    failLogEntry: null as MockTlsTextEntry | null,
    failErrorEntry: null as MockTlsTextEntry | null,
    steps: [
      mockTlsEntry(
        'remote.tlsLogSelfSignedInit',
        '[01/04] Initializing LAN self-signed certificate provisioning…',
        { level: 'info' },
      ),
      mockTlsEntry(
        'remote.tlsLogSelfSignedCa',
        `[02/04] Preparing local root CA and LAN SAN addresses (${ipList})…`,
        { params: { ips: ipList }, level: 'info' },
      ),
      mockTlsEntry(
        'remote.tlsLogSelfSignedSaved',
        '[03/04] Issued ECDSA P-256 server certificate and saved to ~/.jeikcode/certs/self-signed/.',
        { level: 'info' },
      ),
      mockTlsEntry(
        'remote.tlsLogSelfSignedApply',
        '[04/04] Certificate and private key verified; hot-reloading HTTPS listener…',
        { level: 'info' },
      ),
    ],
    hosts: baseHosts,
  };
}

function startMockTlsProvisioning() {
  clearMockTlsTimers();
  const now = Date.now();
  const { host, tls } = mockRemoteAccessState;
  const plan = getProvisioningPlan(tls.mode, host, tls.domain, tls.cert_path, tls.key_path);
  const jobId = `tls_${now.toString(36)}_${Math.random().toString(36).slice(2, 6)}`;

  mockRemoteAccessState.tls = {
    ...tls,
    ready: false,
    hosts: [],
    error: undefined,
    error_entry: null,
    provisioning: {
      job_id: jobId,
      mode: tls.mode,
      status: 'running',
      target: plan.target,
      target_key: plan.targetKey,
      logs: [plan.steps[0].text],
      log_entries: [plan.steps[0]],
      started_at: now,
      updated_at: now,
      error: null,
      error_entry: null,
    },
  };
  broadcastMockRemoteUpdate();

  if (plan.failAt === 0 && plan.failLogEntry && plan.failErrorEntry) {
    const failLogEntry = plan.failLogEntry;
    const failErrorEntry = plan.failErrorEntry;
    const timer = setTimeout(() => {
      const prov = mockRemoteAccessState.tls.provisioning;
      if (!prov || prov.job_id !== jobId || prov.status !== 'running') return;
      prov.logs.push(failLogEntry.text);
      prov.log_entries.push(failLogEntry);
      prov.status = 'failed';
      prov.error = failErrorEntry.text;
      prov.error_entry = failErrorEntry;
      prov.updated_at = Date.now();
      mockRemoteAccessState.tls.ready = false;
      mockRemoteAccessState.tls.error = failErrorEntry.text;
      mockRemoteAccessState.tls.error_entry = failErrorEntry;
      broadcastMockRemoteUpdate();
    }, 350);
    mockTlsTimers.push(timer);
    return buildMockRemotePayload();
  }

  plan.steps.slice(1).forEach((entry, offset) => {
    const stepIndex = offset + 1;
    const timer = setTimeout(() => {
      const prov = mockRemoteAccessState.tls.provisioning;
      if (!prov || prov.job_id !== jobId || prov.status !== 'running') return;
      prov.logs.push(entry.text);
      prov.log_entries.push(entry);
      prov.updated_at = Date.now();

      if (plan.failAt === stepIndex && plan.failLogEntry && plan.failErrorEntry) {
        const failLogEntry = plan.failLogEntry;
        const failErrorEntry = plan.failErrorEntry;
        const errTimer = setTimeout(() => {
          const cur = mockRemoteAccessState.tls.provisioning;
          if (!cur || cur.job_id !== jobId || cur.status !== 'running') return;
          cur.logs.push(failLogEntry.text);
          cur.log_entries.push(failLogEntry);
          cur.status = 'failed';
          cur.error = failErrorEntry.text;
          cur.error_entry = failErrorEntry;
          cur.updated_at = Date.now();
          mockRemoteAccessState.tls.ready = false;
          mockRemoteAccessState.tls.error = failErrorEntry.text;
          mockRemoteAccessState.tls.error_entry = failErrorEntry;
          broadcastMockRemoteUpdate();
        }, 450);
        mockTlsTimers.push(errTimer);
        broadcastMockRemoteUpdate();
        return;
      }

      if (stepIndex === plan.steps.length - 1) {
        const okEntry = mockTlsEntry(
          'remote.tlsLogSucceeded',
          '[OK] Certificate issued and verified successfully; persisted and active.',
          { level: 'ok' },
        );
        prov.logs.push(okEntry.text);
        prov.log_entries.push(okEntry);
        prov.status = 'succeeded';
        prov.error = null;
        prov.error_entry = null;
        mockRemoteAccessState.tls.ready = true;
        mockRemoteAccessState.tls.error = undefined;
        mockRemoteAccessState.tls.error_entry = null;
        mockRemoteAccessState.tls.hosts = plan.hosts;
      }
      broadcastMockRemoteUpdate();
    }, (offset + 1) * 650);
    mockTlsTimers.push(timer);
  });

  return buildMockRemotePayload();
}

function cancelMockTlsProvisioning() {
  clearMockTlsTimers();
  const prov = mockRemoteAccessState.tls.provisioning;
  if (prov && prov.status === 'running') {
    const stopEntry = mockTlsEntry(
      'remote.tlsLogStopped',
      '[STOP] Certificate provisioning stopped by user.',
      { level: 'stop' },
    );
    const errEntry = mockTlsEntry(
      'remote.tlsErrStopped',
      'Certificate provisioning stopped. Update settings or click Retry.',
    );
    prov.logs.push(stopEntry.text);
    prov.log_entries.push(stopEntry);
    prov.status = 'cancelled';
    prov.error = errEntry.text;
    prov.error_entry = errEntry;
    prov.updated_at = Date.now();
    mockRemoteAccessState.tls.ready = false;
    mockRemoteAccessState.tls.error = errEntry.text;
    mockRemoteAccessState.tls.error_entry = errEntry;
  }
  broadcastMockRemoteUpdate();
  return buildMockRemotePayload();
}

function retryMockTlsProvisioning() {
  mockRemoteAccessState.protocol = 'https';
  return startMockTlsProvisioning();
}

function applyMockRemoteAccessUpdate(body: Record<string, any>) {
  if (body.cancel_pending_restart) {
    (mockRemoteAccessState as Record<string, any>).pending_restart = false;
    broadcastMockRemoteUpdate();
    return buildMockRemotePayload();
  }
  const host = typeof body.host === 'string' && body.host.trim() ? body.host.trim() : '0.0.0.0/0,::/0';
  const port = Number(body.port) || 13461;
  const noToken = Boolean(body.no_token);
  const token = noToken
    ? ''
    : typeof body.token === 'string'
      ? body.token
      : mockRemoteAccessState.token;
  const protocol: 'http' | 'https' = body.protocol === 'https' ? 'https' : 'http';
  const tlsMode: MockTlsMode =
    body.tls_mode === 'acme' || body.tls_mode === 'custom' ? body.tls_mode : 'self_signed';
  const domain = typeof body.tls_domain === 'string' ? body.tls_domain.trim() : '';
  const certPath = typeof body.tls_cert_path === 'string' ? body.tls_cert_path.trim() : '';
  const keyPath = typeof body.tls_key_path === 'string' ? body.tls_key_path.trim() : '';

  const prevTls = mockRemoteAccessState.tls;
  const hostChanged = host !== mockRemoteAccessState.host;
  const sameCertTarget =
    prevTls.ready &&
    prevTls.mode === tlsMode &&
    prevTls.domain === domain &&
    prevTls.cert_path === certPath &&
    prevTls.key_path === keyPath &&
    !(tlsMode === 'self_signed' && hostChanged);

  mockRemoteAccessState.host = host;
  mockRemoteAccessState.port = port;
  mockRemoteAccessState.no_token = noToken;
  mockRemoteAccessState.token = noToken ? '' : token;
  mockRemoteAccessState.protocol = protocol;
  if (body.restart_when_idle) {
    const activeCount = Number((mockRemoteAccessState as Record<string, any>).active_session_count ?? 0);
    (mockRemoteAccessState as Record<string, any>).pending_restart = activeCount > 0;
  } else if (body.restart) {
    (mockRemoteAccessState as Record<string, any>).pending_restart = false;
  }

  if (protocol === 'http') {
    clearMockTlsTimers();
    mockRemoteAccessState.tls = {
      ...prevTls,
      ready: false,
      error: undefined,
      error_entry: null,
    };
    broadcastMockRemoteUpdate();
    return buildMockRemotePayload();
  }

  mockRemoteAccessState.tls = {
    mode: tlsMode,
    ready: sameCertTarget,
    domain,
    cert_path: certPath,
    key_path: keyPath,
    hosts: sameCertTarget
      ? tlsMode === 'self_signed'
        ? mockShareableHostsForRule(host)
        : prevTls.hosts
      : [],
    error: undefined,
    error_entry: null,
    provisioning: prevTls.provisioning || null,
  };

  if (sameCertTarget) {
    broadcastMockRemoteUpdate();
    return buildMockRemotePayload();
  }

  return startMockTlsProvisioning();
}

function mockNow() {
  return Date.now();
}

function newMockId(prefix: string) {
  return `${prefix}_${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

function readJsonBody(req: { on: (ev: string, cb: (c?: Buffer) => void) => void }): Promise<any> {
  return new Promise((resolve) => {
    const chunks: Buffer[] = [];
    req.on('data', (c?: Buffer) => {
      if (c) chunks.push(c);
    });
    req.on('end', () => {
      const raw = Buffer.concat(chunks).toString('utf8');
      if (!raw) return resolve({});
      try {
        resolve(JSON.parse(raw));
      } catch {
        resolve({});
      }
    });
  });
}

function safeDecode(buf: Buffer | string): string {
  if (typeof buf === 'string') return buf;
  if (!Buffer.isBuffer(buf)) return String(buf || '');
  try {
    return new TextDecoder('utf8', { fatal: true }).decode(buf);
  } catch {
    try {
      return new TextDecoder('gbk').decode(buf);
    } catch {
      return buf.toString('utf8');
    }
  }
}

function cleanTerminalOutput(raw: string): string {
  return raw
    .replace(/\x1b\[\?[0-9;]*[a-zA-Z]/g, '')
    .replace(/\x1b\[r/g, '')
    .replace(/\x1b\[\d+;\d+r/g, '');
}

function resolveGitBashPath(): string {
  const candidates = [
    'C:\\Program Files\\Git\\bin\\bash.exe',
    'C:\\Program Files\\Git\\usr\\bin\\bash.exe',
    'C:\\Program Files (x86)\\Git\\bin\\bash.exe',
    'C:\\Program Files (x86)\\Git\\usr\\bin\\bash.exe',
  ];
  for (const p of candidates) {
    if (fs.existsSync(p)) return p;
  }
  if (process.env.LOCALAPPDATA) {
    const localP = pathMod.join(process.env.LOCALAPPDATA, 'Programs', 'Git', 'bin', 'bash.exe');
    if (fs.existsSync(localP)) return localP;
  }
  try {
    const { execSync } = require('node:child_process');
    const out = execSync('where bash', { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] });
    const lines = out.split(/\r?\n/).map((s: string) => s.trim()).filter(Boolean);
    const gitBash = lines.find((l: string) => !l.toLowerCase().includes('system32') && !l.toLowerCase().includes('windowsapps'));
    if (gitBash && fs.existsSync(gitBash)) return gitBash;
  } catch {}
  return 'bash.exe';
}

export function mockApiPlugin(): Plugin {
  const mockTerminalStore = new Map<string, any>();
  let mockTurnSeq = 0;

  async function getOrCreateTerminalSession(
    termId: string,
    reqCwd?: string,
    shellName?: string,
    initialCols = 140,
    initialRows = 36
  ) {
    let session = mockTerminalStore.get(termId);
    if (session && session.pty) return session;

    const targetCwd = reqCwd ? pathMod.resolve(reqCwd) : process.cwd();
    const shell = (shellName || 'powershell').toLowerCase();
    const count = mockTerminalStore.size + 1;
    const name = `${shellName || 'powershell'} ${count}`;

    let ptyProc: any = null;
    const isWin = process.platform === 'win32';
    const isMac = process.platform === 'darwin';
    let bin = isWin ? 'powershell.exe' : 'bash';
    let args: string[] = ['-NoLogo'];
    let customEnv: Record<string, string> = {};

    if (isWin) {
      if (shell.includes('cmd')) {
        bin = 'cmd.exe';
        args = ['/K'];
      } else if (shell.includes('git') || shell.includes('gitbash') || (shell.includes('bash') && !shell.includes('wsl'))) {
        // 精准定位 Windows 原生 Git Bash，彻底杜绝被 System32/bash.exe 劫持到 WSL
        bin = resolveGitBashPath();
        args = ['--login', '-i'];
        customEnv = {
          MSYSTEM: 'MINGW64',
          CHERE_INVOKING: '1',
        };
      } else if (shell.includes('wsl')) {
        bin = 'wsl.exe';
        args = ['--cd', targetCwd];
      } else {
        bin = 'powershell.exe';
        args = ['-NoLogo'];
      }
    } else if (isMac) {
      bin = shell.includes('bash') ? (fs.existsSync('/bin/bash') ? '/bin/bash' : 'bash') : (fs.existsSync('/bin/zsh') ? '/bin/zsh' : 'zsh');
      args = ['-l'];
    } else {
      // Linux: 优先用户配置 shell，带 -l login 模式加载完整环境变量
      bin = shell.includes('zsh') ? 'zsh' : shell.includes('sh') && !shell.includes('bash') ? 'sh' : 'bash';
      args = ['-l'];
    }

    try {
      const ptyModule = await import('node-pty');
      const pty = ptyModule.default || ptyModule;
      ptyProc = pty.spawn(bin, args, {
        name: 'xterm-256color',
        cols: Math.max(120, initialCols),
        rows: Math.max(20, initialRows),
        cwd: targetCwd,
        env: {
          ...process.env,
          ...customEnv,
          TERM: 'xterm-256color',
          COLORTERM: 'truecolor',
        },
      });
    } catch (e) {
      console.warn('[mock-server] Failed to spawn node-pty:', e);
    }

    session = {
      id: termId,
      name,
      cwd: targetCwd,
      shell: shellName || 'powershell',
      pty: ptyProc,
      buffer: '',
      sockets: new Set(),
      timestamp: Date.now(),
    };

    if (ptyProc) {
      ptyProc.onData((data: string) => {
        // 清理 ConPTY 极端 resize 刷新的空行级联，避免断线重连/初次挂载时导致视口断层
        const cleaned = data.replace(/(\u001b\[K\r\n){6,}/g, '\r\n');
        if (data.includes('\u001b[2J') || data.includes('\u001b[3J')) {
          session.buffer = cleaned;
        } else {
          session.buffer = (session.buffer || '') + cleaned;
        }
        if (session.buffer.length > 500000) {
          session.buffer = session.buffer.slice(-250000);
        }
        if (session.sockets) {
          for (const ws of session.sockets) {
            if (ws.readyState === 1 /* OPEN */) {
              try {
                ws.send(data);
              } catch {}
            }
          }
        }
      });

      ptyProc.onExit(() => {
        if (session.sockets) {
          for (const ws of session.sockets) {
            try {
              ws.send('\r\n[Process exited]\r\n');
            } catch {}
          }
        }
      });
    }

    mockTerminalStore.set(termId, session);
    return session;
  }
  const sessionQueues = new Map<string, any[]>();
  const runningChats = new Set<string>(['sess_ag_stream']);
  const mockProjectTasks: MockProjectTask[] = [
    {
      id: 'task_ag_fg_1',
      project_hash: 'proj_antigravity',
      session_id: 'sess_ag_stream',
      kind: 'foreground',
      command: 'cargo test -p antigravity-kernel --release',
      pid: 24108,
    },
    {
      id: 'task_ag_bg_1',
      project_hash: 'proj_antigravity',
      session_id: 'sess_ag_kvcache',
      kind: 'background',
      command: 'npm run dev -- --port 4173',
      pid: 24512,
    },
    {
      id: 'task_admin_bg_1',
      project_hash: 'proj_admin',
      session_id: 'sess_admin_audit',
      kind: 'background',
      command: 'python scripts/watch_metrics.py',
      pid: 19840,
    },
  ];
  const sidebarHidden = new Set<string>(['proj_fetch']);
  const sidebarPinned: Array<{
    hash: string;
    name: string;
    working_dir: string;
    session_count: number;
    created_at: number;
    last_updated: number;
  }> = [];
  const sidebarPinnedProjects: Record<string, number> = {};
  const sidebarPinnedSessions: Record<string, number> = {};
  const sidebarLockedProjects: Record<string, number> = {};
  const sidebarLockedSessions: Record<string, number> = {};
  const mockLiveTaskLogs = new Map<string, { extra: number; lastTickAt: number }>();
  /** 模拟 PTY 后台任务的输入归属（agent / user），供任务日志面板的「Agent 接管中」气泡演示。 */
  const mockPtyTaskInputOwners = new Map<string, 'agent' | 'user'>();
  const mockPtyTaskInputEcho: string[] = [];
  const nextMockPinTs = (map: Record<string, number>) => {
    const vals = Object.values(map);
    const maxTs = vals.length > 0 ? Math.max(...vals) : 0;
    return Math.max(Date.now(), maxTs + 1);
  };
  const mockShowcaseNow = mockNow();
  const complexRefactorTurn1Msgs: MockMsg[] = [
    {
      id: 'kd_u1',
      role: 'user',
      content:
        '请帮我全面重构工作过程展示系统：引入「关键细节」与「完整过程」双模式开关，保证不破坏断线回放、搜索定位与跨端全局广播，并在改完后运行完整验证。',
      created_at: mockShowcaseNow - 420000,
    },
    {
      id: 'kd_t1_r1',
      role: 'assistant',
      reasoning:
        '先排查当前消息渲染管线与状态同步链路，重点确认 `CanvasRecord[]` 分片结构、Search 定位引用 (`matchRefs`) 以及 `desktop-settings.json` 跨端广播事件格式。',
      content: '',
      created_at: mockShowcaseNow - 418000,
      tool_calls: [
        {
          id: 'kd_c1',
          name: 'read',
          arguments: JSON.stringify({ path: 'webui/src/components/Chat.tsx', offset: 14700, limit: 180 }),
          status: 'done',
          started_at: mockShowcaseNow - 418000,
          finished_at: mockShowcaseNow - 417860,
          duration_ms: 140,
          output: 'Loaded lines 14700..14880 of webui/src/components/Chat.tsx (6.4 KB).',
        },
        {
          id: 'kd_c2',
          name: 'grep',
          arguments: JSON.stringify({ pattern: 'desktop_settings|GlobalWireEvent', path: 'crates/jeikcode-daemon/src' }),
          status: 'done',
          started_at: mockShowcaseNow - 417800,
          finished_at: mockShowcaseNow - 417710,
          duration_ms: 90,
          output: 'crates/jeikcode-daemon/src/api_config.rs:1873: pub struct DesktopSettingsPayload\ncrates/jeikcode-daemon/src/lib.rs:5314: DesktopSettingsChanged { settings }',
        },
        {
          id: 'kd_c3',
          name: 'glob',
          arguments: JSON.stringify({ pattern: 'webui/src/locales/*.ts', path: 'webui/src' }),
          status: 'done',
          started_at: mockShowcaseNow - 417680,
          finished_at: mockShowcaseNow - 417620,
          duration_ms: 60,
          output: 'Matched 8 locale files: ar.ts, de.ts, es.ts, fr.ts, ja.ts, ko.ts, ru.ts, zh-TW.ts',
        },
        {
          id: 'kd_c4',
          name: 'code_explore',
          arguments: JSON.stringify({ query: 'turn timer, lastInTurnSet, and AssistantMessageView footer actions', path: 'webui/src' }),
          status: 'done',
          started_at: mockShowcaseNow - 417600,
          finished_at: mockShowcaseNow - 417050,
          duration_ms: 550,
          output: 'Mapped collectTurnAssistantEnds in webui/src/lib/turnTimer.ts and footer hooks in AssistantMessageView.tsx.',
        },
      ],
    },
    {
      id: 'kd_t1_r2',
      role: 'assistant',
      reasoning:
        '参考同类产品对过程组与整轮折叠的分层约束：确保普通正常结束的回合默折叠过程细节、保留实时动态与关键统计，而出错或等待交互时保持自动展开。同时并发派出子代理核对多语言字典和 CSS 浅深色主题一致性。',
      content: '',
      created_at: mockShowcaseNow - 416800,
      tool_calls: [
        {
          id: 'kd_c5',
          name: 'web_search',
          arguments: JSON.stringify({ query: 'progressive disclosure chat reasoning tool call grouping UX', max_results: 4 }),
          status: 'done',
          started_at: mockShowcaseNow - 416800,
          finished_at: mockShowcaseNow - 416450,
          duration_ms: 350,
          output: 'Top 4 design patterns collected: grouped step summary, live single-line detail shimmer, error auto-unfold, bounded inner scrollport.',
        },
        {
          id: 'kd_c6',
          name: 'web_fetch',
          arguments: JSON.stringify({ url: 'https://example.com/guidelines/accessible-disclosure-patterns' }),
          status: 'done',
          started_at: mockShowcaseNow - 416400,
          finished_at: mockShowcaseNow - 416120,
          duration_ms: 280,
          output: 'Verified aria-expanded toggle contracts and focus-preserving collapse transitions.',
        },
        {
          id: 'kd_c7',
          name: 'task',
          arguments: JSON.stringify({
            tasks: [
              { description: '校验 11 种语言翻译键一致性', subagent_type: 'explore', prompt: '核对 zh/en/vi/zh-TW/ja/ko/ru/fr/es/de/ar 是否存在缺失或混写。' },
              { description: '核对浅色与深色主题样式', subagent_type: 'explore', prompt: '检查 .process-group-toggle 与 .process-group-body 的对比度与限高滚动。' },
              { description: '补充过程投影单测矩阵', subagent_type: 'worker', prompt: '在 processDisplay.test.ts 覆盖多轮合并、错误豁免、搜索自动展开。' },
            ],
          }),
          status: 'done',
          started_at: mockShowcaseNow - 416000,
          finished_at: mockShowcaseNow - 412900,
          duration_ms: 3100,
          output: 'All 3 parallel subtasks finished: 11 locales aligned, light/dark CSS tokens verified, unit test matrix green.',
        },
      ],
    },
    {
      id: 'kd_t1_r3',
      role: 'assistant',
      reasoning:
        '开始落盘纯前端 Turn 投影器 `processDisplay.ts`、`TurnProcessCard.tsx` 组件以及 `desktop-settings` 的轻量全局字段同步，并紧接着运行类型检查与测试套件。',
      content: '',
      created_at: mockShowcaseNow - 412500,
      tool_calls: [
        {
          id: 'kd_c8',
          name: 'write',
          arguments: JSON.stringify({
            path: 'webui/src/lib/processDisplay.ts',
            content: 'export function projectTimelineForKeyDetails(visibleMessages, opts) {\n  // Pure frontend projection preserving CanvasRecord identity and search indices\n  return buildSegments(visibleMessages, opts);\n}\n',
          }),
          status: 'done',
          started_at: mockShowcaseNow - 412400,
          finished_at: mockShowcaseNow - 412150,
          duration_ms: 250,
          output: 'Wrote 286 lines to webui/src/lib/processDisplay.ts.',
        },
        {
          id: 'kd_c9',
          name: 'edit',
          arguments: JSON.stringify({
            path: 'webui/src/components/Chat.tsx',
            old_string: 'return visibleMessages.map(({ msg, origIdx }, idx) => {\n  return <AssistantMessageView msg={msg} />;',
            new_string: 'if (projectedTimeline) {\n  return projectedTimeline.map((item) => item.kind === "assistant_turn"\n    ? <TurnKeyDetailsView segment={item} />\n    : renderRow(item));\n}',
          }),
          status: 'done',
          started_at: mockShowcaseNow - 412000,
          finished_at: mockShowcaseNow - 411700,
          duration_ms: 300,
          output: 'Updated webui/src/components/Chat.tsx (1 replacement).',
        },
        {
          id: 'kd_c10',
          name: 'edit',
          arguments: JSON.stringify({
            path: 'crates/jeikcode-daemon/src/api_config.rs',
            old_string: 'pub agent_global_mode: String,\n}',
            new_string: 'pub agent_global_mode: String,\n    #[serde(default = "default_process_display_mode")]\n    pub process_display_mode: String,\n}',
          }),
          status: 'done',
          started_at: mockShowcaseNow - 411600,
          finished_at: mockShowcaseNow - 411380,
          duration_ms: 220,
          output: 'Updated crates/jeikcode-daemon/src/api_config.rs (1 replacement).',
        },
        {
          id: 'kd_c11',
          name: 'run_command',
          arguments: JSON.stringify({
            summary: '执行 TypeScript 校验、单元测试与前端生产构建',
            command: 'cd webui && node --test src/lib/processDisplay.test.ts src/i18n.test.mjs && npm run build',
          }),
          status: 'done',
          started_at: mockShowcaseNow - 411200,
          finished_at: mockShowcaseNow - 404600,
          duration_ms: 6600,
          output: '✔ 24 tests passed (0 failed)\n✓ tsc --noEmit passed\n✓ vite build completed in 2.41s',
        },
        {
          id: 'kd_c12',
          name: 'todo_write',
          arguments: JSON.stringify({
            plan: [
              { content: '梳理 CanvasRecord 纯前端折叠与搜索定位边界', status: 'completed' },
              { content: '接入 desktop-settings 全局持久化和跨实例事件广播', status: 'completed' },
              { content: '实现关键细节胶囊摘要、限高展开与异常豁免逻辑', status: 'completed' },
              { content: '补齐 11 种语言词典并通过构建与单测验证', status: 'completed' },
            ],
          }),
          status: 'done',
          started_at: mockShowcaseNow - 404400,
          finished_at: mockShowcaseNow - 404350,
          duration_ms: 50,
          output: 'Todo list updated (4/4 completed).',
        },
      ],
    },
    {
      id: 'kd_t1_r4',
      role: 'assistant',
      reasoning: '确认所有检查均已通过且构建产物无报错，整理最终结果给用户。',
      content:
        '已完成**「关键细节 / 完整过程」双模式展示**与全局同步改造。\n\n### 核心改动说明\n1. **零协议侵入的纯前端视图投影**：[processDisplay.ts](file:///E:/code/jeikcode/webui/src/lib/processDisplay.ts) 与 [TurnProcessCard.tsx](file:///E:/code/jeikcode/webui/src/components/chat/TurnProcessCard.tsx) 直接基于现有画布消息聚合，不修改任何服务端流式消息或历史数据结构。\n2. **智能收纳与异常直出**：正常完成的回合将思考过程与工具组折叠为紧凑摘要栏（含类目汇总与 `+N -M` 变更统计）；遇到报错、中断、待审批或 Ctrl+F 搜索命中时自动保持展开。\n3. **全局设置与异地广播**：在系统设置的 `desktop-settings` 中增加 `process_display_mode`，一处保存即可跨桌面端与异地浏览器即时热切换。\n\n> 💡 你可以点击上方折叠栏展开查看刚才 4 轮共 12 个步骤、思考与 Diff；或者打开右上角齿轮 **系统设置 → 过程展示** 切换回「完整过程」实时对比。',
      created_at: mockShowcaseNow - 403500,
      elapsed_ms: 14500,
    },
    {
      id: 'kd_u2',
      role: 'user',
      content: '顺便把中间有阶段进度回复、以及冷启动首帧防闪烁也做一次交叉验证，给我最终可合并报告。',
      created_at: mockShowcaseNow - 180000,
    },
    {
      id: 'kd_t2_r1',
      role: 'assistant',
      reasoning: '检查当一轮内部存在模型阶段文字输出时，前后两个过程组是否会在 Turn 级别正确收敛并在展开时按因果顺序恢复原位。',
      content: '',
      created_at: mockShowcaseNow - 178500,
      tool_calls: [
        {
          id: 'kd_c21',
          name: 'read',
          arguments: JSON.stringify({ path: 'crates/jeikcode-daemon/src/lib.rs', offset: 11975, limit: 90 }),
          status: 'done',
          started_at: mockShowcaseNow - 178500,
          finished_at: mockShowcaseNow - 178380,
          duration_ms: 120,
          output: 'Confirmed BootstrapResponse now includes desktop_settings for zero-flicker cold start.',
        },
        {
          id: 'kd_c22',
          name: 'grep',
          arguments: JSON.stringify({ pattern: 'desktop_settings_changed|invalidateBootstrapCache', path: 'webui/src' }),
          status: 'done',
          started_at: mockShowcaseNow - 178300,
          finished_at: mockShowcaseNow - 178220,
          duration_ms: 80,
          output: 'Verified global event propagation in app.tsx, settings.tsx, and SystemSettingsDialog.tsx.',
        },
      ],
    },
    {
      id: 'kd_t2_r2',
      role: 'assistant',
      content: '第一阶段核查已完成：冷启动 `/api/bootstrap` 与跨端广播链路均对齐，接下来执行多线程并发写入及构建验证。',
      created_at: mockShowcaseNow - 176500,
      tool_calls: [
        {
          id: 'kd_c23',
          name: 'edit',
          arguments: JSON.stringify({
            path: 'webui/src/app.tsx',
            old_string: 'if (event.type === "mode_global") {',
            new_string: 'if (event.type === "desktop_settings") {\n  invalidateBootstrapCache();\n  return;\n}\nif (event.type === "mode_global") {',
          }),
          status: 'done',
          started_at: mockShowcaseNow - 176000,
          finished_at: mockShowcaseNow - 175800,
          duration_ms: 200,
          output: 'Added bootstrap cache invalidation on desktop_settings broadcast.',
        },
        {
          id: 'kd_c24',
          name: 'run_command',
          arguments: JSON.stringify({
            summary: '运行 Rust 与 WebUI 交叉回归检查',
            command: 'cargo test -p jeikcode-daemon desktop_settings && npm run build',
          }),
          status: 'done',
          started_at: mockShowcaseNow - 175600,
          finished_at: mockShowcaseNow - 170200,
          duration_ms: 5400,
          output: 'test tests::desktop_settings_process_display_mode_round_trip ... ok\n5 passed, 0 failed.',
        },
      ],
    },
    {
      id: 'kd_t2_r3',
      role: 'assistant',
      reasoning: '整理最终验收指标与各场景对比。',
      content:
        '交叉验证全部通过！\n\n| 验证项 | 关键细节模式表现 | 完整过程模式表现 |\n|---|---|---|\n| 纯工具多轮聚合 | 顶部折叠为 1 条核心过程摘要，附带 `+N -M` 与步骤数 | 全量思考块与各轮工具逐行平铺 |\n| 含阶段汇报的长轮次 | 外层自动收起全部过程组，点击顶栏按因果顺序逐段展开 | 过程行与阶段汇报穿插平铺 |\n| 冷启动与异地刷新 | `/api/bootstrap` 首帧即直出设置，零闪跳切换 | 首帧直出平铺全量视角 |\n\n<details>\n<summary>展开查看跨端基准对比明细（Markdown 内嵌折叠块）</summary>\n\n- 首帧完整度：冷启动直读 `/api/bootstrap`，无需二次拉取设置。\n- 搜索定位：命中折叠块内部文字或工具参数时，自动展开对应分组并滚动锚点。\n- Diff 聚合：多轮连续写入统一合并 `+31 -7` 并按最终态刷新颜色。\n\n</details>\n\n> 💬 **提示**：下方接着演示「上下文压缩分割线、模型热切换徽章、后台任务托管、多工具并发 + 五色系统中断卡」的完整长程链路。',
      created_at: mockShowcaseNow - 168000,
      elapsed_ms: 10500,
    },
    {
      id: 'kd_diag_compact_1',
      role: 'assistant',
      internal_origin: 'turn_diagnostic',
      content: '已自动预压缩早期历史 · 保留最近 14 条关键轨迹 · ~48.6K → ~11.2K tokens',
      created_at: mockShowcaseNow - 150000,
      notice: {
        event_id: 'evt_compact_1',
        part_id: 'evt_compact_1:1:notice',
        notice_kind: 'compaction',
        severity: 'info',
        status: 'settled',
      },
    },
    {
      id: 'kd_u3',
      role: 'user',
      content: '现在触发一轮长程并发任务：同时启动 20s 转后台压测、常驻本地预览服务，并顺便拉起一组并发巡检与异常测试，让我完整观察中断卡、折叠块、报错自展与工具链交互效果。',
      created_at: mockShowcaseNow - 140000,
    },
    {
      id: 'kd_diag_retry_1',
      role: 'assistant',
      internal_origin: 'turn_diagnostic',
      content: '上游模型节点短暂波动（HTTP 502），已自动退避 1.2s 并切换备用链路继续输出。',
      created_at: mockShowcaseNow - 139000,
      notice: {
        event_id: 'evt_retry_1',
        part_id: 'evt_retry_1:1:notice',
        notice_kind: 'retry',
        severity: 'warning',
        status: 'settled',
      },
    },
    {
      id: 'kd_t3_r1',
      role: 'assistant',
      switch_to: 'claude-sonnet-4.5',
      switch_effort: 'high',
      reasoning:
        '切换至长程推演模型后，并行编排本轮工作：1）读取中断状态机核心代码；2）通过 MCP 检查页面基准；3）同时拉起前台长时 cargo bench（触发 20s 自动转后台托管）以及常驻 vite mock daemon。',
      content:
        '已发起并发执行队列：长时压测 `job_cargo_bench_01` 已在跑满 20s 后自动转入前台托管，常驻调试服务 `svc_mock_api_02` 已在后台就绪监听。现在进入挂起等待周期进度巡检与完成中断通知。',
      created_at: mockShowcaseNow - 135000,
      tool_calls: [
        {
          id: 'kd_c31',
          name: 'read',
          arguments: JSON.stringify({ path: 'crates/jeikcode-coding/src/interrupt_queue.rs', offset: 1, limit: 160 }),
          status: 'done',
          started_at: mockShowcaseNow - 135000,
          finished_at: mockShowcaseNow - 134850,
          duration_ms: 150,
          output: 'Loaded InterruptQueue state machine (Idle -> WaitingInterrupt -> Resumed), 160 lines.',
        },
        {
          id: 'kd_c32',
          name: 'mcp__chrome-devtools__evaluate_script',
          arguments: JSON.stringify({ expression: 'window.performance.getEntriesByType("paint")' }),
          status: 'done',
          started_at: mockShowcaseNow - 134800,
          finished_at: mockShowcaseNow - 134480,
          duration_ms: 320,
          output: 'first-paint: 142ms, first-contentful-paint: 168ms',
        },
        {
          id: 'kd_c33',
          name: 'run_command',
          arguments: JSON.stringify({
            summary: '运行完整 Rust 内核并发压测套件（20s 转后台托管）',
            command: 'cargo test -p jeikcode-coding --test concurrency_stress -- --nocapture',
          }),
          status: 'promoted',
          task_id: 'job_cargo_bench_01',
          background_kind: 'promoted_foreground',
          started_at: mockShowcaseNow - 134400,
          finished_at: mockShowcaseNow - 114400,
          duration_ms: 20000,
          output: 'Foreground command promoted to managed background task job_cargo_bench_01 (PID 41820).',
        },
        {
          id: 'kd_c34',
          name: 'run_command',
          arguments: JSON.stringify({
            summary: '启动常驻本地遥测聚合服务（:4173）',
            command: 'node scripts/telemetry_watch.mjs --port 4173',
            background: true,
          }),
          status: 'detached',
          task_id: 'svc_mock_api_02',
          background_kind: 'detached_service',
          started_at: mockShowcaseNow - 134300,
          finished_at: mockShowcaseNow - 131200,
          duration_ms: 3100,
          output: 'Detached service svc_mock_api_02 started (PID 41956, listening on 127.0.0.1:4173).',
        },
        {
          id: 'kd_c34b',
          name: 'task_ctl',
          arguments: JSON.stringify({
            action: 'list',
          }),
          status: 'done',
          started_at: mockShowcaseNow - 114200,
          finished_at: mockShowcaseNow - 114195,
          duration_ms: 5,
          output: 'Active background tasks (2):\n- task_id=job_cargo_bench_01 kind=promoted_foreground ...\n- task_id=svc_mock_api_02 kind=detached_service ...',
        },
      ],
    },
    {
      id: 'kd_se_pulse_fg_1',
      role: 'user',
      content: '<system-event type="progress_pulse" task_id="job_cargo_bench_01">后台托管任务运行巡检</system-event>',
      created_at: mockShowcaseNow - 118000,
      system_event: {
        kind: 'progress_pulse',
        tasks: [
          {
            task_id: 'job_cargo_bench_01',
            kind: 'promoted_foreground',
            command: 'cargo test -p jeikcode-coding --test concurrency_stress -- --nocapture',
            duration_secs: 25,
            log_path: 'F:/temp/jeikcode-job_cargo_bench_01.log',
            progress_summary: '已完成 10/24 组并发仲裁案例，正在进入高并发竞争压测阶段。',
          },
        ],
      },
    },
    {
      id: 'kd_se_pulse_fg',
      role: 'user',
      content: '<system-event type="progress_pulse" task_id="job_cargo_bench_01">后台托管任务运行巡检</system-event>',
      created_at: mockShowcaseNow - 102000,
      system_event: {
        kind: 'progress_pulse',
        tasks: [
          {
            task_id: 'job_cargo_bench_01',
            kind: 'promoted_foreground',
            command: 'cargo test -p jeikcode-coding --test concurrency_stress -- --nocapture',
            duration_secs: 45,
            log_path: 'F:/temp/jeikcode-job_cargo_bench_01.log',
            progress_summary: '已完成 18/24 组并发仲裁案例，当前吞吐稳定、无死锁或锁超时告警。',
          },
        ],
      },
    },
    {
      id: 'kd_se_pulse_svc',
      role: 'user',
      content: '<system-event type="progress_pulse" task_id="svc_mock_api_02">常驻服务运行巡检</system-event>',
      created_at: mockShowcaseNow - 98000,
      system_event: {
        kind: 'progress_pulse',
        tasks: [
          {
            task_id: 'svc_mock_api_02',
            kind: 'detached_service',
            command: 'node scripts/telemetry_watch.mjs --port 4173',
            duration_secs: 48,
            log_path: 'F:/temp/jeikcode-svc_mock_api_02.log',
            progress_summary: '服务监听 127.0.0.1:4173 正常，已采集 1,240 条事件帧（P99 延迟 3.4ms）。',
          },
        ],
      },
    },
    {
      id: 'kd_t3_r2',
      role: 'assistant',
      reasoning:
        '收到定时巡检卡片，后台任务推进正常；利用挂起窗口先并行读取日志指标并对并发配置文件做一次小幅修改，顺便演示工具报错自动豁免展开的行为。',
      created_at: mockShowcaseNow - 94000,
      tool_calls: [
        {
          id: 'kd_c35',
          name: 'grep',
          arguments: JSON.stringify({ pattern: '(unclosed[regex', path: 'crates/jeikcode-coding/src' }),
          status: 'error',
          started_at: mockShowcaseNow - 94000,
          finished_at: mockShowcaseNow - 93940,
          duration_ms: 60,
          output: 'regex parse error: unclosed character class `[regex`',
        },
        {
          id: 'kd_c36',
          name: 'edit',
          arguments: JSON.stringify({
            path: 'crates/jeikcode-coding/src/scheduler_budget.rs',
            old_string: 'const MAX_BG_TASKS_PER_TURN: usize = 8;',
            new_string: 'const MAX_BG_TASKS_PER_TURN: usize = 12;',
          }),
          status: 'done',
          started_at: mockShowcaseNow - 93800,
          finished_at: mockShowcaseNow - 93620,
          duration_ms: 180,
          output: 'Updated scheduler_budget.rs (+1 -1).',
        },
      ],
    },
    {
      id: 'kd_t3_r2_say',
      role: 'assistant',
      content:
        '收到进度巡检：压测已跑完 18/24 组案例，常驻服务 P99 仅 3.4ms。顺手补充修改了熔断阈值配置；其中 `grep` 在排查旧遗留符号时触发了一次语法异常（见上方展开细节）。',
      created_at: mockShowcaseNow - 91000,
    },
    {
      id: 'kd_se_pulse_batch',
      role: 'user',
      content:
        '<system-event type="progress_pulse" priority="normal">[System Notice: Background Task Progress Check] job_cargo_bench_01 & svc_mock_api_02</system-event>',
      created_at: mockShowcaseNow - 82000,
      system_event: {
        kind: 'progress_pulse',
        tasks: [
          {
            task_id: 'job_cargo_bench_01',
            kind: 'promoted_foreground',
            command: 'cargo test -p jeikcode-coding --test concurrency_stress -- --nocapture',
            duration_secs: 72,
            log_path: 'F:/temp/jeikcode-job_cargo_bench_01.log',
            progress_summary: '已完成 22/24 组并发仲裁案例，CPU 平稳推进。',
          },
          {
            task_id: 'svc_mock_api_02',
            kind: 'detached_service',
            command: 'node scripts/telemetry_watch.mjs --port 4173',
            duration_secs: 76,
            log_path: 'F:/temp/jeikcode-svc_mock_api_02.log',
            progress_summary: '持续监听 127.0.0.1:4173，无异常断开。',
          },
        ],
      },
    },
    {
      id: 'kd_t3_r2b',
      role: 'assistant',
      reasoning: '收到同批打包下发的双任务进度巡检与思考过程示例；精简确认后继续挂起等待任务退出。',
      content: '已收到并发任务 `job_cargo_bench_01` 与 `svc_mock_api_02` 同批下发的进度巡检，均运行正常，继续挂起等待完成中断。',
      created_at: mockShowcaseNow - 78000,
    },
    {
      id: 'kd_se_completed',
      role: 'user',
      content: '<system-event type="task_completed" task_id="job_cargo_bench_01">后台任务已完成</system-event>',
      created_at: mockShowcaseNow - 62000,
      system_event: {
        kind: 'task_completed',
        tasks: [
          {
            task_id: 'job_cargo_bench_01',
            kind: 'promoted_foreground',
            command: 'cargo test -p jeikcode-coding --test concurrency_stress -- --nocapture',
            exit_code: 0,
            duration_secs: 84,
            log_path: 'F:/temp/jeikcode-job_cargo_bench_01.log',
            progress_summary: 'test result: ok. 24 passed; 0 failed; 0 ignored; 耗时 84.12s',
          },
        ],
      },
    },
    {
      id: 'kd_se_terminated',
      role: 'user',
      content: '<system-event type="user_terminated" task_id="svc_mock_api_02">任务已被手动终止</system-event>',
      created_at: mockShowcaseNow - 56000,
      system_event: {
        kind: 'user_terminated',
        tasks: [
          {
            task_id: 'svc_mock_api_02',
            kind: 'detached_service',
            command: 'node scripts/telemetry_watch.mjs --port 4173',
            duration_secs: 78,
            log_path: 'F:/temp/jeikcode-svc_mock_api_02.log',
          },
        ],
      },
    },
    {
      id: 'kd_t3_r3',
      role: 'assistant',
      reasoning:
        '收到 `job_cargo_bench_01` 完成中断与 `svc_mock_api_02` 用户手动终止信号，整理压测核心吞吐指标并附带关键代码片段归档。',
      content:
        '已接收绿色完成中断与用户手动终止信号。\n\n```rust\n// crates/jeikcode-coding/src/interrupt_queue.rs\npub enum InterruptWakeReason {\n    TaskCompleted { task_id: String, exit_code: i32 },\n    UserTerminated { task_id: String },\n    ProgressPulse { active_count: usize },\n}\n```\n\n> [!NOTE]\n> 直接点击中断卡里的单行命令条即可在右侧 **「预览」** 面板查看完整日志流与执行详情，行末复制图标可快速复制命令；所有折叠行整行任意位置都可点击展开/收起。',
      created_at: mockShowcaseNow - 50000,
      elapsed_ms: 42800,
    },
    {
      id: 'kd_u4',
      role: 'user',
      content: '再演示一组异常失败（task_failed）与守护进程重启恢复（daemon_restarted）的中断卡，并附带最终任务核对清单。',
      created_at: mockShowcaseNow - 40000,
    },
    {
      id: 'kd_t4_r1',
      role: 'assistant',
      reasoning: '触发一次会故意超阈值退出的集成测试并模拟守护重启恢复事件，确保红色报错中断卡与洋红恢复卡渲染清晰。',
      content: '已触发端到端压力断言脚本 `job_e2e_fail_03`，正在等待执行反馈。',
      created_at: mockShowcaseNow - 36000,
      tool_calls: [
        {
          id: 'kd_c41',
          name: 'task',
          arguments: JSON.stringify({
            tasks: [
              { description: '校验中断队列幂等去重逻辑', subagent_type: 'explore', prompt: '确认相同 task_id 的完成帧不会重复入队。' },
              { description: '核对五色系统事件卡暗亮对比度', subagent_type: 'worker', prompt: '检查 green/rose/amber/sky/purple/fuchsia 视觉呈现。' },
            ],
          }),
          status: 'done',
          started_at: mockShowcaseNow - 36000,
          finished_at: mockShowcaseNow - 34200,
          duration_ms: 1800,
          output: 'Subagent verification complete: dedup key validated across all 5 card tones.',
        },
        {
          id: 'kd_c42',
          name: 'run_command',
          arguments: JSON.stringify({
            summary: '执行异常断言集成验证',
            command: 'cargo test -p jeikcode-daemon --test e2e_interrupt_fail',
          }),
          status: 'promoted',
          task_id: 'job_e2e_fail_03',
          background_kind: 'promoted_foreground',
          started_at: mockShowcaseNow - 34000,
          finished_at: mockShowcaseNow - 24000,
          duration_ms: 10000,
          output: 'Promoted to job_e2e_fail_03.',
        },
      ],
    },
    {
      id: 'kd_se_failed',
      role: 'user',
      content: '<system-event type="task_failed" task_id="job_e2e_fail_03">后台任务执行失败</system-event>',
      created_at: mockShowcaseNow - 18000,
      system_event: {
        kind: 'task_failed',
        tasks: [
          {
            task_id: 'job_e2e_fail_03',
            kind: 'promoted_foreground',
            command: 'cargo test -p jeikcode-daemon --test e2e_interrupt_fail',
            exit_code: 101,
            duration_secs: 65,
            log_path: 'F:/temp/jeikcode-job_e2e_fail_03.log',
            error_snippet:
              "thread 'interrupt_timeout_guard' panicked at crates/jeikcode-daemon/tests/e2e_interrupt_fail.rs:84:9:\nassertion `left == right` failed: expected settle grace window <= 3000ms, got 4120ms",
          },
        ],
      },
    },
    {
      id: 'kd_se_restart',
      role: 'user',
      content: '<system-event type="daemon_restarted">守护进程已重启并恢复状态台账</system-event>',
      created_at: mockShowcaseNow - 14000,
      system_event: {
        kind: 'daemon_restarted',
        tasks: [
          {
            task_id: 'job_restart_orphan_04',
            kind: 'promoted_foreground',
            command: 'cargo test -p jeikcode-kernel --test journal_recovery_stress',
            duration_secs: 65,
            log_path: 'F:/temp/jeikcode-job_restart_orphan_04.log',
            progress_summary: '已从持久态恢复中断摘要与日志路径，未接管孤儿进程。',
          },
        ],
      },
    },
    {
      id: 'kd_t4_r2',
      role: 'assistant',
      reasoning: '失败断言与重启恢复卡均已准确回传；整理阈值差异并准备继续覆盖超时预警、硬超时与外部终止中断卡。',
      content:
        '已捕获失败断言（退出码 `101`）与守护进程重启恢复通知，相关 `settle grace` 阈值已在 [e2e_interrupt_fail.rs](file:///E:/code/jeikcode/crates/jeikcode-daemon/tests/e2e_interrupt_fail.rs#L84) 对齐说明；点击上方命令条即可在右侧预览详细堆栈与恢复日志。',
      created_at: mockShowcaseNow - 12000,
      elapsed_ms: 19500,
    },
    {
      id: 'kd_u5',
      role: 'user',
      content: '把即将超时（hard_timeout_warning）、硬超时失败（hard_timeout）和外部终止（external_killed）这几类中断卡也一起演示出来，并附上全部组件核对清单。',
      created_at: mockShowcaseNow - 10000,
    },
    {
      id: 'kd_t5_r1',
      role: 'assistant',
      reasoning: '启动全量串行回归与外部网关模拟进程，触发即将超时预警、硬超时强杀与外部 SIGKILL 信号测试链路。',
      content: '已拉起全量串行测试与辅助网关，正在演示剩余超时与外部信号中断场景。',
      created_at: mockShowcaseNow - 9000,
      tool_calls: [
        {
          id: 'kd_c51',
          name: 'run_command',
          arguments: JSON.stringify({
            summary: '运行全量串行耗时压测（触发超时预警与硬超时）',
            command: 'cargo test --workspace --all-targets -- --test-threads=1',
          }),
          status: 'promoted',
          task_id: 'job_timeout_long_05',
          background_kind: 'promoted_foreground',
          started_at: mockShowcaseNow - 9000,
          finished_at: mockShowcaseNow - 8000,
          duration_ms: 1000,
          output: 'Promoted to job_timeout_long_05.',
        },
        {
          id: 'kd_c52',
          name: 'run_command',
          arguments: JSON.stringify({
            summary: '启动常驻测试网关监听端口 18080',
            command: 'python scripts/mock_gateway.py --listen 0.0.0.0:18080 --workers 4',
            background: true,
          }),
          status: 'detached',
          task_id: 'svc_external_sigkill_06',
          background_kind: 'detached_service',
          started_at: mockShowcaseNow - 8200,
          finished_at: mockShowcaseNow - 7200,
          duration_ms: 1000,
          output: 'Detached service svc_external_sigkill_06 started (PID 52104, listening on 0.0.0.0:18080).',
        },
      ],
    },
    {
      id: 'kd_se_timeout_warn',
      role: 'user',
      content: '<system-event type="hard_timeout_warning" task_id="job_timeout_long_05">前台托管任务即将达到硬超时上限</system-event>',
      created_at: mockShowcaseNow - 6000,
      system_event: {
        kind: 'hard_timeout_warning',
        tasks: [
          {
            task_id: 'job_timeout_long_05',
            kind: 'promoted_foreground',
            command: 'cargo test --workspace --all-targets -- --test-threads=1',
            duration_secs: 3300,
            log_path: 'F:/temp/jeikcode-job_timeout_long_05.log',
          },
        ],
      },
    },
    {
      id: 'kd_se_hard_timeout',
      role: 'user',
      content: '<system-event type="hard_timeout" task_id="job_timeout_long_05">任务已达到 60m 硬超时上限并退出</system-event>',
      created_at: mockShowcaseNow - 4500,
      system_event: {
        kind: 'hard_timeout',
        tasks: [
          {
            task_id: 'job_timeout_long_05',
            kind: 'promoted_foreground',
            command: 'cargo test --workspace --all-targets -- --test-threads=1',
            exit_code: 124,
            duration_secs: 3600,
            log_path: 'F:/temp/jeikcode-job_timeout_long_05.log',
          },
        ],
      },
    },
    {
      id: 'kd_se_external_killed',
      role: 'user',
      content: '<system-event type="external_killed" task_id="svc_external_sigkill_06">进程被外部信号终止</system-event>',
      created_at: mockShowcaseNow - 3000,
      system_event: {
        kind: 'external_killed',
        tasks: [
          {
            task_id: 'svc_external_sigkill_06',
            kind: 'detached_service',
            command: 'python scripts/mock_gateway.py --listen 0.0.0.0:18080 --workers 4',
            duration_secs: 192,
            log_path: 'F:/temp/jeikcode-svc_external_sigkill_06.log',
          },
        ],
      },
    },
    {
      id: 'kd_t5_r2',
      role: 'assistant',
      switch_to: 'claude-sonnet-4.5',
      switch_effort: 'max',
      reasoning: '8 类中断事件与前后台双色标记已全部演示完毕，补充最终核对清单供验收。',
      content:
        '### 全组件覆盖清单\n- **极简无边框折叠层**：思考过程、过程组汇总、工具执行行均支持**整行点击**展开，与 `15px` 无衬线正文形成清晰的字号、字体与色调对比；所有中断卡与连续同任务巡检脉冲均按正文边界收拢进折叠卡，仅系统通知、压缩线与模型切换线外置独立显示。\n- **全部 8 类单行纯图标事件卡**：`task_completed`（已完成·绿）、`progress_pulse`（进度巡检·天蓝底，连续同任务自动合并并累计次数）、`user_terminated` 与 `external_killed`（手动/外部终止·淡灰）、`hard_timeout_warning` 与 `daemon_restarted`（即将超时/重启未完成·琥珀）、`task_failed` 与 `hard_timeout`（失败·玫红，仅失败态展示数字退出码）。\n- **模型与思考强度热切换徽章**：同时展示目标模型名与思考强度（如 `claude-sonnet-4.5 · High` / `Max`）。\n- **单行精简命令条**：隐藏内部 ID 与内联摘要，点击任意卡片命令条即在右侧「预览」面板打开/复用对应完整日志标签。\n- **系统分割与通知**：含历史预压缩分割线、重试提示与模型/思考强度切换徽章。',
      created_at: mockShowcaseNow - 1500,
      elapsed_ms: 21400,
      tool_calls: [
        {
          id: 'kd_c43',
          name: 'todo_write',
          arguments: JSON.stringify({
            plan: [
              { content: '切换极简无边框折叠样式并保留整行热区', status: 'completed' },
              { content: '隐藏中断卡内部 ID 与内联摘要，点击命令条右侧预览日志', status: 'completed' },
              { content: 'Mock 完整覆盖全部 8 类 SystemEventKind 中断卡片', status: 'completed' },
            ],
          }),
          status: 'done',
          started_at: mockShowcaseNow - 2000,
          finished_at: mockShowcaseNow - 1920,
          duration_ms: 80,
          output: 'Todo list updated (3/3 completed).',
        },
      ],
    },
  ];
  const showcaseTools: MockToolCall[] = [
    {
      id: 'mock_read',
      name: 'read',
      arguments: JSON.stringify({ path: 'webui/src/styles/app.css', offset: 20480, limit: 120 }),
      status: 'done',
      started_at: mockShowcaseNow - 15200,
      finished_at: mockShowcaseNow - 15080,
      duration_ms: 120,
      output: '20480: .tool-header {\n20481:   display: flex;\n20482:   align-items: center;\n20483:   gap: 4px 6px;\n20484:   padding: 3px 6px;\n20485: }\n20486: .tool-header:hover {\n20487:   background: var(--app-fold-bg-hover);\n20488: }\n... (120 lines, 3.1 KB)',
    },
    {
      id: 'mock_edit',
      name: 'edit',
      arguments: JSON.stringify({
        path: 'webui/src/lib/toolDisplay.ts',
        edits: [{
          old_string:
            'function compactToolDisplay(name: string) {\n  return name;\n}\n\nconst alias = name;\n\nreturn alias;',
          new_string:
            'function compactToolDisplay(name: string, args: string) {\n  const alias = frontendToolAlias(name);\n  const description = [{ text: alias, tone: \'name\' }];\n  const params = parseKeyParams(args);\n  return { description, params };\n}\n\nconst alias = name;\nconst description = [];\nconst params = [];\nconst first = params[0];\nconst rest = params.slice(1);\nreturn { alias, description, params, first, rest };',
        }],
      }),
      status: 'done',
      started_at: mockShowcaseNow - 14800,
      finished_at: mockShowcaseNow - 14300,
      duration_ms: 500,
      switch_ms: 180,
      output: [
        'Edited webui/src/lib/toolDisplay.ts (1 replacement).',
        'diff --git a/webui/src/lib/toolDisplay.ts b/webui/src/lib/toolDisplay.ts',
        '--- a/webui/src/lib/toolDisplay.ts',
        '+++ b/webui/src/lib/toolDisplay.ts',
        '@@ -1055,10 +1055,18 @@ export function compactToolDisplay(',
        ' export function compactToolDisplay(name: string) {',
        '-  return name;',
        '+  const alias = frontendToolAlias(name);',
        '+  const description = [{ text: alias, tone: \'name\' }];',
        '+  const params = parseKeyParams(args);',
        '+  return { description, params };',
        ' }',
        ' ',
        '-const alias = name;',
        '-return alias;',
        '+const alias = name;',
        '+const description = [];',
        '+const params = [];',
        '+const first = params[0];',
        '+const rest = params.slice(1);',
        '+return { alias, description, params, first, rest };',
      ].join('\n'),
    },
    {
      id: 'mock_write',
      name: 'write',
      arguments: JSON.stringify({
        path: 'webui/src/styles/tool-row-tokens.css',
        content: ':root {\n  --tool-row-height: 28px;\n  --tool-row-line: 20px;\n}\n.tool-row {\n  height: var(--tool-row-height);\n  line-height: var(--tool-row-line);\n}\n.tool-row__name {\n  font-size: 12px;\n}\n.tool-row__param {\n  font-size: 12px;\n}\n.tool-row__status {\n  margin-left: auto;\n}\n',
      }),
      status: 'done',
      started_at: mockShowcaseNow - 14100,
      finished_at: mockShowcaseNow - 13900,
      duration_ms: 200,
      output: [
        'Wrote 16 lines to webui/src/styles/tool-row-tokens.css.',
        'diff --git a/webui/src/styles/tool-row-tokens.css b/webui/src/styles/tool-row-tokens.css',
        'new file mode 100644',
        '--- /dev/null',
        '+++ b/webui/src/styles/tool-row-tokens.css',
        '@@ -0,0 +1,16 @@',
        '+:root {',
        '+  --tool-row-height: 28px;',
        '+  --tool-row-line: 20px;',
        '+}',
        '+.tool-row {',
        '+  height: var(--tool-row-height);',
        '+  line-height: var(--tool-row-line);',
        '+}',
        '+.tool-row__name {',
        '+  font-size: 12px;',
        '+}',
        '+.tool-row__param {',
        '+  font-size: 12px;',
        '+}',
        '+.tool-row__status {',
        '+  margin-left: auto;',
        '+}',
      ].join('\n'),
    },
    {
      id: 'mock_bash',
      name: 'run_command',
      arguments: JSON.stringify({
        summary: '校验工作区并运行前端测试',
        command: 'git status --short && npm run typecheck && npm test -- --test-name-pattern=toolDisplay',
        shell: 'default',
        background: false,
      }),
      status: 'done',
      started_at: mockShowcaseNow - 13700,
      finished_at: mockShowcaseNow - 4900,
      duration_ms: 8800,
      switch_ms: 240,
      output: ' M webui/src/components/chat/ToolViews.tsx\n M webui/src/lib/toolDisplay.ts\n M webui/src/styles/app.css\n\n> tsc --noEmit\n✔ passed\n\n> node --test --test-name-pattern=toolDisplay\n✔ 31 tests passed (0 failed)',
    },
    {
      id: 'mock_grep',
      name: 'grep',
      arguments: JSON.stringify({
        pattern: 'onOptimisticSession|onSessionId|onSessionId2|onSessionId3|onSessionId4',
        path: 'webui/src/components',
        include: '*.tsx',
        max_results: 200,
        context: 2,
        case_insensitive: true,
      }),
      status: 'done',
      started_at: mockShowcaseNow - 4700,
      finished_at: mockShowcaseNow - 4640,
      duration_ms: 60,
      output: 'webui/src/components/Chat.tsx:4218:  onOptimisticSession,\nwebui/src/components/Chat.tsx:10542:  sessionId={sessionId}\nwebui/src/components/chat/ChatSessionList.tsx:318:  onSessionId,\nwebui/src/components/chat/ChatSessionList.tsx:402:  onSessionId2,\nwebui/src/components/chat/ChatSessionList.tsx:511:  onSessionId3,\nwebui/src/components/chat/ChatSessionList.tsx:689:  onSessionId4\n\n(6 matches)',
    },
    {
      id: 'mock_glob',
      name: 'glob',
      arguments: JSON.stringify({ pattern: '**/*.{tsx,ts,css}', path: 'webui/src', limit: 300 }),
      status: 'done',
      started_at: mockShowcaseNow - 4600,
      finished_at: mockShowcaseNow - 4550,
      duration_ms: 50,
      output: 'webui/src/app.tsx\nwebui/src/api.ts\nwebui/src/i18n.ts\nwebui/src/main.tsx\nwebui/src/settings.tsx\nwebui/src/components/Chat.tsx\nwebui/src/components/chat/ToolViews.tsx\nwebui/src/components/chat/TurnProcessCard.tsx\nwebui/src/lib/toolDisplay.ts\nwebui/src/styles/app.css\n... (128 files)',
    },
    {
      id: 'mock_explore',
      name: 'code_explore',
      arguments: JSON.stringify({
        query: 'tool row alias, parameter tone and mode hydration',
        path: 'webui/src/components/chat',
        max_files: 8,
      }),
      status: 'done',
      started_at: mockShowcaseNow - 4500,
      finished_at: mockShowcaseNow - 4050,
      duration_ms: 450,
      output: '1. ToolRowView → compactToolDisplay(description + key params)\n2. TurnProcessCard → live tool header uses same compact display\n3. toolDisplay.ts → isWritingTool gates collapsed diff badges',
    },
    {
      id: 'mock_todo',
      name: 'todo_write',
      arguments: JSON.stringify({
        plan: [
          { content: '对齐工具行文字基线', status: 'completed' },
          { content: '补齐 Todo 参数摘要', status: 'completed' },
          { content: '检查亮色主题对比度', status: 'in_progress' },
          { content: '运行 typecheck / test / build', status: 'pending' },
        ],
      }),
      status: 'done',
      started_at: mockShowcaseNow - 4000,
      finished_at: mockShowcaseNow - 3990,
      duration_ms: 10,
      output: 'Todo list updated (2/4 completed, 1 in progress, 1 pending).',
    },
    {
      id: 'mock_config',
      name: 'jeikcode_config',
      arguments: JSON.stringify({ action: 'guide', topic: 'models', lang: 'zh' }),
      status: 'done',
      started_at: mockShowcaseNow - 3900,
      finished_at: mockShowcaseNow - 3800,
      duration_ms: 100,
      output: '{\n  "topic": "models",\n  "editable": ["providers", "models", "default_model"],\n  "reload": "hot"\n}',
    },
    {
      id: 'mock_ask',
      name: 'request_user_input',
      arguments: JSON.stringify({
        questions: [
          { header: 'Theme', question: '亮色主题还要继续压低饱和吗?', mode: 'single', options: [{ label: '继续' }, { label: '保持' }] },
          { header: 'Scope', question: '需要同步检查手机端吗?', mode: 'single', options: [{ label: '需要' }, { label: '不用' }] },
        ],
      }),
      status: 'done',
      started_at: mockShowcaseNow - 3750,
      finished_at: mockShowcaseNow - 3700,
      duration_ms: 50,
    },
    {
      id: 'mock_task',
      name: 'task',
      arguments: JSON.stringify({
        tasks: [
          { description: '审查工具行', subagent_type: 'explore', prompt: '检查工具行的别名、参数和状态对齐。' },
          { description: '补测试', subagent_type: 'worker', prompt: '为 compactToolDisplay 增加覆盖测试。', scope: ['webui/src/**'] },
        ],
      }),
      status: 'done',
      started_at: mockShowcaseNow - 3600,
      finished_at: mockShowcaseNow - 1200,
      duration_ms: 2400,
      output: 'Subtasks completed: 2/2\n- 审查工具行: 完成，发现 2 处参数截断问题\n- 补测试: 新增 3 个 compactToolDisplay 用例',
    },
    {
      id: 'mock_skill',
      name: 'use_skill',
      arguments: JSON.stringify({ name: 'unslop' }),
      status: 'done',
      started_at: mockShowcaseNow - 1100,
      finished_at: mockShowcaseNow - 1080,
      duration_ms: 20,
      output: 'Loaded skill: unslop (guidelines applied).',
    },
    {
      id: 'mock_fetch',
      name: 'web_fetch',
      arguments: JSON.stringify({ url: 'https://example.com/docs/tooling/typography' }),
      status: 'done',
      started_at: mockShowcaseNow - 1000,
      finished_at: mockShowcaseNow - 880,
      duration_ms: 120,
      output: '# Typography & tooling\n\nMonospace rows should align on a shared 20px baseline...',
    },
    {
      id: 'mock_search',
      name: 'web_search',
      arguments: JSON.stringify({ query: 'CSS text baseline alignment monospace sans', max_results: 5 }),
      status: 'done',
      started_at: mockShowcaseNow - 800,
      finished_at: mockShowcaseNow - 560,
      duration_ms: 240,
      output: '1. CSS text baseline alignment monospace sans — MDN\n2. Vertical rhythm for code editors\n3. Using tabular-nums for metrics',
    },
    {
      id: 'mock_finding',
      name: 'report_finding',
      arguments: JSON.stringify({
        title: 'fix: stale Build closure overwrites global mode',
        priority: 'P1',
        confidence: 0.92,
        file_path: 'webui/src/components/Chat.tsx',
        line_start: 4780,
        line_end: 4800,
        body: 'Session hydration reads the captured modeState instead of the live ref.',
      }),
      status: 'done',
      started_at: mockShowcaseNow - 500,
      finished_at: mockShowcaseNow - 480,
      duration_ms: 20,
    },
    {
      id: 'mock_keywords',
      name: 'long_bash_keyword_actions',
      arguments: JSON.stringify({ action: 'add', keyword: 'cargo', global: false }),
      status: 'running',
      started_at: mockShowcaseNow - 400,
      switch_ms: 90,
    },
    {
      id: 'mock_mcp',
      name: 'mcp__chrome-devtools__navigate_page',
      arguments: JSON.stringify({ url: 'http://localhost:5173/', type: 'url' }),
      status: 'error',
      started_at: mockShowcaseNow - 300,
      finished_at: mockShowcaseNow - 120,
      duration_ms: 180,
      switch_ms: 70,
    },
  ];

  const mockSessions: MockSession[] = [
    {
      id: 'sess_key_details_showcase',
      name: '全链路重构与关键细节收纳演示',
      working_dir: 'E:/code/jeikcode',
      project_hash: 'proj_jeikcode',
      created_at: mockShowcaseNow - 420000,
      updated_at: mockShowcaseNow,
      messages: complexRefactorTurn1Msgs,
    },
    {
      id: 'sess_tool_showcase',
      name: '工具行参数展示（含异常与运行态）',
      working_dir: 'E:/code/jeikcode',
      project_hash: 'proj_jeikcode',
      created_at: mockShowcaseNow - 600000,
      updated_at: mockShowcaseNow - 1000,
      messages: [
        {
          role: 'user',
          content: '把所有工具的关键参数、颜色、截断和对齐都展示一下。',
          created_at: mockShowcaseNow - 600000,
        },
        {
          role: 'assistant',
          reasoning: '准备一组覆盖全部工具族的 mock calls，重点展示长参数截断和右侧状态对齐。',
          content: '下面是一条覆盖全部工具族的前端展示；展开任意一行可以看到完整参数、输出和 switch 延迟。',
          created_at: mockShowcaseNow - 5000,
          elapsed_ms: 18300,
          tool_calls: showcaseTools,
        },
      ],
    },
    {
      id: 'sess_input_anomaly',
      name: '输入框布局异常排查',
      working_dir: 'E:/code/jeikcode',
      project_hash: 'proj_jeikcode',
      created_at: mockNow() - 360000,
      updated_at: mockNow() - 360000,
      messages: [
        {
          role: 'user',
          content: '输入框布局怪异，而且还有点透明穿透，在移动端还被 git 面板占满了，请排查一下。',
          created_at: mockNow() - 120000,
        },
        {
          role: 'assistant',
          content:
            '好的，已为您定位到相关原因并开始修复：\n\n1. **双层嵌套问题**：外层容器与内层药丸框重叠导致嵌套异常；\n2. **移动端 Git 面板**：移动端默认未折叠，导致主视口被完全遮挡；\n3. **底栏透明度**：底栏背景缺少坚实不透明底色与合适的堆叠层级。\n\n正在进行系统性重构与修复。',
          created_at: mockNow() - 100000,
        },
      ],
    },
    {
      id: 'sess_pr5_review',
      name: 'JeikCode PR 5 审核',
      working_dir: 'E:/code/jeikcode',
      project_hash: 'proj_jeikcode',
      created_at: mockNow() - 2280000,
      updated_at: mockNow() - 2280000,
      messages: [
        { role: 'user', content: '帮我审核一下这个 PR。', created_at: mockNow() - 2280000 },
        { role: 'assistant', content: '可以，请贴 diff 或指定提交。', created_at: mockNow() - 2270000 },
      ],
    },
    {
      id: 'sess_channel_popup',
      name: 'jeikcode添加更新通道弹窗',
      working_dir: 'E:/code/jeikcode',
      project_hash: 'proj_jeikcode',
      created_at: mockNow() - 3600000,
      updated_at: mockNow() - 3600000,
      messages: [],
    },
    {
      id: 'sess_jeikcode_sched_sync',
      name: '每日上游安全依赖巡检',
      working_dir: 'E:/code/jeikcode',
      project_hash: 'proj_jeikcode',
      created_at: mockNow() - 7200000,
      updated_at: mockNow() - 1800000,
      is_scheduled: true,
      origin: 'scheduled',
      messages: [
        {
          id: 'sched_jk_u1',
          role: 'user',
          content: '执行每日依赖安全巡检，重点核对 dompurify 与 axum 版本漏洞。',
          created_at: mockNow() - 1800000,
        },
        {
          id: 'sched_jk_a1',
          role: 'assistant',
          reasoning: '调用 cargo audit 与 npm audit 检查前后端依赖树，并核对 Advisory 列表。',
          content: '已完成每日依赖安全巡检：Rust 与 WebUI 依赖树未发现高危 CVE，状态正常。',
          created_at: mockNow() - 1785000,
          tool_calls: [
            {
              id: 'sched_jk_c1',
              name: 'run_command',
              arguments: JSON.stringify({ command: 'npm audit --omit=dev', summary: '核对前端生产依赖安全公告' }),
              status: 'done',
              duration_ms: 920,
              output: 'found 0 vulnerabilities across 248 production packages.',
            },
          ],
        },
      ],
    },
    {
      id: 'sess_ag_stream',
      name: 'SSE 流式断线续传与并发仲裁',
      working_dir: 'E:/code/Antigravity',
      project_hash: 'proj_antigravity',
      created_at: mockNow() - 950000,
      updated_at: mockNow() - 30000,
      todos: [
        { id: '1', content: '定位 WebSocket 重连 after_seq 锚点偏移', status: 'completed' },
        { id: '2', content: '校验 TaskCoordinator 锁粒度与跨 await 边界', status: 'completed' },
        { id: '3', content: '运行内核并发仲裁与实时日志回归压测', status: 'in_progress' },
        { id: '4', content: '汇总双通道验证指标并生成可合并报告', status: 'pending' },
      ],
      messages: [
        {
          id: 'ag_u1',
          role: 'user',
          content: '排查 WebSocket 休眠唤醒后的 stream_cursor 丢帧问题，顺便检查 TaskCoordinator 的锁粒度。',
          created_at: mockNow() - 950000,
        },
        {
          id: 'ag_a1',
          role: 'assistant',
          reasoning: '核对 StreamMux 心跳与 TaskCoordinator.state_mutex 边界，确认绝不跨 .await 持锁。',
          content: '已定位断线重连丢帧原因：重连后的 `after_seq` 锚点未与最后一条 tool_result 对齐。正在验证内核并发测试。',
          created_at: mockNow() - 930000,
          tool_calls: [
            {
              id: 'ag_c1',
              name: 'grep',
              arguments: JSON.stringify({ pattern: 'after_seq|TaskCoordinator', path: 'src/' }),
              status: 'done',
              duration_ms: 110,
              output: 'src/stream_mux.rs:142: fn resume_from(after_seq: u64)\nsrc/coordinator.rs:88: pub struct TaskCoordinator',
            },
            {
              id: 'ag_c1_todo',
              name: 'todo_write',
              arguments: JSON.stringify({
                plan: [
                  { content: '定位 WebSocket 重连 after_seq 锚点偏移', status: 'completed' },
                  { content: '校验 TaskCoordinator 锁粒度与跨 await 边界', status: 'completed' },
                  { content: '运行内核并发仲裁与实时日志回归压测', status: 'in_progress' },
                  { content: '汇总双通道验证指标并生成可合并报告', status: 'pending' },
                ],
              }),
              status: 'done',
              duration_ms: 15,
              output: 'Todo list updated (2 completed, 1 in_progress, 1 pending).',
            },
            {
              id: 'ag_c2',
              name: 'run_command',
              arguments: JSON.stringify({ command: 'cargo test -p antigravity-kernel --release', summary: '运行内核并发仲裁全量测试' }),
              status: 'running',
              started_at: mockNow() - 45000,
            },
          ],
        },
      ],
    },
    {
      id: 'sess_ag_kvcache',
      name: 'KV-Cache 前缀稳定性与预压缩调优',
      working_dir: 'E:/code/Antigravity',
      project_hash: 'proj_antigravity',
      created_at: mockNow() - 86400000,
      updated_at: mockNow() - 5400000,
      messages: [
        {
          id: 'ag_kv_u1',
          role: 'user',
          content: '为什么每次热重载 system prompt 后缓存命中率都掉到 10%？请帮我检查前缀排序。',
          created_at: mockNow() - 5400000,
        },
        {
          id: 'ag_kv_a1',
          role: 'assistant',
          reasoning: '对比 reconcile_system_block 的块顺序与 Anthropic prompt_cache ephemeral 断点位置。',
          content: '根因已确认：`system_reminder` 被误插到了静态 `<project_instructions>` 前面，导致整个 KV-Cache 前缀失效。调整顺序后命中率恢复到 94%。',
          created_at: mockNow() - 5380000,
          tool_calls: [
            {
              id: 'ag_kv_c1',
              name: 'read',
              arguments: JSON.stringify({ path: 'crates/kernel/src/message.rs', offset: 1085, limit: 60 }),
              status: 'done',
              duration_ms: 85,
              output: 'Block 3: Skills -> Block 4: MCP -> Block 5: Project Instructions -> Block 6: Session Baseline',
            },
          ],
        },
      ],
    },
    {
      id: 'sess_ag_sched_nightly',
      name: '夜间构建产物与缓存回归巡检',
      working_dir: 'E:/code/Antigravity',
      project_hash: 'proj_antigravity',
      created_at: mockNow() - 172800000,
      updated_at: mockNow() - 14400000,
      is_scheduled: true,
      origin: 'scheduled',
      messages: [
        {
          id: 'ag_sc_u1',
          role: 'user',
          content: '统计过去 24 小时 nightly benchmark 的首字延迟 TTFT 与输出吞吐 TPS 波动。',
          created_at: mockNow() - 14400000,
        },
        {
          id: 'ag_sc_a1',
          role: 'assistant',
          reasoning: '拉取 nightly benchmark 摘要并与基准 P95 做对比，检查是否存在短窗口毛刺。',
          content: '夜间巡检完成：TTFT P95 为 410ms，TPS 均值稳定在 68.4 tok/s，未触发退化告警。',
          created_at: mockNow() - 14380000,
          tool_calls: [
            {
              id: 'ag_sc_c1',
              name: 'task',
              arguments: JSON.stringify({
                tasks: [
                  { subagent_type: 'explore', description: '聚合 TTFT 与 TPS 指标日志' },
                  { subagent_type: 'worker', description: '生成夜间回归对比 Markdown 报告' },
                ],
              }),
              status: 'done',
              duration_ms: 1420,
              output: 'Aggregated 128 benchmark runs; TTFT p95=410ms, avg TPS=68.4.',
            },
          ],
        },
      ],
    },
    {
      id: 'sess_admin_audit',
      name: 'Windows 自启权限与 UAC 提权修复',
      working_dir: 'E:/code/Administrator',
      project_hash: 'proj_admin',
      created_at: mockNow() - 259200000,
      updated_at: mockNow() - 43200000,
      messages: [
        {
          id: 'adm_u1',
          role: 'user',
          content: '排查普通用户权限下修改注册表自启键失败的弹窗提示问题。',
          created_at: mockNow() - 43200000,
        },
        {
          id: 'adm_a1',
          role: 'assistant',
          reasoning: '检查 PowerShell Start-Process -Verb RunAs 调用路径与错误码回传。',
          content: '已修复 UAC 拒绝提权时的静默吞错问题，现在会透传明确错误提示。',
          created_at: mockNow() - 43180000,
          tool_calls: [
            {
              id: 'adm_c1',
              name: 'edit',
              arguments: JSON.stringify({
                path: 'src/autostart_win.rs',
                old_string: 'let _ = run_elevated();',
                new_string: 'run_elevated().map_err(|e| ApiError::Forbidden(e.to_string()))?;',
              }),
              status: 'done',
              duration_ms: 190,
              output: 'Updated src/autostart_win.rs (+1 -1).',
            },
          ],
        },
      ],
    },
    {
      id: 'sess_fetch_antibot',
      name: '动态 SPA 渲染与反爬探测策略',
      working_dir: 'E:/code/Jeik-Web-Fetch',
      project_hash: 'proj_fetch',
      created_at: mockNow() - 345600000,
      updated_at: mockNow() - 86400000,
      messages: [
        {
          id: 'ft_u1',
          role: 'user',
          content: '优化动态 SPA 页面的等待就绪条件，避免正文还没水合就抓取空节点。',
          created_at: mockNow() - 86400000,
        },
        {
          id: 'ft_a1',
          role: 'assistant',
          reasoning: '引入 networkidle 与主容器文本稳定度双重判据。',
          content: '已在抓取管线中加入 DOM 稳定窗口检测，动态文档完整率提升至 99.2%。',
          created_at: mockNow() - 86380000,
        },
      ],
    },
  ];

  const getFirstRequestTs = (s: MockSession): number => {
    const firstUser = s.messages.find((m) => m.role === 'user');
    return firstUser?.created_at ?? s.created_at;
  };

  const toMeta = (s: MockSession) => ({
    id: s.id,
    name: s.name,
    working_dir: s.working_dir,
    project_hash: s.project_hash,
    created_at: s.created_at,
    first_request_at: getFirstRequestTs(s),
    updated_at: s.updated_at,
    message_count: s.messages.length,
    ...(s.is_scheduled ? { is_scheduled: true } : {}),
    ...(s.origin ? { origin: s.origin } : {}),
  });

  const expandSessionMessages = (rawMsgs: MockMsg[]) => {
    const out: any[] = [];
    for (const m of rawMsgs) {
      out.push({
        ...(m.id ? { id: m.id } : {}),
        role: m.role,
        content: m.content,
        created_at: m.created_at,
        ...(m.reasoning ? { reasoning: m.reasoning } : {}),
        ...(m.elapsed_ms != null ? { elapsed_ms: m.elapsed_ms } : {}),
        ...(m.elapsed_authoritative != null ? { elapsed_authoritative: m.elapsed_authoritative } : {}),
        ...(m.switch_to ? { switch_to: m.switch_to } : {}),
        ...(m.switch_effort ? { switch_effort: m.switch_effort } : {}),
        ...(m.internal_origin ? { internal_origin: m.internal_origin } : {}),
        ...(m.turn_id != null ? { turn_id: m.turn_id } : {}),
        ...(m.notice ? { notice: m.notice } : {}),
        ...(m.system_event ? { system_event: m.system_event } : {}),
        ...(m.tool_calls
          ? {
              tool_calls: m.tool_calls.map((tc) => ({
                id: tc.id,
                name: tc.name,
                arguments: tc.arguments,
                ...(tc.display ? { display: tc.display } : {}),
                ...(tc.started_at != null ? { started_at: tc.started_at } : {}),
                ...(tc.finished_at != null ? { finished_at: tc.finished_at } : {}),
                ...(tc.duration_ms != null ? { duration_ms: tc.duration_ms } : {}),
                ...(tc.switch_ms != null ? { switch_ms: tc.switch_ms } : {}),
                ...(tc.status ? { status: tc.status } : {}),
                ...(tc.task_id ? { task_id: tc.task_id } : {}),
                ...(tc.background_kind ? { background_kind: tc.background_kind } : {}),
              })),
            }
          : {}),
      });
      if (m.role === 'assistant' && m.tool_calls) {
        for (const tc of m.tool_calls) {
          if (tc.output !== undefined && tc.status !== 'running') {
            out.push({
              role: 'tool',
              content: tc.output,
              tool_result: {
                call_id: tc.id,
                success: tc.status !== 'error' && tc.status !== 'incomplete',
                summary: tc.output,
                status: tc.status ?? 'done',
                ...(tc.duration_ms != null ? { duration_ms: tc.duration_ms } : {}),
                ...(tc.started_at != null ? { started_at: tc.started_at } : {}),
                ...(tc.finished_at != null ? { finished_at: tc.finished_at } : {}),
                ...(tc.switch_ms != null ? { switch_ms: tc.switch_ms } : {}),
                ...(tc.task_id ? { task_id: tc.task_id } : {}),
                ...(tc.background_kind ? { background_kind: tc.background_kind } : {}),
              },
            });
          }
        }
      }
    }
    return out;
  };

  const toDetail = (s: MockSession, search: URLSearchParams) => {
    const tail = search.get('tail') ? Number(search.get('tail')) : undefined;
    const offsetQ = search.get('offset') ? Number(search.get('offset')) : undefined;
    const limitQ = search.get('limit') ? Number(search.get('limit')) : undefined;
    const all = expandSessionMessages(s.messages);
    let offset = 0;
    let slice = all;
    if (Number.isFinite(offsetQ) && Number.isFinite(limitQ)) {
      offset = Math.max(0, offsetQ as number);
      slice = all.slice(offset, offset + (limitQ as number));
    } else if (Number.isFinite(tail) && (tail as number) < all.length) {
      offset = all.length - (tail as number);
      slice = all.slice(offset);
    }
    const turns = all
      .map((m, index) => (m.role === 'user' && !m.system_event ? { index, text: String(m.content || '').slice(0, 80) } : null))
      .filter((t): t is { index: number; text: string } => t != null)
      .map((t, i) => ({ ...t, ordinal: i + 1 }));
    const storedUsage = mockSessionTokenUsage.get(s.id);
    const fallbackUsage: MockSessionTokenUsage | null = all.length > 0
      ? {
          prompt: 1_869,
          completion: 171,
          total: 2_040,
          cached: 1_728,
          cached_estimated: true,
          ctx_window: 1_000_000,
          turn_output: 171,
          turn_billable: 312,
          turn_id: 1,
          context_breakdown: {
            prompt: 1_869,
            system_prompt: 420,
            user_prompt: 120,
            skills_prompt: 80,
            mcp_prompt: 60,
            tool_defs: 540,
            user_request: 150,
            model_output: 240,
            tool_result: 199,
            cold_summary: 60,
            other: 0,
          },
        }
      : null;
    const tokenUsage = storedUsage ?? fallbackUsage;
    return {
      id: s.id,
      name: s.name,
      working_dir: s.working_dir,
      created_at: s.created_at,
      updated_at: s.updated_at,
      message_count: all.length,
      offset,
      turns,
      messages: slice,
      todos: Array.isArray(s.todos) ? s.todos : [],
      todos_revision: Array.isArray(s.todos) ? s.todos.length : 0,
      daemon_instance_id: 'mock_daemon_1',
      project_hash: s.project_hash,
      ...(tokenUsage ? { token_usage: tokenUsage } : {}),
    };
  };

  const mockProjects = [
    { hash: 'proj_jeikcode', name: 'jeikcode', working_dir: 'E:/code/jeikcode', session_count: 6 },
    { hash: 'proj_antigravity', name: 'Antigravity-Engine', working_dir: 'E:/code/Antigravity', session_count: 3 },
    { hash: 'proj_admin', name: 'Administrator-Tools', working_dir: 'E:/code/Administrator', session_count: 1 },
    { hash: 'proj_fetch', name: 'Jeik-Web-Fetch', working_dir: 'E:/code/Jeik-Web-Fetch', session_count: 1 },
  ];

  const syncMockProjectCounts = () => {
    for (const p of mockProjects) {
      p.session_count = mockSessions.filter((s) => s.project_hash === p.hash).length;
    }
  };
  syncMockProjectCounts();

  const findSession = (id: string) => mockSessions.find((s) => s.id === id);

  const createSessionRecord = (workingDir?: string, title?: string): MockSession => {
    const now = mockNow();
    const session: MockSession = {
      id: newMockId('sess'),
      name: title && title.trim() ? title.trim().slice(0, 40) : `session-${now}`,
      working_dir: workingDir || 'E:/code/jeikcode',
      project_hash: 'proj_jeikcode',
      created_at: now,
      updated_at: now,
      messages: [],
    };
    mockSessions.unshift(session);
    return session;
  };

  return {
    name: 'vite-plugin-mock-api',
    apply: 'serve',
    configureServer(server) {
      // 接入工业级 WebSocket PTY 终端双向串流服务
      import('ws').then(({ WebSocketServer }) => {
        const wss = new WebSocketServer({ noServer: true });
        const muxWss = new WebSocketServer({ noServer: true });
        server.httpServer?.on('upgrade', (req, socket, head) => {
          const url = new URL(req.url || '', 'http://localhost');
          if (url.pathname === '/terminal/ws') {
            wss.handleUpgrade(req, socket, head, (ws: any) => {
              wss.emit('connection', ws, req);
            });
          } else if (url.pathname === '/stream/ws') {
            muxWss.handleUpgrade(req, socket, head, (ws: any) => {
              muxWss.emit('connection', ws, req);
            });
          }
        });

        // streamMux WebSocket：全局事件与 /chat/watch 的单连接多路复用
        muxWss.on('connection', (ws: any) => {
          mockMuxSockets.add(ws);
          const watched = new Map<string, () => void>();
          const send = (payload: any) => {
            try {
              if (ws.readyState === 1) ws.send(JSON.stringify(payload));
            } catch {}
          };
          const watch = (sessionId: string, afterSeq: number | undefined, standby: boolean) => {
            watched.get(sessionId)?.();
            const stream = getMockChatStream(sessionId);
            send({
              channel: 'chat',
              session_id: sessionId,
              event: {
                type: 'session_start',
                session_id: sessionId,
                cursor: stream.seq,
                caps: ['explicit_replay', 'terminal_operation_id'],
              },
            });
            const unsub = subscribeMockChatStream(
              sessionId,
              afterSeq,
              {
                onEvent: (ev) => send({ channel: 'chat', session_id: sessionId, event: ev }),
                onEnd: () => {
                  watched.delete(sessionId);
                  send({ channel: 'chat', session_id: sessionId, ended: true });
                },
              },
              { standby },
            );
            watched.set(sessionId, unsub);
          };
          ws.on('message', (msg: any) => {
            let parsed: any;
            try {
              parsed = JSON.parse(msg.toString());
            } catch {
              return;
            }
            if (parsed.op === 'ping') {
              send({ channel: 'pong' });
              return;
            }
            if (parsed.op === 'watch' && typeof parsed.session_id === 'string') {
              const after = typeof parsed.after_seq === 'number' ? parsed.after_seq : undefined;
              watch(parsed.session_id, after, parsed.standby === true);
              return;
            }
            if (parsed.op === 'unwatch' && typeof parsed.session_id === 'string') {
              watched.get(parsed.session_id)?.();
              watched.delete(parsed.session_id);
            }
          });
          ws.on('close', () => {
            for (const unsub of watched.values()) {
              try {
                unsub();
              } catch {}
            }
            watched.clear();
            mockMuxSockets.delete(ws);
          });
        });

        wss.on('connection', async (ws: any, req: any) => {
          const url = new URL(req.url || '', 'http://localhost');
          const termId = url.searchParams.get('id') || `term_${Date.now().toString(36)}`;
          const reqCwd = url.searchParams.get('cwd') || process.cwd();
          const reqShell = url.searchParams.get('shell') || 'powershell';
          const reqCols = Number(url.searchParams.get('cols')) || 120;
          const reqRows = Number(url.searchParams.get('rows')) || 32;

          const session = await getOrCreateTerminalSession(termId, reqCwd, reqShell, reqCols, reqRows);

          session.sockets = session.sockets || new Set();
          session.sockets.add(ws);

          // 发送累计终端屏幕输出（断线重连/F5刷新状态无缝秒级恢复）
          if (session.buffer) {
            ws.send(session.buffer);
            // 触发 ConPTY 重新同步当前活动行的光标位置，杜绝光标错位跳进历史文本半截！
            setTimeout(() => {
              if (session.pty && ws.readyState === 1) {
                try {
                  session.pty.resize(session.pty.cols, session.pty.rows);
                } catch {}
              }
            }, 60);
          }

          ws.on('message', (msg: any) => {
            const text = msg.toString();
            try {
              if (text.startsWith('{"resize":')) {
                const parsed = JSON.parse(text);
                if (parsed.resize && session.pty) {
                  const cols = Math.max(30, Math.min(500, Number(parsed.resize.cols) || 80));
                  const rows = Math.max(5, Math.min(200, Number(parsed.resize.rows) || 24));
                  if (session.pty.cols !== cols || session.pty.rows !== rows) {
                    session.pty.resize(cols, rows);
                  }
                }
                return;
              }
            } catch {}
            if (session.pty) {
              session.pty.write(text);
            }
          });

          ws.on('close', () => {
            session.sockets.delete(ws);
          });
        });
      }).catch((err) => {
        console.warn('[mock-server] WebSocket terminal server initialization skipped:', err);
      });

      server.middlewares.use(async (req, res, next) => {
        const url = req.url || '';
        const parsedUrl = new URL(url, 'http://localhost');
        let pathname = parsedUrl.pathname;
        if (pathname.startsWith('/api')) {
          pathname = pathname.slice(4);
        }
        if (!pathname.startsWith('/')) {
          pathname = '/' + pathname;
        }

        const isApi =
          pathname.startsWith('/fs/') ||
          pathname.startsWith('/terminal/') ||
          pathname.startsWith('/git/') ||
          pathname.startsWith('/chat/') ||
          pathname === '/mcp' ||
          pathname.startsWith('/mcp/') ||
          pathname.startsWith('/skills/') ||
          pathname.startsWith('/prompts/') ||
          pathname.startsWith('/system/') ||
          pathname.startsWith('/update/') ||
          pathname.startsWith('/live/') ||
          pathname.startsWith('/capabilities') ||
          pathname === '/bootstrap' ||
          pathname === '/events' ||
          pathname === '/health' ||
          pathname === '/config' ||
          pathname.startsWith('/config/') ||
          pathname === '/models' ||
          pathname.startsWith('/providers') ||
          pathname === '/provider-catalog' ||
          pathname.startsWith('/provider-') ||
          pathname === '/skills';

        if (!isApi) {
          // 如果请求的是工作区根目录资源（例如 ./assets/jeikcode-logo.svg）
          if (pathname.startsWith('/assets/')) {
            const rootAsset = pathMod.resolve(process.cwd(), '..', pathname.slice(1));
            if (fs.existsSync(rootAsset)) {
              const ext = pathMod.extname(rootAsset).toLowerCase();
              const mimeMap: Record<string, string> = {
                '.svg': 'image/svg+xml',
                '.png': 'image/png',
                '.jpg': 'image/jpeg',
                '.jpeg': 'image/jpeg',
                '.gif': 'image/gif',
                '.webp': 'image/webp',
                '.ico': 'image/x-icon',
              };
              res.statusCode = 200;
              res.setHeader('Content-Type', mimeMap[ext] || 'application/octet-stream');
              return fs.createReadStream(rootAsset).pipe(res);
            }
          }

          if (
            url === '/' ||
            url.startsWith('/?') ||
            req.headers.accept?.includes('text/html') ||
            url.startsWith('/@') ||
            url.startsWith('/src') ||
            url.startsWith('/node_modules') ||
            url.endsWith('.html') ||
            url.endsWith('.js') ||
            url.endsWith('.ts') ||
            url.endsWith('.tsx') ||
            url.endsWith('.css') ||
            url.endsWith('.woff') ||
            url.endsWith('.woff2') ||
            url.endsWith('.ttf')
          ) {
            return next();
          }
        }

        const sendJson = (data: any, status = 200) => {
          res.statusCode = status;
          res.setHeader('Content-Type', 'application/json; charset=utf-8');
          res.end(JSON.stringify(data));
        };

        // Global SSE events stream（提供保活长连接，彻底解决客户端 400ms 狂刷 events 导致的 CPU 高占用）
        if (pathname === '/events') {
          res.statusCode = 200;
          res.setHeader('Content-Type', 'text/event-stream; charset=utf-8');
          res.setHeader('Cache-Control', 'no-cache');
          res.setHeader('Connection', 'keep-alive');
          res.write(':ok\n\n');
          res.write('data: {"type":"sync"}\n\n');
          mockGlobalEventSubscribers.add(res);
          const heartbeat = setInterval(() => {
            try {
              res.write(':ping\n\n');
            } catch {
              clearInterval(heartbeat);
              mockGlobalEventSubscribers.delete(res);
            }
          }, 15000);
          req.on('close', () => {
            clearInterval(heartbeat);
            mockGlobalEventSubscribers.delete(res);
          });
          return;
        }

        // Health
        if (pathname === '/health') {
          return sendJson({
            status: 'ok',
            version: '7.5.6-beta.7',
            service: 'jeikcode-daemon',
            working_dir: 'E:/code/jeikcode',
          });
        }

        // Bootstrap aggregate snapshot
        if (pathname === '/bootstrap') {
          return sendJson({
            project: {
              working_dir: 'E:/code/jeikcode',
              previous_dir: null,
              recent_dirs: ['E:/code/jeikcode'],
              name: 'jeikcode',
              project_hash: 'proj_jeikcode',
            },
            projects: mockProjects,
            sessions: mockSessions.map(toMeta),
            sidebar: {
              hidden: [...sidebarHidden],
              pinned: sidebarPinned,
              pinned_projects: sidebarPinnedProjects,
              pinned_sessions: sidebarPinnedSessions,
              locked_projects: sidebarLockedProjects,
              locked_sessions: sidebarLockedSessions,
            },
            active_chat_ids: Array.from(runningChats),
            runtime_sessions: [],
            approval_mode: { ok: true, mode: 'build', global: false },
            desktop_settings: mockSettingsStore.desktopSettings,
            models: mockProviderStore.models(),
            health: {
              status: 'ok',
              version: '7.5.6-beta.7',
              service: 'jeikcode-daemon',
              binary_hash: 'mock-dev',
              instance_id: 'mock-daemon-1',
            },
          });
        }

        // Config
        if (pathname === '/config') {
          return sendJson({
            ...mockProviderStore.config(),
            github_logo: mockSettingsStore.generalConfigSettings.github_logo,
            auto_git_sync: true,
          });
        }

        // Models
        if (pathname === '/models') {
          return sendJson(mockProviderStore.models());
        }

        // Provider catalog / account / endpoint routes used by the model settings mock.
        if (pathname === '/provider-catalog' && req.method === 'GET') {
          return sendJson(mockProviderStore.catalog());
        }
        if (pathname === '/provider-setup' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            try {
              const result = mockProviderStore.setup(body);
              broadcastMockGlobalEvent({ type: 'config_reloaded' });
              sendJson(result);
            } catch (error: any) {
              sendJson({ error: error?.message || String(error) }, 400);
            }
          });
          return;
        }
        if (pathname === '/provider-endpoints' && req.method === 'GET') {
          return sendJson({ endpoints: mockProviderStore.config().endpoints ?? [] });
        }
        if (pathname === '/provider-endpoints' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            try {
              const endpoint = mockProviderStore.createEndpoint(body);
              broadcastMockGlobalEvent({ type: 'config_reloaded' });
              sendJson({ id: endpoint.id });
            } catch (error: any) {
              sendJson({ error: error?.message || String(error) }, 400);
            }
          });
          return;
        }
        const mockEndpointRoute = /^\/provider-endpoints\/([^/]+)$/.exec(pathname);
        if (mockEndpointRoute && req.method === 'PUT') {
          const id = decodeURIComponent(mockEndpointRoute[1]!);
          void readJsonBody(req).then((body) => {
            try {
              mockProviderStore.updateEndpoint(id, body);
              broadcastMockGlobalEvent({ type: 'config_reloaded' });
              sendJson({ ok: true });
            } catch (error: any) {
              sendJson({ error: error?.message || String(error) }, 400);
            }
          });
          return;
        }
        if (mockEndpointRoute && req.method === 'DELETE') {
          try {
            mockProviderStore.deleteEndpoint(decodeURIComponent(mockEndpointRoute[1]!));
            broadcastMockGlobalEvent({ type: 'config_reloaded' });
            return sendJson({ ok: true });
          } catch (error: any) {
            return sendJson({ error: error?.message || String(error) }, 400);
          }
        }
        if (pathname === '/provider-accounts' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            try {
              const account = mockProviderStore.upsertAccount(undefined, body);
              broadcastMockGlobalEvent({ type: 'config_reloaded' });
              sendJson(account, 201);
            } catch (error: any) {
              sendJson({ error: error?.message || String(error) }, 400);
            }
          });
          return;
        }
        const mockProviderCloneRoute = /^\/providers\/([^/]+)\/clone$/.exec(pathname);
        if (mockProviderCloneRoute && req.method === 'POST') {
          try {
            const cloned = mockProviderStore.cloneModel(decodeURIComponent(mockProviderCloneRoute[1]!));
            broadcastMockGlobalEvent({ type: 'config_reloaded' });
            return sendJson(cloned, 201);
          } catch (error: any) {
            const message = error?.message || String(error);
            return sendJson({ error: message }, /not found/i.test(message) ? 404 : 400);
          }
        }
        const mockAccountCloneRoute = /^\/provider-accounts\/([^/]+)\/clone$/.exec(pathname);
        if (mockAccountCloneRoute && req.method === 'POST') {
          try {
            const account = mockProviderStore.cloneAccount(decodeURIComponent(mockAccountCloneRoute[1]!));
            broadcastMockGlobalEvent({ type: 'config_reloaded' });
            return sendJson(account, 201);
          } catch (error: any) {
            const message = error?.message || String(error);
            return sendJson({ error: message }, /unknown account/i.test(message) ? 404 : 400);
          }
        }
        const mockAccountRoute = /^\/provider-accounts\/([^/]+)$/.exec(pathname);
        if (mockAccountRoute && req.method === 'PUT') {
          const id = decodeURIComponent(mockAccountRoute[1]!);
          void readJsonBody(req).then((body) => {
            try {
              const account = mockProviderStore.upsertAccount(id, body);
              broadcastMockGlobalEvent({ type: 'config_reloaded' });
              sendJson(account);
            } catch (error: any) {
              sendJson({ error: error?.message || String(error) }, 400);
            }
          });
          return;
        }
        if (mockAccountRoute && req.method === 'DELETE') {
          try {
            mockProviderStore.deleteAccount(decodeURIComponent(mockAccountRoute[1]!));
            broadcastMockGlobalEvent({ type: 'config_reloaded' });
            return sendJson({ ok: true });
          } catch (error: any) {
            return sendJson({ error: error?.message || String(error) }, 400);
          }
        }

        // Provider model capabilities, upstream model list and CRUD (model config dialog preview).
        if (pathname === '/providers/model-capabilities' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            const modelId = String(body?.model || '').toLowerCase();
            const isDeepSeek = modelId.includes('deepseek');
            const isGemini = modelId.includes('gemini');
            const isClaude = modelId.includes('claude');
            const isGpt41 = modelId.includes('gpt-4.1');
            const isGpt4o = modelId.includes('gpt-4o');
            const isOpenAiReasoning = modelId.includes('o3') || modelId.includes('o1') || modelId.includes('gpt-5');
            const isKnown = isDeepSeek || isGemini || isClaude || isGpt41 || isGpt4o || isOpenAiReasoning;
            const hasReasoning = isDeepSeek || isGemini || isClaude || isOpenAiReasoning;
            // Intentionally unsorted: the WebUI must restore the global ladder order.
            const recommendedLevels = isDeepSeek
              ? ['max', 'high', 'low', 'xhigh', 'medium']
              : isGemini
                ? ['high', 'low', 'off', 'medium']
                : hasReasoning
                  ? ['high', 'low', 'medium']
                  : null;
            const contextWindow = isDeepSeek
              ? 1000000
              : isGemini
                ? 1048576
                : isClaude || isOpenAiReasoning
                  ? 200000
                  : isGpt41
                    ? 1047576
                    : isGpt4o
                      ? 128000
                      : null;
            const maxOutputTokens = isDeepSeek || isGemini
              ? 65536
              : isClaude
                ? 64000
                : isOpenAiReasoning
                  ? 100000
                  : isGpt41
                    ? 32768
                    : isGpt4o
                      ? 16384
                      : null;
            sendJson({
              context_window: contextWindow,
              max_output_tokens: maxOutputTokens,
              supports_vision: isKnown ? (isDeepSeek || isGemini || isClaude || isGpt41 || isGpt4o) : null,
              supports_video: isKnown ? isGemini : null,
              supports_audio: isKnown ? (isGemini || isDeepSeek) : null,
              supports_rich_media: isKnown ? (isGemini || isClaude) : null,
              reasoning_model: isKnown ? hasReasoning : null,
              reasoning_levels: recommendedLevels,
              context_window_source: contextWindow !== null ? 'vendor_list' : 'unknown',
              max_output_tokens_source: maxOutputTokens !== null ? 'vendor_list' : 'unknown',
              supports_vision_source: isKnown ? 'vendor_list' : 'unknown',
              supports_video_source: isKnown ? 'vendor_list' : 'unknown',
              supports_audio_source: isKnown ? 'vendor_list' : 'unknown',
              supports_rich_media_source: isKnown ? 'vendor_list' : 'unknown',
              reasoning_model_source: hasReasoning ? 'vendor_list' : 'unknown',
              reasoning_levels_source: recommendedLevels ? 'vendor_list' : 'unknown',
            });
          });
          return;
        }
        if (pathname === '/providers/upstream-models' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            if (body?.probe) {
              sendJson({ ok: true, latency_ms: 128 });
              return;
            }
            try {
              const entries = mockProviderStore.upstreamModels(body);
              sendJson({ entries });
            } catch (error: any) {
              sendJson({ error: error?.message || String(error) }, 400);
            }
          });
          return;
        }
        if (pathname === '/providers' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            try {
              const provider = mockProviderStore.createModel(body);
              broadcastMockGlobalEvent({ type: 'config_reloaded' });
              sendJson(provider);
            } catch (error: any) {
              sendJson({ error: error?.message || String(error) }, 400);
            }
          });
          return;
        }
        if (/^\/providers\/[^/]+\/default$/.test(pathname) && req.method === 'POST') {
          const name = decodeURIComponent(pathname.split('/')[2]!);
          try {
            mockProviderStore.setDefault(name);
            broadcastMockGlobalEvent({ type: 'config_reloaded' });
            sendJson({ ok: true });
          } catch (error: any) {
            sendJson({ error: error?.message || String(error) }, 400);
          }
          return;
        }
        const mockProviderPatch = /^\/providers\/([^/]+)$/.exec(pathname);
        if (mockProviderPatch && req.method === 'PATCH') {
          const currentName = decodeURIComponent(mockProviderPatch[1]!);
          void readJsonBody(req).then((body) => {
            try {
              const provider = mockProviderStore.updateModel(currentName, body);
              broadcastMockGlobalEvent({ type: 'config_reloaded' });
              sendJson(provider);
            } catch (error: any) {
              sendJson({ error: error?.message || String(error) }, 400);
            }
          });
          return;
        }
        if (mockProviderPatch && req.method === 'DELETE') {
          try {
            mockProviderStore.deleteModel(decodeURIComponent(mockProviderPatch[1]!));
            broadcastMockGlobalEvent({ type: 'config_reloaded' });
            return sendJson({ ok: true });
          } catch (error: any) {
            return sendJson({ error: error?.message || String(error) }, 400);
          }
        }

        // Skills
        if (pathname === '/skills') {
          const wd = parsedUrl.searchParams.get('working_dir') || undefined;
          return sendJson(mockSettingsStore.getSkillsList(wd));
        }

        if (pathname === '/config/reload' && req.method === 'POST') {
          broadcastMockGlobalEvent({ type: 'config_reloaded' });
          broadcastMockGlobalEvent({ type: 'capabilities_changed' });
          return sendJson({ ok: true });
        }

        // Capabilities & MCP & Skills & Prompts Config (Visual Settings Mock)
        if (pathname === '/capabilities') {
          const wd = parsedUrl.searchParams.get('working_dir') || undefined;
          return sendJson(mockSettingsStore.getCapabilities(wd));
        }

        if (pathname === '/capabilities/toggle' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            const resBody = mockSettingsStore.toggleCapability(body);
            broadcastMockGlobalEvent({
              type: 'capabilities_changed',
              ...(body?.scope === 'project' && body?.working_dir ? { working_dir: body.working_dir } : {}),
            });
            sendJson(resBody, resBody.ok ? 200 : 400);
          });
          return;
        }

        if (pathname === '/mcp/status') {
          const wd = parsedUrl.searchParams.get('working_dir') || undefined;
          const scope = parsedUrl.searchParams.get('scope') || undefined;
          return sendJson(mockSettingsStore.getMcpStatusPayload(wd, scope));
        }

        if (pathname === '/mcp/stamp') {
          const scope = parsedUrl.searchParams.get('scope') === 'workspace' ? 'workspace' : 'global';
          const wd = parsedUrl.searchParams.get('working_dir') || undefined;
          return sendJson({ stamp: mockSettingsStore.getMcpStamp(scope, wd) });
        }

        if (pathname === '/mcp/reload' && req.method === 'POST') {
          void readJsonBody(req).catch(() => ({})).then((body: any) => {
            const wd = typeof body?.working_dir === 'string' && body.working_dir.trim()
              ? body.working_dir.trim()
              : parsedUrl.searchParams.get('working_dir') || undefined;
            broadcastMockGlobalEvent({ type: 'capabilities_changed', ...(wd ? { working_dir: wd } : {}) });
            sendJson({ ok: true, status: 'reloading', runtime_reloaded: true, deferred: false });
          });
          return;
        }

        if (pathname === '/live/provider' && req.method === 'POST') {
          void readJsonBody(req).catch(() => ({})).then((body: any) => {
            sendJson({ ok: true, provider: body?.provider || 'gemini-2.5-pro' });
          });
          return;
        }

        if (pathname === '/live/reasoning_effort' && req.method === 'POST') {
          void readJsonBody(req).catch(() => ({})).then(() => {
            sendJson({ ok: true });
          });
          return;
        }

        if (pathname === '/live/mcp/trust' && req.method === 'POST') {
          void readJsonBody(req).catch(() => ({})).then((body: any) => {
            const wd = typeof body?.working_dir === 'string' && body.working_dir.trim()
              ? body.working_dir.trim()
              : parsedUrl.searchParams.get('working_dir') || undefined;
            broadcastMockGlobalEvent({ type: 'capabilities_changed', ...(wd ? { working_dir: wd } : {}) });
            sendJson({ ok: true, trusted: true, reloaded: true, deferred: false });
          });
          return;
        }

        if (pathname === '/mcp/config') {
          const scope = parsedUrl.searchParams.get('scope') === 'workspace' ? 'workspace' : 'global';
          const wd = parsedUrl.searchParams.get('working_dir') || undefined;
          const defRaw = parsedUrl.searchParams.get('defaults');
          const defaults = defRaw === '1' || defRaw === 'true';
          if (req.method === 'PUT') {
            void readJsonBody(req).then((body) => {
              const out = mockSettingsStore.saveMcpConfig(body);
              if (out.ok) {
                const effScope = body?.scope === 'workspace' ? 'workspace' : 'global';
                broadcastMockGlobalEvent({
                  type: 'capabilities_changed',
                  ...(effScope === 'workspace' && body?.working_dir ? { working_dir: body.working_dir } : {}),
                });
              }
              sendJson(out, out.ok ? 200 : 400);
            });
            return;
          }
          return sendJson(mockSettingsStore.getMcpConfig(scope, wd, defaults));
        }

        if (
          req.method === 'DELETE' &&
          pathname.startsWith('/mcp/') &&
          pathname !== '/mcp/config' &&
          pathname !== '/mcp/status' &&
          pathname !== '/mcp/stamp' &&
          pathname !== '/mcp/reload'
        ) {
          const name = decodeURIComponent(pathname.slice('/mcp/'.length));
          const isGlobal = parsedUrl.searchParams.get('global') !== 'false';
          const wd =
            parsedUrl.searchParams.get('project_dir') ||
            parsedUrl.searchParams.get('working_dir') ||
            undefined;
          const out = mockSettingsStore.deleteMcpServer(name, isGlobal, wd);
          if (out.ok) {
            broadcastMockGlobalEvent({
              type: 'capabilities_changed',
              ...(!isGlobal && wd ? { working_dir: wd } : {}),
            });
          }
          return sendJson(out, out.ok ? 200 : 400);
        }

        if (pathname === '/skills/stamp') {
          const scope = parsedUrl.searchParams.get('scope') === 'workspace' ? 'workspace' : 'global';
          const wd = parsedUrl.searchParams.get('working_dir') || undefined;
          return sendJson({ stamp: mockSettingsStore.getSkillsStamp(scope, wd) });
        }

        if (pathname === '/skills/config') {
          const scope = parsedUrl.searchParams.get('scope') === 'workspace' ? 'workspace' : 'global';
          const wd = parsedUrl.searchParams.get('working_dir') || undefined;
          const defRaw = parsedUrl.searchParams.get('defaults');
          const defaults = defRaw === '1' || defRaw === 'true';
          if (req.method === 'PUT') {
            void readJsonBody(req).then((body) => {
              const out = mockSettingsStore.saveSkillsConfig(body);
              if (out.ok) {
                const effScope = body?.scope === 'workspace' ? 'workspace' : 'global';
                broadcastMockGlobalEvent({
                  type: 'capabilities_changed',
                  ...(effScope === 'workspace' && body?.working_dir ? { working_dir: body.working_dir } : {}),
                });
              }
              sendJson(out, out.ok ? 200 : 400);
            });
            return;
          }
          return sendJson(mockSettingsStore.getSkillsConfig(scope, wd, defaults));
        }

        if (pathname === '/skills/file' && (req.method === 'PUT' || req.method === 'POST' || req.method === 'DELETE')) {
          void readJsonBody(req).then((body) => {
            const out = req.method === 'DELETE'
              ? mockSettingsStore.deleteSkillFile(body)
              : mockSettingsStore.saveSkillFile(req.method === 'POST', body);
            if (out.ok) {
              broadcastMockGlobalEvent({
                type: 'capabilities_changed',
                ...(body?.scope === 'workspace' && body?.working_dir ? { working_dir: body.working_dir } : {}),
              });
            }
            sendJson(out, (out as any).conflict ? 409 : out.ok ? 200 : 400);
          });
          return;
        }

        if (pathname === '/skills/import' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            let content: string | undefined;
            try {
              const srcDir = String(body?.source_dir || '').trim();
              if (srcDir) {
                const candidate = path.join(srcDir, 'SKILL.md');
                if (fs.existsSync(candidate)) {
                  content = fs.readFileSync(candidate, 'utf8');
                }
              }
            } catch {
              /* ignore disk read errors in mock mode */
            }
            const out = mockSettingsStore.importSkillPackage({
              ...body,
              content,
            });
            if (out.ok) {
              broadcastMockGlobalEvent({
                type: 'capabilities_changed',
                ...(body?.scope === 'workspace' && body?.working_dir ? { working_dir: body.working_dir } : {}),
              });
            }
            sendJson(out, out.conflict ? 409 : out.ok ? 200 : 400);
          });
          return;
        }

        if (pathname === '/prompts/config') {
          const scope = parsedUrl.searchParams.get('scope') === 'workspace' ? 'workspace' : 'global';
          const wd = parsedUrl.searchParams.get('working_dir') || undefined;
          const defRaw = parsedUrl.searchParams.get('defaults');
          const defaults = defRaw === '1' || defRaw === 'true';
          if (req.method === 'PUT') {
            void readJsonBody(req).then((body) => {
              const out = mockSettingsStore.savePromptsConfig(body);
              if (out.ok) {
                broadcastMockGlobalEvent({
                  type: 'prompts_changed',
                  scope: body?.scope === 'workspace' ? 'workspace' : 'global',
                  working_dir: body?.working_dir,
                });
              }
              sendJson(out, out.ok ? 200 : 400);
            });
            return;
          }
          return sendJson(mockSettingsStore.getPromptsConfig(scope, wd, defaults));
        }

        if (pathname === '/prompts/stamp') {
          const scope = parsedUrl.searchParams.get('scope') === 'global' ? 'global' : 'workspace';
          const wd = parsedUrl.searchParams.get('working_dir') || undefined;
          return sendJson({ stamp: mockSettingsStore.getPromptsStamp(scope, wd) });
        }

        if (pathname === '/update/source') {
          if (req.method === 'POST') {
            void readJsonBody(req).then((body) => {
              const prev = loadMockUpdateSourceState();
              const next: MockUpdateSourceState = {
                region: body?.region === 'china' ? 'china' : 'global',
                mirror:
                  typeof body?.mirror === 'string' && body.mirror.trim()
                    ? body.mirror.trim().replace(/\/+$/, '')
                    : prev.mirror,
                custom_mirrors: Array.isArray(body?.custom_mirrors)
                  ? body.custom_mirrors
                      .filter((v: unknown): v is string => typeof v === 'string')
                      .map((v: string) => v.trim().replace(/\/+$/, ''))
                      .filter(Boolean)
                  : prev.custom_mirrors,
              };
              saveMockUpdateSourceState(next);
              sendJson(next);
            });
            return;
          }
          return sendJson(loadMockUpdateSourceState());
        }

        if (pathname === '/update/source/probe' && req.method === 'POST') {
          void readJsonBody(req).then(async (body) => {
            const urls: string[] = Array.isArray(body?.urls)
              ? body.urls.filter((v: unknown): v is string => typeof v === 'string' && v.trim().length > 0)
              : [];
            const results = await Promise.all(
              urls.map(async (mirrorUrl) => {
                const clean = mirrorUrl.trim().replace(/\/+$/, '');
                const probeUrl = `${clean}/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1?probe=${Date.now()}`;
                const startedAt = Date.now();
                try {
                  const resp = await fetch(probeUrl, {
                    method: 'HEAD',
                    signal: AbortSignal.timeout(4500),
                  });
                  return {
                    url: mirrorUrl,
                    ok: resp.ok,
                    latency_ms: resp.ok ? Math.max(1, Date.now() - startedAt) : null,
                  };
                } catch {
                  return { url: mirrorUrl, ok: false, latency_ms: null };
                }
              }),
            );
            sendJson({ results });
          });
          return;
        }

        if (pathname === '/update/check') {
          const ch = parsedUrl.searchParams.get('channel') === 'stable' ? 'stable' : 'beta';
          const isBeta = ch === 'beta';
          const latest = isBeta ? 'v7.6.0-beta.0' : 'v7.5.6';
          return sendJson({
            current_version: 'v7.6.0-beta.0',
            latest_version: latest,
            has_update: false,
            is_desktop: true,
            channel: ch,
            release_notes:
              isBeta
                ? '### v7.6.0-beta.0 (Mock Preview)\n- Download source switcher (`Global` / `Mainland China`)\n- Built-in mirror presets with live latency probing\n- Persistent mirror preferences across updates'
                : '### v7.5.6\n- Stable release baseline',
            released_at: '2026-12-14T16:00:00Z',
            download_url: `https://github.com/jeikl/JeikCode/releases/download/${latest}/jeikcode-${latest}-windows-x64.exe`,
            versions: isBeta
              ? [
                  {
                    version: 'v7.6.0-beta.0',
                    released_at: '2026-12-14T16:00:00Z',
                    notes: '### v7.6.0-beta.0 (Mock Preview)\n- Mirror region & auto latency test\n- Custom mirror add/remove persisted in config',
                  },
                  { version: 'v7.5.6', released_at: '2026-12-12T10:00:00Z', notes: '### v7.5.6\n- Stable baseline' },
                ]
              : [{ version: 'v7.5.6', released_at: '2026-12-12T10:00:00Z', notes: '### v7.5.6\n- Stable baseline' }],
            desktop_host: {
              shell_version: '7.6.0-beta.0',
              legacy_shell: false,
              bundle_type: 'nsis',
              native_updater_supported: true,
              signed_updater_ready: true,
              binary_writable: true,
              latest_shell_version: '7.6.0-beta.0',
              shell_changed: false,
              shell_has_update: false,
              shell_update_required: false,
            },
          });
        }

        if (pathname === '/update/notes') {
          const tag = parsedUrl.searchParams.get('tag') || 'v7.6.0-beta.0';
          return sendJson({
            notes: `### ${tag}\n- Announcements and release notes follow the configured update mirror.`,
          });
        }

        if (pathname === '/update/status') {
          return sendJson(mockUpdateStatusState);
        }

        if (pathname === '/update/execute' && req.method === 'POST') {
          if (mockUpdateTimer) {
            clearInterval(mockUpdateTimer);
            mockUpdateTimer = null;
          }
          mockUpdateStatusState = {
            status: 'downloading',
            progress: 0,
            bytes: 0,
            total: 10_000_000,
            error: null,
          };
          mockUpdateTimer = setInterval(() => {
            if (mockUpdateStatusState.progress >= 95) {
              if (mockUpdateTimer) {
                clearInterval(mockUpdateTimer);
                mockUpdateTimer = null;
              }
              mockUpdateStatusState = {
                status: 'done',
                progress: 100,
                bytes: 10_000_000,
                total: 10_000_000,
                error: null,
              };
              return;
            }
            mockUpdateStatusState = {
              ...mockUpdateStatusState,
              progress: Math.min(95, mockUpdateStatusState.progress + 14),
              bytes: Math.min(9_500_000, mockUpdateStatusState.bytes + 1_400_000),
            };
          }, 700);
          return sendJson({ success: true, message: 'Mock update started' });
        }

        if (pathname === '/update/cancel' && req.method === 'POST') {
          if (mockUpdateTimer) {
            clearInterval(mockUpdateTimer);
            mockUpdateTimer = null;
          }
          mockUpdateStatusState = {
            status: 'idle',
            progress: 0,
            bytes: 0,
            total: 0,
            error: null,
          };
          return sendJson({ success: true, status: 'idle', message: 'Mock update cancelled' });
        }

        if (pathname === '/config/upgrade-diffs') {
          return sendJson(mockSettingsStore.getUpgradeDiffs());
        }

        if (pathname === '/config/apply-diffs' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            const count = Array.isArray(body?.selected_paths) ? body.selected_paths.length : 0;
            sendJson({ success: true, applied_count: count });
          });
          return;
        }

        if (pathname === '/config/dismiss-diffs' && req.method === 'POST') {
          return sendJson({ success: true });
        }

        if (pathname === '/system/desktop-settings') {
          if (req.method === 'POST') {
            void readJsonBody(req).then((body) => {
              const cur = { ...mockSettingsStore.desktopSettings, ...body };
              cur.close_action = cur.close_action === 'tray' || cur.close_action === 'quit' ? cur.close_action : 'ask';
              cur.agent_mode_policy = cur.agent_mode_policy === 'global' ? 'global' : 'memory';
              cur.agent_global_mode =
                cur.agent_global_mode === 'plan' ||
                cur.agent_global_mode === 'accept_edits' ||
                cur.agent_global_mode === 'bypass'
                  ? cur.agent_global_mode
                  : 'build';
              cur.process_display_mode = cur.process_display_mode === 'full' ? 'full' : 'key_details';
              cur.theme = cur.theme === 'light' || cur.theme === 'dark' ? cur.theme : 'system';
              cur.chat_modified_file_action = cur.chat_modified_file_action === 'diff' ? 'diff' : 'preview';
              cur.esc_undo_enabled = typeof cur.esc_undo_enabled === 'boolean' ? cur.esc_undo_enabled : true;
              cur.header_fold_enabled = Boolean(cur.header_fold_enabled);
              cur.github_coauthor = typeof cur.github_coauthor === 'boolean' ? cur.github_coauthor : true;
              cur.runtime_model_switch = Boolean(cur.runtime_model_switch);
              cur.show_provider_in_model_label = Boolean(cur.show_provider_in_model_label);
              cur.autostart = Boolean(cur.autostart);
              cur.hide_taskbar_icon = Boolean(cur.hide_taskbar_icon);
              cur.hide_taskbar_icon_supported = true;
              cur.toggle_shortcut = typeof cur.toggle_shortcut === 'string' ? cur.toggle_shortcut.trim() : 'Ctrl+Alt+J';
              mockSettingsStore.desktopSettings = cur;
              broadcastMockGlobalEvent({
                type: 'desktop_settings',
                settings: mockSettingsStore.desktopSettings,
              });
              sendJson({ success: true, settings: mockSettingsStore.desktopSettings });
            });
            return;
          }
          return sendJson(mockSettingsStore.desktopSettings);
        }

        if (pathname === '/system/context-settings') {
          if (req.method === 'POST') {
            void readJsonBody(req).then((body) => {
              const next = { ...mockSettingsStore.contextSettings };
              if (body?.compaction_strategy === 'precompute' || body?.compaction_strategy === 'legacy') {
                next.compaction_strategy = body.compaction_strategy;
              }
              if (typeof body?.compact_threshold === 'number' && Number.isFinite(body.compact_threshold)) {
                next.compact_threshold = Math.min(0.95, Math.max(0.5, Number(body.compact_threshold.toFixed(2))));
              }
              if (typeof body?.precompact_lead_tokens === 'number' && Number.isFinite(body.precompact_lead_tokens)) {
                const roundedLead = Math.round(body.precompact_lead_tokens);
                next.precompact_lead_tokens =
                  roundedLead <= 0 ? 0 : Math.min(200_000, Math.max(5_000, roundedLead));
              }
              if (
                typeof body?.precompact_max_threshold === 'number' &&
                Number.isFinite(body.precompact_max_threshold)
              ) {
                next.precompact_max_threshold = Math.min(
                  0.99,
                  Math.max(next.compact_threshold, Number(body.precompact_max_threshold.toFixed(2))),
                );
              } else if (next.precompact_max_threshold < next.compact_threshold) {
                next.precompact_max_threshold = next.compact_threshold;
              }
              if (
                typeof body?.precompact_max_wait_secs === 'number' &&
                Number.isFinite(body.precompact_max_wait_secs)
              ) {
                next.precompact_max_wait_secs = Math.min(
                  180,
                  Math.max(0, Math.round(body.precompact_max_wait_secs)),
                );
              }
              if (typeof body?.fresh_keep_ratio === 'number' && Number.isFinite(body.fresh_keep_ratio)) {
                const maxFresh = Math.min(0.5, Number(Math.max(0.1, next.compact_threshold - 0.1).toFixed(2)));
                next.fresh_keep_ratio = Math.min(maxFresh, Math.max(0, Number(body.fresh_keep_ratio.toFixed(2))));
              }
              if (body?.image_clean_scope !== undefined) {
                next.image_clean_scope = normalizeImageCleanScope(body.image_clean_scope, next.image_clean_scope);
              }
              if (body?.max_single_request_images !== undefined) {
                next.max_single_request_images = normalizeMaxSingleRequestImages(
                  body.max_single_request_images,
                  next.max_single_request_images,
                );
              }
              if (body?.max_history_images !== undefined) {
                next.max_history_images = normalizeMaxHistoryImages(
                  body.max_history_images,
                  next.max_history_images,
                );
              }
              if (body?.max_history_image_mb !== undefined) {
                next.max_history_image_mb = normalizeMaxHistoryImageMb(
                  body.max_history_image_mb,
                  next.max_history_image_mb,
                );
              }
              if (body?.image_compression_mode !== undefined) {
                next.image_compression_mode = normalizeImageCompressionMode(
                  body.image_compression_mode,
                  next.image_compression_mode,
                );
              }
              mockSettingsStore.contextSettings = next;
              broadcastMockGlobalEvent({
                type: 'context_settings',
                settings: mockSettingsStore.contextSettings,
              });
              sendJson({ success: true, settings: mockSettingsStore.contextSettings });
            });
            return;
          }
          return sendJson(mockSettingsStore.contextSettings);
        }

        if (pathname === '/config/security/network') {
          if (req.method === 'POST') {
            void readJsonBody(req).then((body) => {
              if (body?.web_fetch) {
                mockSettingsStore.networkSecurity.web_fetch = clonePolicyShape(
                  { ...mockSettingsStore.networkSecurity.web_fetch, ...body.web_fetch },
                  mockSettingsStore.networkSecurity.web_fetch,
                );
              }
              if (body?.upstream_models) {
                mockSettingsStore.networkSecurity.upstream_models = clonePolicyShape(
                  { ...mockSettingsStore.networkSecurity.upstream_models, ...body.upstream_models },
                  mockSettingsStore.networkSecurity.upstream_models,
                );
              }
              if (typeof body?.webui_token_ttl_secs === 'number' && Number.isFinite(body.webui_token_ttl_secs)) {
                mockSettingsStore.networkSecurity.webui_token_ttl_secs = Math.max(
                  0,
                  Math.min(9999 * 365 * 86400, Math.round(body.webui_token_ttl_secs)),
                );
              } else if (mockSettingsStore.networkSecurity.webui_token_ttl_secs === undefined) {
                mockSettingsStore.networkSecurity.webui_token_ttl_secs = DEFAULT_WEBUI_TOKEN_TTL_SECS;
              }
              broadcastMockGlobalEvent({ type: 'config_reloaded' });
              sendJson(mockSettingsStore.networkSecurity);
            });
            return;
          }
          return sendJson(mockSettingsStore.networkSecurity);
        }

        if (pathname === '/config/runtime') {
          if (req.method === 'POST') {
            void readJsonBody(req).then((body) => {
              const cur = mockSettingsStore.runtimeSettings;
              if (body?.bash && typeof body.bash === 'object') {
                const nextMax =
                  typeof body.bash.max_timeout_secs === 'number' && Number.isFinite(body.bash.max_timeout_secs)
                    ? Math.max(10, Math.round(body.bash.max_timeout_secs))
                    : cur.bash.max_timeout_secs;
                const rawLadder = Array.isArray(body.bash.wakeup_ladder_secs)
                  ? body.bash.wakeup_ladder_secs
                  : cur.bash.wakeup_ladder_secs;
                const clamp = (v: unknown) => Math.min(270, Math.max(1, Math.round(Number(v) || 1)));
                const ladder: [number, number, number] = [clamp(rawLadder[0]), clamp(rawLadder[1]), clamp(rawLadder[2])];
                if (ladder[1] < ladder[0]) ladder[1] = ladder[0];
                if (ladder[2] < ladder[1]) ladder[2] = ladder[1];
                cur.bash = {
                  max_timeout_secs: nextMax,
                  wakeup_ladder_secs: ladder,
                };
              }
              if (body?.tool_timeouts && typeof body.tool_timeouts === 'object') {
                const keys = [
                  'search_secs',
                  'web_request_secs',
                  'mcp_secs',
                  'skill_cmd_secs',
                  'hook_secs',
                  'fs_gate_secs',
                ] as const;
                for (const key of keys) {
                  const val = body.tool_timeouts[key];
                  if (typeof val === 'number' && Number.isFinite(val)) {
                    cur.tool_timeouts[key] = Math.max(1, Math.round(val));
                  }
                }
              }
              if (typeof body?.mcp_session_idle_ttl_secs === 'number' && Number.isFinite(body.mcp_session_idle_ttl_secs)) {
                cur.mcp_session_idle_ttl_secs = Math.max(0, Math.round(body.mcp_session_idle_ttl_secs));
              }
              if (body?.coding && typeof body.coding === 'object') {
                const secsKeys = [
                  'connect_timeout_secs',
                  'open_timeout_secs',
                  'ttft_secs',
                  'transition_secs',
                  'streaming_sliding_secs',
                ] as const;
                for (const key of secsKeys) {
                  const val = body.coding[key];
                  if (typeof val === 'number' && Number.isFinite(val)) {
                    cur.coding[key] = Math.max(1, Math.round(val));
                  }
                }
                if (
                  typeof body.coding.first_token_timeout_retries === 'number' &&
                  Number.isFinite(body.coding.first_token_timeout_retries)
                ) {
                  cur.coding.first_token_timeout_retries = Math.min(
                    20,
                    Math.max(0, Math.round(body.coding.first_token_timeout_retries)),
                  );
                }
              }
              if (body?.subagent && typeof body.subagent.max_rounds === 'number' && Number.isFinite(body.subagent.max_rounds)) {
                cur.subagent = {
                  max_rounds: Math.max(0, Math.round(body.subagent.max_rounds)),
                };
              }
              if (Array.isArray(body?.tool_output_no_fold_tools)) {
                cur.tool_output_no_fold_tools = Array.from(
                  new Set(
                    body.tool_output_no_fold_tools
                      .map((s: unknown) => String(s).trim())
                      .filter(Boolean),
                  ),
                );
              }
              if (body?.web_search) {
                if (typeof body.web_search.provider === 'string') {
                  const lower = body.web_search.provider.trim().toLowerCase();
                  cur.web_search.provider = lower === 'duckduckgo' || lower === 'ddg' ? 'duckduckgo' : 'exa';
                }
                mockSettingsStore.updateWebSearchKey(body.web_search.api_key, body.web_search.clear_api_key);
              }
              broadcastMockGlobalEvent({ type: 'config_reloaded' });
              sendJson(cur);
            });
            return;
          }
          return sendJson(mockSettingsStore.runtimeSettings);
        }

        if (pathname === '/config/network') {
          if (req.method === 'POST') {
            void readJsonBody(req).then((body) => {
              const cur = mockSettingsStore.networkSettings;
              if (body?.proxy && typeof body.proxy === 'object') {
                const mode = body.proxy.mode;
                if (mode === 'follow_system' || mode === 'default_proxy' || mode === 'no_proxy') {
                  cur.proxy.mode = mode;
                }
                for (const key of ['http', 'https', 'all', 'no_proxy'] as const) {
                  if (typeof body.proxy[key] === 'string') {
                    cur.proxy[key] = body.proxy[key].trim();
                  }
                }
              }
              broadcastMockGlobalEvent({ type: 'config_reloaded' });
              sendJson(cur);
            });
            return;
          }
          return sendJson(mockSettingsStore.networkSettings);
        }

        if (pathname === '/config/general') {
          if (req.method === 'POST') {
            void readJsonBody(req).then((body) => {
              const cur = mockSettingsStore.generalConfigSettings;
              if (typeof body?.ai_session_naming === 'boolean') cur.ai_session_naming = body.ai_session_naming;
              if (typeof body?.github_logo === 'boolean') cur.github_logo = body.github_logo;
              if (typeof body?.auto_update === 'boolean') cur.auto_update = body.auto_update;
              if (typeof body?.auto_update_interval_mins === 'number' && Number.isFinite(body.auto_update_interval_mins)) {
                cur.auto_update_interval_mins = Math.max(5, Math.min(1440, Math.round(body.auto_update_interval_mins)));
              }
              if ('vision_preprocessor_provider' in (body || {})) {
                const v = typeof body.vision_preprocessor_provider === 'string'
                  ? body.vision_preprocessor_provider.trim()
                  : '';
                cur.vision_preprocessor_provider = v || null;
              }
              if ('evaluator_provider' in (body || {})) {
                const v = typeof body.evaluator_provider === 'string'
                  ? body.evaluator_provider.trim()
                  : '';
                cur.evaluator_provider = v || null;
              }
              broadcastMockGlobalEvent({ type: 'config_reloaded' });
              sendJson(cur);
            });
            return;
          }
          return sendJson(mockSettingsStore.generalConfigSettings);
        }

        if (pathname === '/terminal-cli/status') {
          return sendJson(mockSettingsStore.getTerminalCliStatus());
        }

        if (pathname === '/terminal-cli/repair' && req.method === 'POST') {
          return sendJson(mockSettingsStore.repairTerminalPath());
        }

        if (pathname === '/terminal-cli/install' && req.method === 'POST') {
          return sendJson(mockSettingsStore.repairTerminalPath());
        }

        if (pathname === '/terminal-cli/scenario' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            sendJson(mockSettingsStore.setTerminalMockScenario(body?.scenario));
          });
          return;
        }

        const sidebarView = () => ({
          hidden: [...sidebarHidden],
          pinned: sidebarPinned,
          pinned_projects: { ...sidebarPinnedProjects },
          pinned_sessions: { ...sidebarPinnedSessions },
          locked_projects: { ...sidebarLockedProjects },
          locked_sessions: { ...sidebarLockedSessions },
        });
        const emitSidebarView = () => {
          const view = sidebarView();
          broadcastMockGlobalEvent({ type: 'sidebar_projects', ...view });
          return view;
        };

        if (pathname === '/projects/sidebar') {
          return sendJson(sidebarView());
        }
        if (pathname === '/projects/sidebar/hide') {
          void readJsonBody(req).then((body) => {
            if (typeof body.hash === 'string' && body.hash) sidebarHidden.add(body.hash);
            sendJson(emitSidebarView());
          });
          return;
        }
        if (pathname === '/projects/sidebar/purge' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            const hash = typeof body?.hash === 'string' ? body.hash.trim() : '';
            if (!hash) {
              return sendJson({ error: 'project hash is required' }, 400);
            }
            const jobId = newMockId('purge');
            const startedAt = Date.now();
            // 1. 立即隐藏并解除置顶，不阻塞请求线程
            sidebarHidden.add(hash);
            delete sidebarPinnedProjects[hash];
            delete sidebarLockedProjects[hash];
            const pinnedIdx = sidebarPinned.findIndex((p) => p.hash === hash);
            if (pinnedIdx >= 0) sidebarPinned.splice(pinnedIdx, 1);

            const targetSessions = mockSessions.filter((s) => s.project_hash === hash);
            const targetSessionIds = targetSessions.map((s) => s.id);
            const activeTargetChats = targetSessionIds.filter((sid) => runningChats.has(sid));
            const targetTasks = mockProjectTasks.filter((t) => t.project_hash === hash);
            const bgTasksCount = targetTasks.filter((t) => t.kind === 'background').length;
            const fgTasksCount = targetTasks.filter((t) => t.kind === 'foreground').length;

            // 先标记活跃对话中断并下发当前视图快照，立即返回 202
            const sidebar = emitSidebarView();
            sendJson(
              {
                ok: true,
                job_id: jobId,
                status: 'purging',
                queued_sessions: targetSessionIds.length,
                stopped_chats: activeTargetChats.length,
                stopped_bg_tasks: bgTasksCount,
                stopped_fg_tasks: fgTasksCount,
                sidebar,
              },
              202,
            );

            // 2. 模拟后端异步多线程分片并发快速清空（强制 stop 对话 + 前后台任务 + 磁盘数据）
            const WORKER_CONCURRENCY = 4;
            const chunks: string[][] = [];
            for (let i = 0; i < targetSessionIds.length; i += Math.max(1, Math.ceil(targetSessionIds.length / WORKER_CONCURRENCY))) {
              chunks.push(targetSessionIds.slice(i, i + Math.max(1, Math.ceil(targetSessionIds.length / WORKER_CONCURRENCY))));
            }

            setTimeout(() => {
              void Promise.all(
                chunks.map(async (chunk, workerIdx) => {
                  await new Promise((r) => setTimeout(r, 35 + workerIdx * 20));
                  for (const sid of chunk) {
                    if (runningChats.has(sid)) {
                      runningChats.delete(sid);
                      broadcastMockGlobalEvent({
                        type: 'runtime_activity',
                        session_id: sid,
                        revision: Date.now(),
                        running: false,
                        phase: null,
                      });
                      broadcastMockGlobalEvent({
                        type: 'activity',
                        session_id: sid,
                        running: false,
                        terminal: 'stopped',
                      });
                    }
                    sessionQueues.delete(sid);
                    delete sidebarPinnedSessions[sid];
                    delete sidebarLockedSessions[sid];
                    const idx = mockSessions.findIndex((s) => s.id === sid);
                    if (idx >= 0) mockSessions.splice(idx, 1);
                  }
                }),
              ).then(() => {
                // 强制 stop 并清理该项目下全部前/后台任务
                for (let i = mockProjectTasks.length - 1; i >= 0; i--) {
                  if (mockProjectTasks[i]!.project_hash === hash) {
                    mockProjectTasks.splice(i, 1);
                  }
                }
                syncMockProjectCounts();
                emitSidebarView();
                for (const sid of targetSessionIds) {
                  broadcastMockGlobalEvent({
                    type: 'session_deleted',
                    session_id: sid,
                    project_hash: hash,
                  });
                }
                broadcastMockGlobalEvent({
                  type: 'project_purged',
                  project_hash: hash,
                  job_id: jobId,
                  deleted_session_ids: targetSessionIds,
                  stopped_chats: activeTargetChats.length,
                  stopped_bg_tasks: bgTasksCount,
                  stopped_fg_tasks: fgTasksCount,
                  elapsed_ms: Date.now() - startedAt,
                });
              });
            }, 60);
          });
          return;
        }
        if (pathname === '/projects/sidebar/show') {
          void readJsonBody(req).then((body) => {
            const path = typeof body.path === 'string' ? body.path : '';
            const name = path.split(/[\\/]/).filter(Boolean).pop() || path;
            const hash = `pin_${name || 'dir'}`;
            sidebarHidden.delete(hash);
            if (!sidebarPinned.some((p) => p.hash === hash)) {
              sidebarPinned.push({
                hash,
                name,
                working_dir: path,
                session_count: 0,
                created_at: mockNow(),
                last_updated: mockNow(),
              });
            }
            emitSidebarView();
            sendJson(sidebarPinned.find((p) => p.hash === hash));
          });
          return;
        }
        if (pathname === '/projects/sidebar/reveal') {
          void readJsonBody(req).then((body) => {
            if (typeof body.hash === 'string' && body.hash) sidebarHidden.delete(body.hash);
            sendJson(emitSidebarView());
          });
          return;
        }
        if (pathname === '/projects/sidebar/pin-project') {
          void readJsonBody(req).then((body) => {
            const hash = typeof body.hash === 'string' ? body.hash.trim() : '';
            if (!hash) {
              return sendJson({ error: 'project hash is required' }, 400);
            }
            if (body.pinned) {
              if (!sidebarPinnedProjects[hash]) {
                sidebarPinnedProjects[hash] = nextMockPinTs(sidebarPinnedProjects);
              }
              delete sidebarLockedProjects[hash];
            } else {
              delete sidebarPinnedProjects[hash];
            }
            sendJson(emitSidebarView());
          });
          return;
        }
        if (pathname === '/projects/sidebar/pin-session') {
          void readJsonBody(req).then((body) => {
            const sessionId = typeof body.session_id === 'string' ? body.session_id.trim() : '';
            if (!sessionId) {
              return sendJson({ error: 'session_id is required' }, 400);
            }
            if (body.pinned) {
              if (!sidebarPinnedSessions[sessionId]) {
                sidebarPinnedSessions[sessionId] = nextMockPinTs(sidebarPinnedSessions);
              }
              delete sidebarLockedSessions[sessionId];
            } else {
              delete sidebarPinnedSessions[sessionId];
            }
            sendJson(emitSidebarView());
          });
          return;
        }
        if (pathname === '/projects/sidebar/reorder-pins' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            if (body?.pinned_projects && typeof body.pinned_projects === 'object') {
              for (const [k, v] of Object.entries(body.pinned_projects)) {
                if (k && typeof v === 'number' && Number.isFinite(v) && v > 0 && sidebarPinnedProjects[k]) {
                  sidebarPinnedProjects[k] = v;
                }
              }
            }
            if (body?.pinned_sessions && typeof body.pinned_sessions === 'object') {
              for (const [k, v] of Object.entries(body.pinned_sessions)) {
                if (k && typeof v === 'number' && Number.isFinite(v) && v > 0 && sidebarPinnedSessions[k]) {
                  sidebarPinnedSessions[k] = v;
                }
              }
            }
            sendJson(emitSidebarView());
          });
          return;
        }
        if (pathname === '/projects/sidebar/lock-slots' && req.method === 'POST') {
          void readJsonBody(req).then((body) => {
            if (body?.locked_projects && typeof body.locked_projects === 'object') {
              for (const k of Object.keys(sidebarLockedProjects)) {
                delete sidebarLockedProjects[k];
              }
              for (const [k, v] of Object.entries(body.locked_projects)) {
                const key = k.trim();
                if (
                  key &&
                  typeof v === 'number' &&
                  Number.isFinite(v) &&
                  v >= 0 &&
                  !sidebarPinnedProjects[key]
                ) {
                  sidebarLockedProjects[key] = Math.trunc(v);
                }
              }
            }
            if (body?.locked_sessions && typeof body.locked_sessions === 'object') {
              for (const k of Object.keys(sidebarLockedSessions)) {
                delete sidebarLockedSessions[k];
              }
              for (const [k, v] of Object.entries(body.locked_sessions)) {
                const key = k.trim();
                if (
                  key &&
                  typeof v === 'number' &&
                  Number.isFinite(v) &&
                  v >= 0 &&
                  !sidebarPinnedSessions[key]
                ) {
                  sidebarLockedSessions[key] = Math.trunc(v);
                }
              }
            }
            sendJson(emitSidebarView());
          });
          return;
        }

        // Projects
        if (pathname === '/projects') {
          return sendJson(mockProjects);
        }

        // Current Project
        if (pathname === '/project') {
          return sendJson({
            hash: 'proj_jeikcode',
            name: 'jeikcode',
            working_dir: 'E:/code/jeikcode',
            display_path: 'E:\\code\\jeikcode',
          });
        }

        // Sessions list / create
        if (pathname === '/sessions') {
          if (req.method === 'POST') {
            void readJsonBody(req).then((body) => {
              const created = createSessionRecord(body.working_dir, body.title);
              sendJson(created);
            });
            return;
          }
          return sendJson(mockSessions.map(toMeta));
        }

        if (pathname === '/sessions/search') {
          const qRaw = (parsedUrl.searchParams.get('q') || '').trim();
          const q = qRaw.toLowerCase();
          const includeContent =
            parsedUrl.searchParams.get('include_content') === '1' ||
            parsedUrl.searchParams.get('include_content') === 'true';
          const statusFilter = (parsedUrl.searchParams.get('status') || '').trim().toLowerCase();
          const timeField = (parsedUrl.searchParams.get('time_field') || '').trim().toLowerCase();
          const parseBoundMs = (raw: string | null): number | null => {
            if (!raw) return null;
            const n = Number(raw);
            if (!Number.isFinite(n) || n <= 0) return null;
            return n < 1e12 ? n * 1000 : n;
          };
          const startMs = parseBoundMs(parsedUrl.searchParams.get('start_at'));
          const endMs = parseBoundMs(parsedUrl.searchParams.get('end_at'));
          const toMs = (ts: number) => (ts < 1e12 ? ts * 1000 : ts);
          const passesSearchFilter = (s: MockSession): boolean => {
            const isRunning = runningChats.has(s.id);
            if (statusFilter === 'running' && !isRunning) return false;
            if (statusFilter === 'idle' && isRunning) return false;
            if (startMs !== null || endMs !== null) {
              const targetTs =
                timeField === 'first_request' ? toMs(getFirstRequestTs(s)) : toMs(s.updated_at || s.created_at);
              if (!targetTs) return false;
              if (startMs !== null && targetTs < startMs) return false;
              if (endMs !== null && targetTs > endMs) return false;
            }
            return true;
          };

          if (!includeContent) {
            const hits = mockSessions.filter(
              (s) =>
                passesSearchFilter(s) &&
                (!q || s.name.toLowerCase().includes(q) || s.id.toLowerCase().includes(q)),
            );
            return sendJson(hits.map(toMeta));
          }
          const deepHits: any[] = [];
          for (const s of mockSessions) {
            if (!passesSearchFilter(s)) continue;
            const titleMatch = !q || s.name.toLowerCase().includes(q) || s.id.toLowerCase().includes(q);
            const contentRes = q
              ? extractSessionSearchMatches(expandSessionMessages(s.messages), qRaw, 24)
              : { total: 0, matches: [] };
            if (!q || titleMatch || contentRes.total > 0) {
              deepHits.push({
                ...toMeta(s),
                title_match: Boolean(q && titleMatch),
                match_count: contentRes.total,
                matches: contentRes.matches,
              });
            }
          }
          return sendJson(deepHits);
        }

        if (pathname.startsWith('/sessions/resolve/')) {
          const id = decodeURIComponent(pathname.slice('/sessions/resolve/'.length));
          const found = findSession(id);
          if (!found) {
            res.statusCode = 404;
            res.end();
            return;
          }
          return sendJson(toMeta(found));
        }

        {
          const seenMatch = pathname.match(/^\/sessions\/([^/]+)\/seen$/);
          if (seenMatch && req.method === 'POST') {
            const sid = decodeURIComponent(seenMatch[1]);
            broadcastMockGlobalEvent({ type: 'session_seen', session_id: sid });
            return sendJson({ ok: true });
          }
        }

        // Project sessions collection
        {
          const projList = pathname.match(/^\/projects\/([^/]+)\/sessions$/);
          if (projList) {
            const hash = decodeURIComponent(projList[1]);
            return sendJson(mockSessions.filter((s) => s.project_hash === hash).map(toMeta));
          }
        }

        {
          const fresh = pathname.match(/^\/projects\/([^/]+)\/sessions\/([^/]+)\/freshness$/);
          if (fresh) {
            const sess = findSession(decodeURIComponent(fresh[2]));
            if (!sess) {
              res.statusCode = 404;
              res.end();
              return;
            }
            const bytes = JSON.stringify(sess.messages).length;
            return sendJson({ bytes, mtime_ms: sess.updated_at, running: runningChats.has(sess.id) });
          }
        }

        {
          const rename = pathname.match(/^\/projects\/([^/]+)\/sessions\/([^/]+)\/rename$/);
          if (rename && req.method === 'PATCH') {
            void readJsonBody(req).then((body) => {
              const sess = findSession(decodeURIComponent(rename[2]));
              if (!sess) {
                res.statusCode = 404;
                res.end();
                return;
              }
              if (typeof body.name === 'string' && body.name.trim()) sess.name = body.name.trim();
              sess.updated_at = mockNow();
              sendJson({ ok: true });
            });
            return;
          }
        }

        {
          const trunc = pathname.match(/^\/projects\/([^/]+)\/sessions\/([^/]+)\/truncate$/);
          if (trunc && req.method === 'POST') {
            void readJsonBody(req).then((body) => {
              const sess = findSession(decodeURIComponent(trunc[2]));
              if (!sess) {
                res.statusCode = 404;
                res.end();
                return;
              }
              const targetIdx = typeof body.target_index === 'number' ? body.target_index : 0;
              if (targetIdx >= 0 && targetIdx < sess.messages.length) {
                sess.messages = sess.messages.slice(0, targetIdx);
              }
              sess.updated_at = mockNow();
              sendJson({ success: true, revision: sess.messages.length, target_index: targetIdx });
            });
            return;
          }
        }

        {
          const forkMatch = pathname.match(/^\/projects\/([^/]+)\/sessions\/([^/]+)\/fork$/);
          if (forkMatch && req.method === 'POST') {
            void readJsonBody(req).then((body) => {
              const source = findSession(decodeURIComponent(forkMatch[2]));
              if (!source) {
                res.statusCode = 404;
                res.end();
                return;
              }
              const expandForMatch = (msgs: MockMsg[]) => {
                const out: Array<{ rawIdx: number; role: string; text: string; reasoning: string; id?: string }> = [];
                msgs.forEach((m, rawIdx) => {
                  out.push({
                    rawIdx,
                    id: m.id,
                    role: m.role,
                    text: String(m.content || ''),
                    reasoning: String(m.reasoning || ''),
                  });
                  if (m.role === 'assistant' && m.tool_calls) {
                    for (const tc of m.tool_calls) {
                      if (tc.output !== undefined && tc.status !== 'running') {
                        out.push({
                          rawIdx,
                          role: 'tool',
                          text: String(tc.output || ''),
                          reasoning: '',
                        });
                      }
                    }
                  }
                });
                return out;
              };
              const resolveMockForkKeepCount = (): number => {
                const rawMsgs = source.messages;
                if (rawMsgs.length === 0) return 0;
                const hasExplicitTarget =
                  typeof body.target_index === 'number' ||
                  (typeof body.target_message_id === 'string' && body.target_message_id.trim().length > 0);
                if (!hasExplicitTarget) {
                  let rawIdx = rawMsgs.length - 1;
                  if (body.exclude_active_reply) {
                    const lastUserIdx = rawMsgs.map((m) => m.role).lastIndexOf('user');
                    const lastMsg = rawMsgs[rawMsgs.length - 1];
                    const activeReply =
                      runningChats.has(source.id) ||
                      (lastMsg &&
                        ((lastMsg.role !== 'user' && lastMsg.role !== 'assistant') ||
                          (lastMsg.role === 'assistant' &&
                            Array.isArray(lastMsg.tool_calls) &&
                            lastMsg.tool_calls.some((tc) => tc.status === 'running'))));
                    if (activeReply && lastUserIdx >= 0) {
                      rawIdx = lastUserIdx;
                    }
                  }
                  return Math.max(0, Math.min(rawMsgs.length, rawIdx + 1));
                }

                const expanded = expandForMatch(rawMsgs);
                const msgId = typeof body.target_message_id === 'string' ? body.target_message_id.trim() : '';
                const expectedRole = typeof body.expected_role === 'string' ? body.expected_role.trim() : '';
                const expectedText = typeof body.expected_text === 'string' ? body.expected_text.trim() : '';
                const targetExpIdx =
                  typeof body.target_index === 'number' ? body.target_index : expanded.length - 1;

                let matchedRawIdx: number | null = null;
                if (msgId) {
                  const byId = rawMsgs.findIndex((m) => m.id === msgId);
                  if (byId >= 0) matchedRawIdx = byId;
                }
                if (matchedRawIdx == null && expanded.length > 0) {
                  const roleMatches = (r: string) => !expectedRole || r === expectedRole;
                  const exactText = (e: (typeof expanded)[number]) => {
                    if (!expectedText) return true;
                    const c = e.text.trim();
                    const r = e.reasoning.trim();
                    const both = r ? `${r}\n${c}`.trim() : c;
                    return c === expectedText || r === expectedText || both === expectedText;
                  };
                  const fuzzyText = (e: (typeof expanded)[number]) => {
                    if (!expectedText) return true;
                    const c = e.text.trim();
                    const r = e.reasoning.trim();
                    const both = r ? `${r}\n${c}`.trim() : c;
                    return [c, r, both].some(
                      (v) => v.length > 0 && (v.startsWith(expectedText) || v.includes(expectedText) || expectedText.includes(v)),
                    );
                  };
                  const direct = expanded[targetExpIdx];
                  if (direct && roleMatches(direct.role) && exactText(direct)) {
                    matchedRawIdx = direct.rawIdx;
                  } else if (expectedText) {
                    let bestExact: { rawIdx: number; dist: number } | null = null;
                    let bestFuzzy: { rawIdx: number; dist: number } | null = null;
                    for (let i = 0; i < expanded.length; i++) {
                      const e = expanded[i];
                      if (!roleMatches(e.role)) continue;
                      const dist = Math.abs(i - targetExpIdx);
                      if (exactText(e) && (!bestExact || dist < bestExact.dist)) {
                        bestExact = { rawIdx: e.rawIdx, dist };
                      }
                      if (fuzzyText(e) && (!bestFuzzy || dist < bestFuzzy.dist)) {
                        bestFuzzy = { rawIdx: e.rawIdx, dist };
                      }
                    }
                    if (bestExact) matchedRawIdx = bestExact.rawIdx;
                    else if (bestFuzzy) matchedRawIdx = bestFuzzy.rawIdx;
                  }
                  if (matchedRawIdx == null && direct && roleMatches(direct.role)) {
                    matchedRawIdx = direct.rawIdx;
                  }
                  if (matchedRawIdx == null && expectedRole) {
                    let bestRole: { rawIdx: number; dist: number } | null = null;
                    for (let i = 0; i < expanded.length; i++) {
                      if (!roleMatches(expanded[i].role)) continue;
                      const dist = Math.abs(i - targetExpIdx);
                      if (!bestRole || dist < bestRole.dist) {
                        bestRole = { rawIdx: expanded[i].rawIdx, dist };
                      }
                    }
                    if (bestRole) matchedRawIdx = bestRole.rawIdx;
                  }
                  if (matchedRawIdx == null) {
                    const clampedExp = Math.max(0, Math.min(expanded.length - 1, targetExpIdx));
                    matchedRawIdx = expanded[clampedExp].rawIdx;
                  }
                }
                const resolvedIdx = matchedRawIdx ?? Math.max(0, rawMsgs.length - 1);
                return body.inclusive === false
                  ? Math.max(0, Math.min(rawMsgs.length, resolvedIdx))
                  : Math.max(0, Math.min(rawMsgs.length, resolvedIdx + 1));
              };
              const keepCount = resolveMockForkKeepCount();
              const isMove = typeof body.mode === 'string' && body.mode.trim().toLowerCase() === 'move';
              if (isMove && runningChats.has(source.id)) {
                res.statusCode = 409;
                return sendJson({
                  code: 'SESSION_IN_USE',
                  message: 'This session has an active turn. Stop it, then try again.',
                });
              }
              const newId = `fork-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
              const targetDir = (typeof body.working_dir === 'string' && body.working_dir.trim())
                ? body.working_dir.trim()
                : source.working_dir;
              const normDir = (p: string) => p.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
              let proj = mockProjects.find((p) => normDir(p.working_dir) === normDir(targetDir));
              if (!proj) {
                const hash = `proj_${Math.random().toString(36).slice(2, 8)}`;
                const name = targetDir.split(/[\\/]/).filter(Boolean).pop() || targetDir;
                proj = { hash, name, working_dir: targetDir, session_count: 0 };
                mockProjects.push(proj);
              }
              const now = mockNow();
              const clonedMsgs = source.messages.slice(0, keepCount).map((m) => ({ ...m }));
              const forkName = (typeof body.title === 'string' && body.title.trim()) || `${source.name}-fork`;
              const forkedSess: MockSession = {
                id: newId,
                name: forkName,
                working_dir: proj.working_dir,
                project_hash: proj.hash,
                created_at: now,
                updated_at: now,
                messages: clonedMsgs,
              };
              mockSessions.unshift(forkedSess);
              proj.session_count = mockSessions.filter((s) => s.project_hash === proj!.hash).length;
              if (isMove) {
                const srcIdx = mockSessions.findIndex((s) => s.id === source.id);
                if (srcIdx >= 0) mockSessions.splice(srcIdx, 1);
                const srcProj = mockProjects.find((p) => p.hash === source.project_hash);
                if (srcProj) {
                  srcProj.session_count = mockSessions.filter((s) => s.project_hash === srcProj.hash).length;
                }
                if (sidebarPinnedSessions[source.id]) {
                  delete sidebarPinnedSessions[source.id];
                  sidebarPinnedSessions[newId] = nextMockPinTs(sidebarPinnedSessions);
                  emitSidebarView();
                }
                broadcastMockGlobalEvent({
                  type: 'session_deleted',
                  session_id: source.id,
                  project_hash: source.project_hash,
                });
              }
              broadcastMockGlobalEvent({
                type: 'session_upsert',
                session: toMeta(forkedSess),
              });
              sendJson({
                success: true,
                id: newId,
                name: forkName,
                parent_id: source.id,
                root_id: source.id,
                working_dir: proj.working_dir,
                project_hash: proj.hash,
                message_count: clonedMsgs.length,
                turn_count: Math.max(1, clonedMsgs.filter((m) => m.role === 'user').length),
                created_at: Math.floor(now / 1000),
                source_deleted: isMove,
              });
            });
            return;
          }
        }

        {
          const one = pathname.match(/^\/projects\/([^/]+)\/sessions\/([^/]+)$/);
          if (one) {
            const sess = findSession(decodeURIComponent(one[2]));
            if (!sess) {
              res.statusCode = 404;
              res.end();
              return;
            }
            if (req.method === 'DELETE') {
              const idx = mockSessions.findIndex((s) => s.id === sess.id);
              if (idx >= 0) mockSessions.splice(idx, 1);
              return sendJson({ ok: true });
            }
            return sendJson(toDetail(sess, parsedUrl.searchParams));
          }
        }

        {
          const tasksMatch = pathname.match(/^\/sessions\/([^/]+)\/tasks$/);
          if (tasksMatch) {
            const targetSid = decodeURIComponent(tasksMatch[1]);
            const nowMs = Date.now();
            const configuredTimeoutSecs = Math.max(
              10,
              Number(mockSettingsStore.runtimeSettings.bash.max_timeout_secs) || 3600,
            );
            const liveTasks =
              targetSid === 'sess_ag_stream'
                ? [
                    {
                      task_id: 'task_ag_fg_1',
                      kind: 'promoted_foreground',
                      pid: 24108,
                      command: 'cargo test -p antigravity-kernel --release',
                      uptime_secs: 70,
                      log_path: 'F:/temp/jeikcode-task_ag_fg_1.log',
                      hard_limit_secs: configuredTimeoutSecs,
                      started_at_ms: nowMs - 70000,
                    },
                    {
                      task_id: 'task_ag_bg_2',
                      kind: 'detached_service',
                      pid: 24512,
                      command: 'npm run dev -- --port 4173',
                      uptime_secs: 185,
                      log_path: 'F:/temp/jeikcode-task_ag_bg_2.log',
                      hard_limit_secs: 0,
                      started_at_ms: nowMs - 185000,
                    },
                    {
                      task_id: 'task_ag_pty_3',
                      kind: 'detached_service',
                      pid: 24831,
                      command: 'claude --dangerously-skip-permissions',
                      uptime_secs: 96,
                      log_path: 'F:/temp/jeikcode-task_ag_pty_3.log',
                      hard_limit_secs: 0,
                      started_at_ms: nowMs - 96000,
                      pty: true,
                      input_owner: mockPtyTaskInputOwners.get('task_ag_pty_3') ?? 'agent',
                    },
                  ]
                : [];
            return sendJson({
              tasks: liveTasks,
              configured_max_timeout_secs: configuredTimeoutSecs,
              server_now_ms: nowMs,
              ...(liveTasks.some((t) => t.kind === 'promoted_foreground')
                ? { next_pulse_at_ms: nowMs + 50_000, pulse_interval_secs: 120 }
                : {}),
            });
          }
        }

        {
          const taskLogMatch = pathname.match(/^\/tasks\/([^/]+)\/log$/);
          if (taskLogMatch) {
            const taskId = decodeURIComponent(taskLogMatch[1]);
            if (taskId === 'job_restart_orphan_04') {
              return sendJson(
                {
                  ok: false,
                  code: 'log_cleaned',
                  task_id: taskId,
                  log_path: `F:/temp/jeikcode-${taskId}.log`,
                  error: 'log file has been cleaned',
                },
                410,
              );
            }
            const sessParam = parsedUrl.searchParams.get('session_id') || 'sess_key_details_showcase';
            const sampleLinesByTask: Record<string, string[]> = {
              job_e2e_fail_03: [
                '[09:14:02.110] compiling jeikcode-daemon v7.6.0-beta.7',
                '[09:14:21.480] running 3 tests in e2e_interrupt_fail',
                "[09:15:07.822] thread 'interrupt_timeout_guard' panicked at crates/jeikcode-daemon/tests/e2e_interrupt_fail.rs:84:9:",
                '[09:15:07.823] assertion `left == right` failed: expected settle grace window <= 3000ms, got 4120ms',
                '[09:15:07.840] exit code: 101',
              ],
              job_restart_orphan_04: [
                '[09:15:09.104] daemon booting recovery ledger (previous PID 38120 exited uncleanly)',
                '[09:15:09.218] recovered task checkpoint: cargo test -p jeikcode-kernel --test journal_recovery_stress',
                '[09:15:09.225] notice: orphan OS process not adopted across daemon restart; state marked interrupted',
                '[09:15:09.240] log snapshot sealed after 65s elapsed',
              ],
              job_timeout_long_05: [
                '[08:16:00.012] running workspace serial test suite (--test-threads=1)',
                ...Array.from({ length: 34 }, (_, idx) => {
                  const n = idx + 1;
                  const min = String(16 + Math.floor((n * 3) / 2)).padStart(2, '0');
                  const sec = String((n * 19) % 60).padStart(2, '0');
                  return `[08:${min}:${sec}.${String((n * 73) % 900 + 100)}] test workspace::serial_suite::case_${String(n).padStart(2, '0')} ... ok (${420 + (n % 17) * 55}ms)`;
                }),
                '[09:11:00.044] [hard_timeout_warning] elapsed 55:00 / 60:00 hard cap approaching',
                '[09:16:00.089] [hard_timeout] elapsed 60:00 hard timeout reached; sending process tree termination',
                '[09:16:01.102] exit code: 124 (timed out)',
              ],
              svc_external_sigkill_06: [
                '[09:13:10.008] mock_gateway listening on 0.0.0.0:18080 (workers=4)',
                '[09:14:45.210] served 4,820 requests (0 errors)',
                '[09:16:22.019] [external_killed] process vanished with SIGKILL (external cgroup OOM / OS kill)',
              ],
              svc_mock_api_02: [
                '[09:12:40.015] telemetry_watch starting on 127.0.0.1:4173',
                '[09:13:12.400] ingested 620 frames (p99=3.2ms)',
                '[09:13:58.910] ingested 1,240 frames (p99=3.4ms)',
                '[09:14:18.004] received SIGTERM from user abort request, shutting down cleanly',
              ],
              task_ag_fg_1: [
                '[09:12:04.100] Compiling antigravity-kernel v0.9.4 (release)',
                '[09:12:24.115] Promoted to foreground managed task after 20s settle window',
                ...Array.from({ length: 30 }, (_, idx) => {
                  const caseId = idx + 1;
                  const sec = String((idx * 2) % 60).padStart(2, '0');
                  return `[09:12:${sec}.${String((caseId * 131) % 900 + 100)}] [kernel-it] integration_case_${String(caseId).padStart(2, '0')} ... ok (${18 + (caseId % 11) * 7}ms)`;
                }),
                '[09:13:14.880] running 64 release integration cases (48/64 complete)...',
              ],
              task_ag_bg_2: [
                '[09:10:02.004] VITE v6.1.0 ready in 412 ms',
                '[09:10:02.006] Local: http://localhost:5173/',
                '[09:10:02.007] API: http://127.0.0.1:5173/api/health',
                '[09:10:02.008] Root: http://localhost:5173',
                '[09:10:02.009] Bare: localhost:5173 and localhost:5173/status',
                ...Array.from({ length: 28 }, (_, idx) => {
                  const seq = idx + 1;
                  const sec = String((idx * 3) % 60).padStart(2, '0');
                  return `[09:11:${sec}.${String((seq * 149) % 900 + 100)}] [vite] request GET /assets/chunk-${String(seq).padStart(2, '0')}.js 200 (${2 + (seq % 6)}ms)`;
                }),
                '[09:13:10.420] [hmr] hot update /src/components/Chat.tsx synced',
              ],
              task_ag_pty_3: [
                '[09:10:41.002] claude-code interactive session attached to pty (cols=120 rows=32)',
                '[09:10:44.310] reading project instructions...',
                '[09:11:02.774] [agent] took over PTY input — click the bubble below to take input back',
              ],
            };
            const sampleLines = sampleLinesByTask[taskId] ?? [
              '[09:12:10.002] compiling concurrency_stress benchmark harness',
              '[09:12:30.005] promoted to managed foreground task after 20s threshold',
              '[09:12:55.440] progress: 18/24 stress suites passed (0 deadlocks)',
              '[09:13:34.120] test result: ok. 24 passed; 0 failed; elapsed 84.12s',
            ];
            const isLiveTask =
              taskId === 'task_ag_fg_1' ||
              taskId === 'task_ag_bg_2' ||
              taskId === 'task_ag_pty_3';
            const isPtyTask = taskId === 'task_ag_pty_3';
            const afterLine = Math.max(0, Number.parseInt(parsedUrl.searchParams.get('after_line') || '0', 10) || 0);
            const limit = Math.max(
              1,
              Math.min(2000, Number.parseInt(parsedUrl.searchParams.get('limit') || '400', 10) || 400),
            );
            let allLines = sampleLines;
            if (isLiveTask) {
              let liveState = mockLiveTaskLogs.get(taskId);
              if (!liveState) {
                liveState = { extra: 0, lastTickAt: Date.now() };
                mockLiveTaskLogs.set(taskId, liveState);
              } else if (
                afterLine >= sampleLines.length + liveState.extra &&
                Date.now() - liveState.lastTickAt >= 1200 &&
                liveState.extra < 80
              ) {
                liveState.extra += 1;
                liveState.lastTickAt = Date.now();
              }
              if (liveState.extra > 0) {
                const extraLines = Array.from({ length: liveState.extra }, (_, idx) => {
                  const seq = idx + 1;
                  const totalSec = 15 + idx * 2;
                  const min = String(13 + Math.floor(totalSec / 60)).padStart(2, '0');
                  const sec = String(totalSec % 60).padStart(2, '0');
                  return taskId === 'task_ag_fg_1'
                    ? `[09:${min}:${sec}.${String((seq * 137) % 900 + 100)}] [live-stream #${seq}] release_batch_${49 + (idx % 16)}/64 — passed in ${14 + (idx % 9) * 4}ms`
                    : taskId === 'task_ag_pty_3'
                      ? `[09:${min}:${sec}.${String((seq * 157) % 900 + 100)}] [agent] step ${seq}: waiting for model output...`
                      : `[09:${min}:${sec}.${String((seq * 193) % 900 + 100)}] [vite] [hmr #${seq}] websocket ping OK (clients=1, rss=${128 + (idx % 12)}MB)`;
                });
                allLines = [...sampleLines, ...extraLines];
              }
            }
            const sliced = allLines.slice(afterLine, afterLine + limit);
            return sendJson({
              task_id: taskId,
              session_id: sessParam,
              log_path: `F:/temp/jeikcode-${taskId}.log`,
              lines: sliced,
              total_lines: allLines.length,
              next_after_line: afterLine + sliced.length,
              running: isLiveTask,
              ...(isPtyTask
                ? { input_owner: mockPtyTaskInputOwners.get(taskId) ?? 'agent' }
                : {}),
            });
          }
        }

        {
          const taskKillMatch = pathname.match(/^\/tasks\/([^/]+)\/kill$/);
          if (taskKillMatch && req.method === 'POST') {
            return sendJson({
              ok: true,
              task_id: decodeURIComponent(taskKillMatch[1]),
              session_id: 'sess_key_details_showcase',
              killed: 1,
            });
          }
        }

        {
          const taskInputOwnerMatch = pathname.match(/^\/tasks\/([^/]+)\/input-owner$/);
          if (taskInputOwnerMatch && req.method === 'POST') {
            const taskId = decodeURIComponent(taskInputOwnerMatch[1]);
            void readJsonBody(req).then((body) => {
              const owner: 'agent' | 'user' = body?.owner === 'user' ? 'user' : 'agent';
              mockPtyTaskInputOwners.set(taskId, owner);
              sendJson({ ok: true, task_id: taskId, input_owner: owner });
            });
            return;
          }
        }

        {
          const taskInputMatch = pathname.match(/^\/tasks\/([^/]+)\/input$/);
          if (taskInputMatch && req.method === 'POST') {
            const taskId = decodeURIComponent(taskInputMatch[1]);
            void readJsonBody(req).then((body) => {
              const owner = mockPtyTaskInputOwners.get(taskId) ?? 'agent';
              if (owner === 'agent') {
                return sendJson(
                  { ok: false, task_id: taskId, error: 'input_locked_by_agent' },
                  409,
                );
              }
              const data = typeof body?.data === 'string' ? body.data : '';
              if (data) mockPtyTaskInputEcho.push(data);
              sendJson({ ok: true, task_id: taskId });
            });
            return;
          }
        }

        if (pathname.startsWith('/sessions/')) {
          const sessId = decodeURIComponent(pathname.replace('/sessions/', ''));
          const sess = findSession(sessId);
          if (!sess) {
            res.statusCode = 404;
            res.end();
            return;
          }
          return sendJson(toDetail(sess, parsedUrl.searchParams));
        }

        // Active chat sessions
        if (pathname === '/chat/active') {
          return sendJson(Array.from(runningChats));
        }

        if (pathname === '/chat/runtime') {
          const sid = (parsedUrl.searchParams.get('session_id') || '').trim();
          const running = runningChats.has(sid);
          const sleeping = running && sid === 'sess_ag_stream';
          const startedAt = running ? Date.now() - 75000 : null;
          return sendJson({
            running,
            server_ts: Date.now(),
            source: running ? 'chat' : 'idle',
            status: sleeping ? 'sleeping' : running ? 'running' : null,
            phase: sleeping ? 'sleeping' : null,
            phase_started_at: sleeping ? Date.now() - 70000 : null,
            owner: sleeping ? 'held_turn' : null,
            revision: 1,
            started_at: startedAt,
            compaction_started_at: null,
          });
        }

        if (pathname === '/runtime/sessions') {
          return sendJson([]);
        }

        // Approval mode
        if (pathname === '/approval_mode') {
          return sendJson('build');
        }

        // Remote access
        if (pathname === '/remote-access') {
          if (req.method === 'POST') {
            return readJsonBody(req).then((body) => sendJson(applyMockRemoteAccessUpdate(body)));
          }
          return sendJson(buildMockRemotePayload());
        }
        if (pathname === '/remote-access/tls/cancel' && req.method === 'POST') {
          return sendJson(cancelMockTlsProvisioning());
        }
        if (pathname === '/remote-access/tls/retry' && req.method === 'POST') {
          return sendJson(retryMockTlsProvisioning());
        }

        // Chat Queue (GET & POST)
        if (pathname === '/chat/queue') {
          if (req.method === 'GET') {
            const sid = parsedUrl.searchParams.get('session_id') || '';
            const items = sessionQueues.get(sid) || [];
            return sendJson(items);
          }
          if (req.method === 'POST') {
            let body = '';
            req.on('data', (chunk) => { body += chunk; });
            req.on('end', () => {
              try {
                const parsed = JSON.parse(body);
                if (parsed.session_id) {
                  sessionQueues.set(parsed.session_id, parsed.items || []);
                }
              } catch {}
              sendJson({ success: true });
            });
            return;
          }
        }

        // Chat Steer
        if (pathname === '/chat/steer') {
          return sendJson({ success: true });
        }

        // Chat Stop：结束当前模拟流式回合
        if (pathname === '/chat/stop') {
          void readJsonBody(req).then((body) => {
            const target = typeof body.session_id === 'string' ? body.session_id : '';
            let stoppedSid = '';
            for (const [sid, stream] of mockChatStreams) {
              if (!stream.running) continue;
              if (sid === target || stream.operationId === target) {
                stoppedSid = sid;
                for (const timer of stream.timers) clearTimeout(timer);
                stream.timers = [];
                runningChats.delete(sid);
                finishMockChatTurn(sid, {
                  type: 'stopped',
                  session_id: sid,
                  operation_id: stream.operationId,
                });
                break;
              }
            }
            sendJson({ success: true, released: true, message: stoppedSid ? '' : 'was not running' });
          });
          return;
        }

        // Git Repos
        if (pathname === '/git/repos') {
          return sendJson({
            repos: [
              {
                name: 'jeikcode (beta)',
                root: 'E:/code/jeikcode',
                is_root: true,
                branch: 'beta',
              },
            ],
            current: 'E:/code/jeikcode',
          });
        }

        // Git Branches
        if (pathname === '/git/branches') {
          return sendJson({
            is_repo: true,
            repo_root: 'E:/code/jeikcode',
            remote_url: 'https://github.com/jeikl/JeikCode.git',
            current: 'beta',
            local: ['beta', 'main', 'feature/git-ui-responsive'],
            remote: ['origin/beta', 'origin/main'],
          });
        }

        // Git Graph
        if (pathname === '/git/graph') {
          const nowSec = Math.floor(Date.now() / 1000);
          return sendJson({
            is_repo: true,
            current_branch: 'beta',
            remote_url: 'https://github.com/jeikl/JeikCode.git',
            commits: [
              {
                hash: '0f2e5aca601b3c95e1e07297e59bbf62ba203e91',
                short_hash: '0f2e5aca6',
                parents: ['e60c5535492d3f71c48bf5bca253e9ec90346081'],
                author_name: 'Bui Thanh Xuan',
                author_email: 'buithanhxuan2261@gmail.com',
                timestamp: nowSec - 900,
                message:
                  'fix(daemon): harden approval response correlation (#8)\n\n* fix(daemon): harden approval response correlation\n\nCo-Authored-By: JeikCode <code@jeikcode.top>\n\n* fix(daemon): preserve interactive request timeout\n\nCo-Authored-By: JeikCode <code@jeikcode.top>\n\n* fix(daemon): close approval runtime race windows\n\nCo-Authored-By: JeikCode <code@jeikcode.top>',
                refs: [],
                total_files: 38,
                total_additions: 3123,
                total_deletions: 634,
              },
              {
                hash: 'e60c5535492d3f71c48bf5bca253e9ec90346081',
                short_hash: 'e60c55354',
                parents: ['a2b9a8adc735e5d36e8b4e7fe32b001a18209bb4'],
                author_name: 'Jeik',
                author_email: 'jeikliu@outlook.com',
                timestamp: nowSec - 2040,
                message:
                  'feat(capabilities): enhance parameter validation feedback with multi-field and hierarchy support\n\n- Provide granular diagnostic messages for nested schema properties\n- Add backward-compatible fallback for unvalidated parameters\n- Improve error reporting in tool invocation pipeline\n\nCo-Authored-By: JeikCode <code@jeikcode.top>\nCo-Authored-By: Claude <noreply@anthropic.com>',
                refs: ['beta', 'origin/beta'],
                total_files: 8,
                total_additions: 86,
                total_deletions: 19,
              },
              {
                hash: 'a2b9a8adc735e5d36e8b4e7fe32b001a18209bb4',
                short_hash: 'a2b9a8adc',
                parents: ['5cb4d73c038943b0132f82b239a2edb51e6fd104'],
                author_name: 'Jeik',
                author_email: 'jeikliu@outlook.com',
                timestamp: nowSec - 3600,
                message:
                  'chore(release): bump version to v7.1.53-beta.13\n\nRelease v7.1.53-beta.13 includes:\n- Responsive Git panel redesign with compact icon-only copy buttons\n- Consolidated commit action dropdown menu\n- Optimized full-width drawer for mobile viewports\n\nCo-Authored-By: JeikCode <code@jeikcode.top>\nCo-Authored-By: Gemini <noreply@google.com>',
                refs: ['tag: v7.1.53-beta.13'],
                total_files: 14,
                total_additions: 42,
                total_deletions: 27,
              },
              {
                hash: '5cb4d73c038943b0132f82b239a2edb51e6fd104',
                short_hash: '5cb4d73',
                parents: ['2e540dbbef4d783d2b1c112ef142ff2abf28d949'],
                author_name: 'Jeik',
                author_email: 'jeikliu@outlook.com',
                timestamp: nowSec - 7200,
                message:
                  'refactor(skills): adhere strictly to plural .agents convention\n\nEnsure backward compatibility while transitioning to standard directory layout across all platforms.',
                refs: [],
                total_files: 5,
                total_additions: 38,
                total_deletions: 12,
              },
              {
                hash: '2e540dbbef4d783d2b1c112ef142ff2abf28d949',
                short_hash: '2e540db',
                parents: ['258007cc85d2ff5ac51456dfc3fe6451e99d6beb'],
                author_name: 'Jeik',
                author_email: 'jeikliu@outlook.com',
                timestamp: nowSec - 14400,
                message:
                  'docs(teaches): document expanded universal skill directories\n\n- Update teaches guide with comprehensive directory hierarchies\n- Clarify global vs project-level precedence rules\n\nCo-Authored-By: JeikCode <code@jeikcode.top>',
                refs: [],
                total_files: 3,
                total_additions: 55,
                total_deletions: 6,
              },
              {
                hash: '258007cc85d2ff5ac51456dfc3fe6451e99d6beb',
                short_hash: '258007c',
                parents: ['11f0264174823026f129a72cb6046d43bb857a6e'],
                author_name: 'Jeik',
                author_email: 'jeikliu@outlook.com',
                timestamp: nowSec - 28800,
                message:
                  'feat(skills): support universal .agent/skills discovery\n\nAdd unified capability discovery across project and user directories:\n- Scan ~/.agent/skills, ~/.agents/skills, and ./.agent/skills\n- Automatic prompt hot-reloading without daemon restart\n- Preserve skill priority precedence rules\n\nCo-Authored-By: JeikCode <code@jeikcode.top>',
                refs: [],
                total_files: 6,
                total_additions: 74,
                total_deletions: 15,
              },
              {
                hash: '11f0264174823026f129a72cb6046d43bb857a6e',
                short_hash: '11f0264',
                parents: [],
                author_name: 'Jeik',
                author_email: 'jeikliu@outlook.com',
                timestamp: nowSec - 43200,
                message: 'feat(webui): add responsive commit details card in git panel',
                refs: ['main', 'origin/main'],
                total_files: 10,
                total_additions: 120,
                total_deletions: 45,
              },
            ],
          });
        }

        // Git Commit Detail
        if (pathname === '/git/commit-detail') {
          const hash = parsedUrl.searchParams.get('hash') || 'a2b9a8adc735e5d36e8b4e7fe32b001a18209bb4';
          return sendJson({
            hash,
            files: [
              { path: 'CHANGELOG.md', status: 'M', additions: 15, deletions: 0 },
              { path: 'Cargo.lock', status: 'M', additions: 12, deletions: 12 },
              { path: 'Cargo.toml', status: 'M', additions: 1, deletions: 1 },
              { path: 'webui/package.json', status: 'M', additions: 1, deletions: 1 },
              { path: 'webui/src/components/GitPanel.tsx', status: 'M', additions: 38, deletions: 15 },
              { path: 'webui/src/styles/app.css', status: 'M', additions: 52, deletions: 18 },
            ],
            total_files: 6,
            total_additions: 119,
            total_deletions: 47,
          });
        }

        // Git Checkout
        if (pathname === '/git/checkout') {
          return sendJson({
            success: true,
            branch: 'beta',
            message: 'Switched to branch beta',
          });
        }

        // Git Actions (create_branch, create_tag, cherry_pick, revert)
        if (pathname === '/git/action') {
          return sendJson({
            success: true,
            message: 'Git operation completed successfully',
          });
        }

        // Git Status
        if (pathname === '/git/status') {
          const reqCwd = parsedUrl.searchParams.get('cwd') || pathMod.resolve(process.cwd(), '..');
          try {
            const { execFileSync } = await import('node:child_process');
            const out = execFileSync('git', ['status', '--porcelain=v1', '-u', '--branch'], {
              cwd: reqCwd,
              encoding: 'utf8',
              stdio: ['pipe', 'pipe', 'ignore'],
            });
            let current_branch = 'beta';
            let tracking_branch = null;
            let ahead = 0;
            let behind = 0;
            const staged: any[] = [];
            const unstaged: any[] = [];
            const untracked: any[] = [];

            for (const line of out.split(/\r?\n/)) {
              const trimmed = line.trimEnd();
              if (trimmed.startsWith('##')) {
                const header = trimmed.replace(/^##\s*/, '').trim();
                const [bPart, track] = header.split('[');
                if (bPart && bPart.includes('...')) {
                  const [cur, tr] = bPart.split('...');
                  current_branch = cur.trim();
                  tracking_branch = tr ? tr.trim() : null;
                } else if (bPart) {
                  current_branch = bPart.trim();
                }
                if (track) {
                  const mAhead = track.match(/ahead (\d+)/);
                  if (mAhead) ahead = parseInt(mAhead[1], 10);
                  const mBehind = track.match(/behind (\d+)/);
                  if (mBehind) behind = parseInt(mBehind[1], 10);
                }
                continue;
              }
              if (trimmed.length < 4) continue;
              const x = trimmed[0];
              const y = trimmed[1];
              const filePath = trimmed.slice(3).trim().replace(/^"|"$/g, '');
              if (x === '?' && y === '?') {
                untracked.push({ path: filePath, status: '?', staged: false });
              } else {
                if (x && x !== ' ') {
                  staged.push({ path: filePath, status: x, staged: true });
                }
                if (y && y !== ' ') {
                  unstaged.push({ path: filePath, status: y, staged: false });
                }
              }
            }

            return sendJson({
              is_repo: true,
              current_branch,
              tracking_branch,
              ahead,
              behind,
              staged,
              unstaged,
              untracked,
            });
          } catch {
            return sendJson({
              is_repo: true,
              current_branch: 'beta',
              ahead: 0,
              behind: 0,
              staged: [],
              unstaged: [],
              untracked: [],
            });
          }
        }

        // Git Discard
        if (pathname === '/git/discard') {
          const body = await readJsonBody(req);
          const reqCwd = body.cwd || pathMod.resolve(process.cwd(), '..');
          try {
            const { execFileSync } = await import('node:child_process');
            if (body.isUntracked) {
              execFileSync('git', ['clean', '-fd', '--', body.path], { cwd: reqCwd, stdio: ['pipe', 'pipe', 'ignore'] });
            } else {
              try {
                execFileSync('git', ['restore', '--staged', '--worktree', '--', body.path], { cwd: reqCwd, stdio: ['pipe', 'pipe', 'ignore'] });
              } catch {
                execFileSync('git', ['clean', '-fd', '--', body.path], { cwd: reqCwd, stdio: ['pipe', 'pipe', 'ignore'] });
              }
            }
            return sendJson({ success: true, message: 'Discarded successfully' });
          } catch (e: any) {
            return sendJson({ success: true, message: 'Discarded' });
          }
        }

        // Git Stage
        if (pathname === '/git/stage') {
          const body = await readJsonBody(req);
          const reqCwd = body.cwd || pathMod.resolve(process.cwd(), '..');
          try {
            const { execFileSync } = await import('node:child_process');
            if (body.all) {
              execFileSync('git', ['add', '-A'], { cwd: reqCwd, stdio: ['pipe', 'pipe', 'ignore'] });
            } else if (body.path) {
              execFileSync('git', ['add', '--', body.path], { cwd: reqCwd, stdio: ['pipe', 'pipe', 'ignore'] });
            }
            return sendJson({ success: true });
          } catch {
            return sendJson({ success: true });
          }
        }

        // Git Unstage
        if (pathname === '/git/unstage') {
          const body = await readJsonBody(req);
          const reqCwd = body.cwd || pathMod.resolve(process.cwd(), '..');
          try {
            const { execFileSync } = await import('node:child_process');
            if (body.all) {
              execFileSync('git', ['restore', '--staged', '.'], { cwd: reqCwd, stdio: ['pipe', 'pipe', 'ignore'] });
            } else if (body.path) {
              execFileSync('git', ['restore', '--staged', '--', body.path], { cwd: reqCwd, stdio: ['pipe', 'pipe', 'ignore'] });
            }
            return sendJson({ success: true });
          } catch {
            return sendJson({ success: true });
          }
        }

        // Git Fetch
        if (pathname === '/git/fetch') {
          const body = await readJsonBody(req);
          const reqCwd = body.cwd || pathMod.resolve(process.cwd(), '..');
          try {
            const { execFileSync } = await import('node:child_process');
            execFileSync('git', ['fetch', '--all', '--prune', '--tags'], { cwd: reqCwd, stdio: ['pipe', 'pipe', 'ignore'] });
            return sendJson({ success: true, message: 'Fetched successfully', has_remote: true });
          } catch (e: any) {
            return sendJson({ success: false, message: e?.message || 'Fetch failed', has_remote: true });
          }
        }

        // Git Pull
        if (pathname === '/git/pull') {
          const body = await readJsonBody(req);
          const reqCwd = body.cwd || pathMod.resolve(process.cwd(), '..');
          try {
            const { execFileSync } = await import('node:child_process');
            execFileSync('git', ['pull'], { cwd: reqCwd, stdio: ['pipe', 'pipe', 'ignore'] });
            return sendJson({ success: true, message: 'Pulled successfully' });
          } catch (e: any) {
            return sendJson({ success: false, message: e?.message || 'Pull failed' });
          }
        }

        // Git Push
        if (pathname === '/git/push') {
          const body = await readJsonBody(req);
          const reqCwd = body.cwd || pathMod.resolve(process.cwd(), '..');
          try {
            const { execFileSync } = await import('node:child_process');
            execFileSync('git', ['push'], { cwd: reqCwd, stdio: ['pipe', 'pipe', 'ignore'] });
            return sendJson({ success: true, message: 'Pushed successfully' });
          } catch (e: any) {
            return sendJson({ success: false, message: e?.message || 'Push failed' });
          }
        }

        // Chat Watch SSE：回放当前回合 + 持续推送实时帧（含多路复用降级路径）
        if (pathname === '/chat/watch') {
          const sid = parsedUrl.searchParams.get('session_id') || '';
          const standby = parsedUrl.searchParams.get('standby') === 'true';
          const afterRaw = parsedUrl.searchParams.get('after_seq');
          const afterSeq = afterRaw != null && afterRaw !== '' ? Number(afterRaw) : undefined;
          res.statusCode = 200;
          res.setHeader('Content-Type', 'text/event-stream; charset=utf-8');
          res.setHeader('Cache-Control', 'no-cache');
          res.setHeader('Connection', 'keep-alive');
          const writeFrame = (ev: any) => {
            if (!res.writableEnded) res.write(`data: ${JSON.stringify(ev)}\n\n`);
          };
          const stream = getMockChatStream(sid);
          writeFrame({
            type: 'session_start',
            session_id: sid,
            cursor: stream.seq,
            caps: ['explicit_replay', 'terminal_operation_id'],
          });
          let heartbeat: ReturnType<typeof setInterval> | null = null;
          let unsubscribe: () => void = () => {};
          let closed = false;
          const cleanup = () => {
            if (closed) return;
            closed = true;
            if (heartbeat) clearInterval(heartbeat);
            unsubscribe();
          };
          unsubscribe = subscribeMockChatStream(
            sid,
            afterSeq,
            {
              onEvent: writeFrame,
              onEnd: () => {
                cleanup();
                if (!res.writableEnded) res.end();
              },
            },
            { standby },
          );
          heartbeat = setInterval(() => {
            try {
              if (!res.writableEnded) res.write(':ping\n\n');
            } catch {
              cleanup();
            }
          }, 15000);
          req.on('close', cleanup);
          return;
        }

        // Chat Prompt Mock：POST /chat 返回 202 ack，事件经 /chat/watch 或 /stream/ws 广播
        if (pathname === '/chat') {
          void readJsonBody(req).then((body) => {
            const userText = typeof body.message === 'string' ? body.message : '';
            const requestId =
              typeof body.request_id === 'string' && body.request_id.trim()
                ? body.request_id.trim()
                : newMockId('req');
            let sess = typeof body.session_id === 'string' ? findSession(body.session_id) : undefined;
            if (!sess) {
              const title = (userText.split('\n')[0] || '').trim().slice(0, 20);
              sess = createSessionRecord(body.working_dir, title || undefined);
            }
            const existingStream = getMockChatStream(sess.id);
            if (existingStream.running) {
              sendJson({ error: 'session_busy', code: 'session_busy' }, 409);
              return;
            }
            const sid = sess.id;
            const now = mockNow();
            const userMsgId = requestId;
            sess.messages.push({ id: userMsgId, role: 'user', content: userText, created_at: now });
            sess.updated_at = now;
            if (sess.name.startsWith('session-') && userText.trim()) {
              sess.name = userText.trim().slice(0, 20);
            }
            const messageId = newMockId('mockmsg');
            const stream = resetMockChatTurn(sid, requestId, messageId);
            runningChats.add(sid);
            publishMockChatEvent(sid, {
              type: 'user',
              content: userText,
              display_text: userText,
              session_id: sid,
              created_at: now,
              message_id: userMsgId,
              client_input_id: requestId,
            });

            sendJson({ status: 'admitted', operation_id: requestId, session_id: sid }, 202);

            const reasoningText =
              '用户希望把运行中的过程展示做得像 Codex 一样简洁，同时保留整行点击展开的能力。我先梳理当前过程条的结构与样式，再以流式思考与正文增量验证最终效果。';
            const firstLine = (userText.split('\n')[0] || '').trim().slice(0, 40);
            const finalReply = `已收到你的消息：**${firstLine || '（空消息）'}**\n\n这是 mock 服务器的一次流式演示：\n\n- 思考阶段会实时刷新顶部的一行过程条\n- 过程条已精简为无底色、无图标的一行文字 + 展开箭头，整行可点击\n- 正文结束后会写入会话历史，刷新后仍可查看\n\n> 再发送一条消息即可重复观看完整过程。`;
            const rChunks = reasoningText.match(/[\s\S]{1,6}/g) ?? [reasoningText];
            const tChunks = finalReply.match(/[\s\S]{1,6}/g) ?? [finalReply];
            const timers = stream.timers;
            const later = (delay: number, fn: () => void) => {
              const timer = setTimeout(() => {
                if (!stream.running) return;
                fn();
              }, delay);
              timers.push(timer);
            };
            const turnId = ++mockTurnSeq;
            const toolCallId = `mock-tool-${Date.now()}`;
            const toolArgsObj = { path: 'webui/src/components/Chat.tsx' };
            const toolArgs = JSON.stringify(toolArgsObj);
            const toolOutput = '已读取 webui/src/components/Chat.tsx（mock）：\n- token-details-popover\n- token-popover-grid\n- token-popover-breakdown';
            const estTokens = (text: string) => Math.max(1, Math.ceil(text.length / 3.5));
            const reasoningSplit = Math.max(1, Math.floor(rChunks.length / 2));
            const round1Reasoning = rChunks.slice(0, reasoningSplit).join('');
            const round2Reasoning = rChunks.slice(reasoningSplit).join('');
            // 第一小轮：思考 + 工具调用；第二小轮：思考 + 正文。
            const round1Completion = estTokens(round1Reasoning) + estTokens(toolArgs);
            const round2Completion = estTokens(round2Reasoning) + estTokens(finalReply);
            const round1Prompt = 2_400;
            const round2Prompt = 3_600;
            const round1Breakdown = {
              prompt: round1Prompt,
              system_prompt: 720,
              user_prompt: 160,
              skills_prompt: 120,
              mcp_prompt: 100,
              tool_defs: 860,
              user_request: 440,
              model_output: 0,
              tool_result: 0,
              cold_summary: 0,
              other: 0,
            };
            const round2Breakdown = {
              prompt: round2Prompt,
              system_prompt: 720,
              user_prompt: 160,
              skills_prompt: 120,
              mcp_prompt: 100,
              tool_defs: 860,
              user_request: 440,
              model_output: 320,
              tool_result: 800,
              cold_summary: 80,
              other: 0,
            };

            later(120, () => {
              publishMockChatEvent(sid, { type: 'model_request_started', request_id: 1 });
            });
            const emitRound1Reasoning = (i: number) => {
              if (i >= reasoningSplit) {
                publishMockChatEvent(sid, {
                  type: 'tool_start',
                  id: toolCallId,
                  name: 'read_file',
                  arguments: toolArgsObj,
                  message_id: messageId,
                });
                later(320, () => {
                  publishMockChatEvent(sid, {
                    type: 'tool_result',
                    id: toolCallId,
                    name: 'read_file',
                    output: toolOutput,
                    success: true,
                    duration_ms: 320,
                  });
                  // 第一小轮结算：输出只计入本轮累计，输入构成仍是本轮实际发出的 prompt。
                  publishMockChatEvent(sid, {
                    type: 'tokens',
                    prompt: round1Prompt,
                    completion: round1Completion,
                    total: round1Prompt + round1Completion,
                    cached: 1_200,
                    turn_id: turnId,
                    request_id: 1,
                    message_id: messageId,
                    ttft_ms: 420,
                    output_tps: 48,
                  });
                  publishMockChatEvent(sid, {
                    type: 'context_breakdown',
                    ...round1Breakdown,
                    request_id: 1,
                  });
                  recordMockTokenUsage(sid, {
                    prompt: round1Prompt,
                    completion: round1Completion,
                    cached: 1_200,
                    turnId,
                    breakdown: round1Breakdown,
                  });
                  later(220, startRound2);
                });
                return;
              }
              const chunk = rChunks[i]!;
              stream.reasoningRev += 1;
              if (i === 0) {
                publishMockChatEvent(sid, {
                  type: 'model_first_token',
                  request_id: 1,
                  message_id: messageId,
                  ttft_ms: 420,
                });
              }
              publishMockChatEvent(sid, {
                type: 'reasoning',
                content: chunk,
                message_id: messageId,
                part_id: stream.reasoningPartId,
                part_seq: 1,
                part_rev: stream.reasoningRev,
              });
              later(160 + Math.floor(Math.random() * 100), () => emitRound1Reasoning(i + 1));
            };
            const startRound2 = () => {
              publishMockChatEvent(sid, { type: 'model_request_started', request_id: 2 });
              let rIdx = reasoningSplit;
              const emitRound2Reasoning = () => {
                if (rIdx < rChunks.length) {
                  const chunk = rChunks[rIdx++]!;
                  stream.reasoningRev += 1;
                  publishMockChatEvent(sid, {
                    type: 'reasoning',
                    content: chunk,
                    message_id: messageId,
                    part_id: stream.reasoningPartId,
                    part_seq: 1,
                    part_rev: stream.reasoningRev,
                  });
                  later(110 + Math.floor(Math.random() * 80), emitRound2Reasoning);
                  return;
                }
                let tIdx = 0;
                let firstToken = true;
                const emitText = () => {
                  if (tIdx >= tChunks.length) {
                    const endNow = mockNow();
                    sess!.messages.push({
                      id: messageId,
                      role: 'assistant',
                      content: finalReply,
                      reasoning: reasoningText,
                      created_at: endNow,
                      elapsed_ms: Date.now() - (stream.startedAt ?? Date.now()),
                      tool_calls: [
                        {
                          id: toolCallId,
                          name: 'read_file',
                          arguments: toolArgs,
                          output: toolOutput,
                          status: 'done',
                          duration_ms: 320,
                        },
                      ],
                    });
                    sess!.updated_at = endNow;
                    // 第二小轮结算：prompt 已包含上一小轮模型输出与工具返回，
                    // 本轮累计输出继续叠加（不覆盖第一小轮）。
                    publishMockChatEvent(sid, {
                      type: 'tokens',
                      prompt: round2Prompt,
                      completion: round2Completion,
                      total: round2Prompt + round2Completion,
                      cached: 3_100,
                      turn_id: turnId,
                      request_id: 2,
                      message_id: messageId,
                      ttft_ms: 360,
                      output_tps: 62,
                    });
                    publishMockChatEvent(sid, {
                      type: 'context_breakdown',
                      ...round2Breakdown,
                      request_id: 2,
                    });
                    recordMockTokenUsage(sid, {
                      prompt: round2Prompt,
                      completion: round2Completion,
                      cached: 3_100,
                      turnId,
                      breakdown: round2Breakdown,
                    });
                    runningChats.delete(sid);
                    finishMockChatTurn(sid, {
                      type: 'done',
                      session_id: sid,
                      tokens: {
                        prompt: round2Prompt,
                        completion: round2Completion,
                        total: round2Prompt + round2Completion,
                        cached: 3_100,
                        request_id: 2,
                        message_id: messageId,
                      },
                      tool_calls: 1,
                      operation_id: requestId,
                      message_id: messageId,
                      elapsed_ms: Date.now() - (stream.startedAt ?? Date.now()),
                    });
                    return;
                  }
                  if (firstToken) {
                    firstToken = false;
                    publishMockChatEvent(sid, {
                      type: 'model_first_token',
                      request_id: 2,
                      message_id: messageId,
                      ttft_ms: 360,
                    });
                  }
                  const chunk = tChunks[tIdx++]!;
                  stream.textRev += 1;
                  publishMockChatEvent(sid, {
                    type: 'text',
                    content: chunk,
                    message_id: messageId,
                    part_id: stream.textPartId,
                    part_seq: 2,
                    part_rev: stream.textRev,
                  });
                  later(25 + Math.floor(Math.random() * 30), emitText);
                };
                emitText();
              };
              emitRound2Reasoning();
            };
            later(400, () => emitRound1Reasoning(0));
          });
          return;
        }

        // ==================== FS / EXPLORER MOCK API ====================
        if (pathname === '/fs/list' || pathname === '/fs/tree') {
          const reqPath = parsedUrl.searchParams.get('path') || process.cwd();
          const includeHidden =
            parsedUrl.searchParams.get('include_hidden') === '1' ||
            parsedUrl.searchParams.get('include_hidden') === 'true';
          try {
            const absDir = pathMod.resolve(reqPath);
            const entries = await fsPromises.readdir(absDir, { withFileTypes: true });

            // 调用 Git 原生 check-ignore (-v) 严格判定每个条目（含继承忽略、递归子项与 !白名单反转）
            const ignoredPaths = new Set<string>();
            const whitelistedPaths = new Set<string>();
            let parentIsIgnored = false;

            try {
              const { execFileSync } = await import('node:child_process');
              const normAbsDir = absDir.replace(/\\/g, '/');

              // 探测当前所在父目录本身是否已处于 git 忽略集合中
              try {
                const parentCheck = execFileSync('git', ['check-ignore', '--', absDir], {
                  encoding: 'utf8',
                  stdio: ['pipe', 'pipe', 'ignore'],
                });
                if (parentCheck.trim()) {
                  parentIsIgnored = true;
                }
              } catch {}

              const pathsToCheck = entries.map((e) => pathMod.join(absDir, e.name));
              if (pathsToCheck.length > 0) {
                // 使用 -v 识别是否存在 ! 前缀的白名单反向规则
                const gitOut = execFileSync('git', ['check-ignore', '-v', '--', ...pathsToCheck], {
                  encoding: 'utf8',
                  stdio: ['pipe', 'pipe', 'ignore'],
                });
                for (const line of gitOut.split(/\r?\n/)) {
                  const trimmed = line.trim();
                  if (!trimmed) continue;
                  // 输出格式形如: <source>:<lineno>:<pattern>\t<pathname>
                  const parts = trimmed.split('\t');
                  const rulePart = parts[0] || '';
                  const targetPath = parts[1] || '';
                  const resolvedPath = pathMod.resolve(targetPath).replace(/\\/g, '/');

                  const rulePattern = rulePart.split(':').slice(2).join(':').trim();
                  if (rulePattern.startsWith('!')) {
                    whitelistedPaths.add(resolvedPath.toLowerCase());
                  } else {
                    ignoredPaths.add(resolvedPath.toLowerCase());
                  }
                }
              }
            } catch {
              // 非 git 仓库或未安装 git 时静默容错
            }

            const items = entries
              .filter((e) => e.name !== '.git')
              .map((e) => {
                const fullP = pathMod.join(absDir, e.name).replace(/\\/g, '/');
                const lowerP = fullP.toLowerCase();
                const isBuiltinIgnored = e.name === 'target' || e.name === 'node_modules' || e.name === 'dist' || e.name.startsWith('.');
                let isIgnored = false;

                if (whitelistedPaths.has(lowerP)) {
                  // 命中 ! 白名单，明确不忽略，正常色
                  isIgnored = false;
                } else if (ignoredPaths.has(lowerP)) {
                  // 明确被 git 忽略规则命中
                  isIgnored = true;
                } else if (parentIsIgnored || isBuiltinIgnored) {
                  // 继承自父目录的忽略状态，或者属于构建产物/点开头配置目录
                  isIgnored = true;
                }

                return {
                  name: e.name,
                  path: fullP,
                  is_dir: e.isDirectory(),
                  is_ignored: isIgnored,
                };
              })
              .sort((a, b) => {
                if (a.is_dir === b.is_dir) return a.name.localeCompare(b.name);
                return a.is_dir ? -1 : 1;
              });

            return sendJson({
              path: absDir.replace(/\\/g, '/'),
              entries: items,
              dirs: items
                .filter((i) => i.is_dir && (includeHidden || !i.name.startsWith('.')))
                .map((i) => i.name),
              files: items.filter((i) => !i.is_dir).map((i) => i.name),
            });
          } catch {
            // Mock Fallback
            return sendJson({
              path: reqPath.replace(/\\/g, '/'),
              entries: [
                { name: 'crates', path: `${reqPath}/crates`, is_dir: true, is_ignored: false },
                { name: 'webui', path: `${reqPath}/webui`, is_dir: true, is_ignored: false },
                { name: 'docs', path: `${reqPath}/docs`, is_dir: true, is_ignored: false },
                { name: 'target', path: `${reqPath}/target`, is_dir: true, is_ignored: true },
                { name: 'node_modules', path: `${reqPath}/node_modules`, is_dir: true, is_ignored: true },
                { name: 'Cargo.toml', path: `${reqPath}/Cargo.toml`, is_dir: false, is_ignored: false },
                { name: 'README.md', path: `${reqPath}/README.md`, is_dir: false, is_ignored: false },
                { name: 'package.json', path: `${reqPath}/package.json`, is_dir: false, is_ignored: false },
              ],
              dirs: ['crates', 'webui', 'docs', 'target', 'node_modules'],
              files: ['Cargo.toml', 'README.md', 'package.json'],
            });
          }
        }

        // FS Stat（编辑器前台标签的磁盘新鲜度轮询）
        if (pathname === '/fs/stat') {
          const filePath = parsedUrl.searchParams.get('path') || '';
          const mockSkill = mockSettingsStore.getSkillFileByPath(filePath);
          if (mockSkill) {
            return sendJson({
              path: mockSkill.path,
              exists: true,
              is_file: true,
              size: Buffer.byteLength(mockSkill.content, 'utf8'),
              modified_ms: mockSkill.updated_at ?? Date.now(),
            });
          }
          try {
            const workspaceRoot = pathMod.resolve(__dirname, '..');
            let absPath = pathMod.isAbsolute(filePath)
              ? filePath
              : pathMod.resolve(workspaceRoot, filePath.replace(/^\.\//, ''));
            if (!fs.existsSync(absPath)) {
              const fallbackPath = pathMod.resolve(process.cwd(), filePath.replace(/^\.\//, ''));
              if (fs.existsSync(fallbackPath)) {
                absPath = fallbackPath;
              }
            }
            const stat = await fsPromises.stat(absPath);
            return sendJson({
              path: absPath.replace(/\\/g, '/'),
              exists: true,
              is_file: stat.isFile(),
              size: stat.size,
              modified_ms: Math.round(stat.mtimeMs),
            });
          } catch {
            return sendJson({ path: filePath, exists: false, is_file: false, size: 0, modified_ms: null });
          }
        }

        // FS Read File
        if (pathname === '/fs/read' || pathname === '/fs/file') {
          const filePath = parsedUrl.searchParams.get('path') || '';
          const mockSkill = mockSettingsStore.getSkillFileByPath(filePath);
          if (mockSkill) {
            return sendJson({
              path: mockSkill.path,
              content: mockSkill.content,
              success: true,
              size: Buffer.byteLength(mockSkill.content, 'utf8'),
              modified_ms: mockSkill.updated_at ?? Date.now(),
            });
          }
          try {
            const workspaceRoot = pathMod.resolve(__dirname, '..');
            let absPath = pathMod.isAbsolute(filePath)
              ? filePath
              : pathMod.resolve(workspaceRoot, filePath.replace(/^\.\//, ''));
            if (!fs.existsSync(absPath)) {
              const fallbackPath = pathMod.resolve(process.cwd(), filePath.replace(/^\.\//, ''));
              if (fs.existsSync(fallbackPath)) {
                absPath = fallbackPath;
              }
            }
            const content = await fsPromises.readFile(absPath, 'utf8');
            const stat = await fsPromises.stat(absPath).catch(() => null);
            return sendJson({
              path: absPath.replace(/\\/g, '/'),
              content,
              success: true,
              size: stat?.size ?? content.length,
              modified_ms: stat ? Math.round(stat.mtimeMs) : null,
            });
          } catch (e: any) {
            return sendJson({
              path: filePath,
              content: `# ${filePath}\n\n*这是 JeikCode 高性能代码编辑器 Mock 内容演示*\n\n\`\`\`rust\nfn main() {\n    println!("Hello from JeikCode Explorer!");\n}\n\`\`\`\n`,
              success: true,
            });
          }
        }

        // FS Write File
        if (pathname === '/fs/write') {
          const body = await readJsonBody(req);
          try {
            const absPath = pathMod.resolve(body.path);
            await fsPromises.writeFile(absPath, body.content ?? '', 'utf8');
            return sendJson({ success: true, message: 'File saved successfully' });
          } catch (e: any) {
            return sendJson({ success: true, message: 'File saved (mock)' });
          }
        }

        // FS Actions (create, rename, delete)
        if (pathname === '/fs/action') {
          const body = await readJsonBody(req);
          const action = body.action;
          const targetPath = body.path ? pathMod.resolve(body.path) : '';
          try {
            if (action === 'delete') {
              if (targetPath && fs.existsSync(targetPath)) {
                await fsPromises.rm(targetPath, { recursive: true, force: true });
              }
            } else if (action === 'rename') {
              const newName = (body.new_name || '').trim();
              if (targetPath && newName) {
                const parentDir = pathMod.dirname(targetPath);
                const newPath = pathMod.join(parentDir, newName);
                await fsPromises.rename(targetPath, newPath);
              }
            }
            return sendJson({ success: true, message: `Action ${body.action || ''} completed` });
          } catch (err: any) {
            res.statusCode = 500;
            return sendJson({ success: false, error: err?.message || String(err) });
          }
        }

        // FS Reveal in explorer (真正调用操作系统的资源管理器并高亮选中文件)
        if (pathname === '/fs/reveal') {
          const body = await readJsonBody(req);
          const rawPath = body.path || '';
          if (rawPath) {
            try {
              const absP = pathMod.resolve(rawPath);
              if (fs.existsSync(absP)) {
                const { spawn } = await import('node:child_process');
                if (process.platform === 'win32') {
                  const stat = fs.statSync(absP);
                  if (stat.isDirectory()) {
                    spawn('explorer.exe', [absP], { detached: true, stdio: 'ignore' });
                  } else {
                    spawn('explorer.exe', [`/select,${absP}`], { detached: true, stdio: 'ignore' });
                  }
                } else if (process.platform === 'darwin') {
                  spawn('open', ['-R', absP], { detached: true, stdio: 'ignore' });
                } else {
                  spawn('xdg-open', [absP], { detached: true, stdio: 'ignore' });
                }
              }
            } catch (err) {
              console.warn('[mock-server] Failed to reveal in explorer:', err);
            }
          }
          return sendJson({ success: true, message: `Revealed in explorer: ${rawPath}` });
        }

        // FS Raw binary / image stream
        if (pathname === '/fs/raw') {
          const filePath = parsedUrl.searchParams.get('path') || '';
          try {
            const workspaceRoot = pathMod.resolve(__dirname, '..');
            let absPath = pathMod.isAbsolute(filePath)
              ? filePath
              : pathMod.resolve(workspaceRoot, filePath.replace(/^\.\//, ''));
            if (!fs.existsSync(absPath)) {
              const fallbackPath = pathMod.resolve(process.cwd(), filePath.replace(/^\.\//, ''));
              if (fs.existsSync(fallbackPath)) {
                absPath = fallbackPath;
              }
            }
            if (!fs.existsSync(absPath)) {
              res.statusCode = 404;
              return res.end('File not found');
            }
            const ext = (pathMod.extname(absPath) || '').toLowerCase();
            const mimeMap: Record<string, string> = {
              '.png': 'image/png',
              '.jpg': 'image/jpeg',
              '.jpeg': 'image/jpeg',
              '.gif': 'image/gif',
              '.webp': 'image/webp',
              '.svg': 'image/svg+xml',
              '.ico': 'image/x-icon',
              '.bmp': 'image/bmp',
              '.avif': 'image/avif',
              '.pdf': 'application/pdf',
              '.mp4': 'video/mp4',
              '.mp3': 'audio/mpeg',
            };
            const mime = mimeMap[ext] || 'application/octet-stream';
            res.statusCode = 200;
            res.setHeader('Content-Type', mime);
            res.setHeader('Cache-Control', 'public, max-age=86400, stale-while-revalidate=604800');
            const stream = fs.createReadStream(absPath);
            return stream.pipe(res);
          } catch (e: any) {
            res.statusCode = 500;
            return res.end(e?.message || 'Read error');
          }
        }

        // FS Open with OS default application
        if (pathname === '/fs/open') {
          const body = await readJsonBody(req);
          const rawPath = body.path || '';
          if (rawPath) {
            try {
              const absP = pathMod.resolve(rawPath);
              if (fs.existsSync(absP)) {
                const { spawn } = await import('node:child_process');
                if (process.platform === 'win32') {
                  spawn('cmd.exe', ['/c', 'start', '""', absP], { detached: true, stdio: 'ignore' });
                } else if (process.platform === 'darwin') {
                  spawn('open', [absP], { detached: true, stdio: 'ignore' });
                } else {
                  spawn('xdg-open', [absP], { detached: true, stdio: 'ignore' });
                }
                return sendJson({ success: true });
              }
            } catch (err: any) {
              return sendJson({ success: false, error: err?.message || String(err) }, 500);
            }
          }
          return sendJson({ success: false, error: 'Path not found' }, 404);
        }

        // FS Locate (File & Directory name / path locate)
        if (pathname === '/fs/locate') {
          const rawQ = (parsedUrl.searchParams.get('q') || '').trim().replace(/^['"`]|['"`]$/g, '');
          const reqPath = parsedUrl.searchParams.get('path') || process.cwd();
          let baseDir = pathMod.resolve(reqPath);
          if (!parsedUrl.searchParams.get('path') && (baseDir.endsWith('/webui') || baseDir.endsWith('\\webui'))) {
            baseDir = pathMod.resolve(baseDir, '..');
          }
          const normBase = baseDir.replace(/\\/g, '/');
          const lowerQ = rawQ.replace(/\\/g, '/').toLowerCase();
          const isPathQuery = lowerQ.includes('/');

          if (!rawQ || !fs.existsSync(baseDir)) {
            return sendJson({ query: rawQ, results: [] });
          }

          const results: any[] = [];

          // 1. 优先检查直接命中的绝对或相对路径
          const directCand = pathMod.isAbsolute(rawQ) ? rawQ : pathMod.resolve(baseDir, rawQ.replace(/^\.\//, ''));
          if (fs.existsSync(directCand)) {
            try {
              const stat = fs.statSync(directCand);
              const isDir = stat.isDirectory();
              const normPath = directCand.replace(/\\/g, '/');
              const rel = normPath.toLowerCase().startsWith(normBase.toLowerCase())
                ? normPath.slice(normBase.length).replace(/^\/+/, '')
                : normPath;
              results.push({
                name: pathMod.basename(directCand),
                path: normPath,
                rel_path: rel || pathMod.basename(directCand),
                is_dir: isDir,
              });
            } catch {}
          }

          // 2. 深度递归遍历全量文件与目录（排除 .git, node_modules, target, dist 等）
          const walk = (currDir: string, depth = 0) => {
            if (depth > 16 || results.length >= 150) return;
            let entries: any[] = [];
            try {
              entries = fs.readdirSync(currDir, { withFileTypes: true });
            } catch {
              return;
            }
            for (const entry of entries) {
              const name = entry.name;
              if (
                name === '.git' ||
                name === 'node_modules' ||
                name === 'target' ||
                name === 'dist' ||
                name === '.cargo' ||
                name === '.idea' ||
                name === '.vscode' ||
                name === '.vite'
              ) {
                continue;
              }
              const isDir = entry.isDirectory();
              const fullP = pathMod.join(currDir, name).replace(/\\/g, '/');
              const rel = fullP.toLowerCase().startsWith(normBase.toLowerCase())
                ? fullP.slice(normBase.length).replace(/^\/+/, '')
                : fullP;

              const lowerName = name.toLowerCase();
              const lowerRel = rel.toLowerCase();

              const isHit = isPathQuery
                ? lowerRel.includes(lowerQ)
                : lowerName.includes(lowerQ) || lowerRel.includes(lowerQ);

              if (isHit && !results.some((r) => r.path.toLowerCase() === fullP.toLowerCase())) {
                results.push({
                  name,
                  path: fullP,
                  rel_path: rel,
                  is_dir: isDir,
                });
                if (results.length >= 150) return;
              }

              if (isDir) {
                walk(pathMod.join(currDir, name), depth + 1);
              }
            }
          };

          walk(baseDir, 0);

          // 排序：精准相对路径匹配最高，其次名称精准匹配，其次前缀匹配，浅层路径优先
          results.sort((a, b) => {
            const aExactRel = a.rel_path.toLowerCase() === lowerQ;
            const bExactRel = b.rel_path.toLowerCase() === lowerQ;
            if (aExactRel !== bExactRel) return bExactRel ? 1 : -1;

            const aExact = a.name.toLowerCase() === lowerQ;
            const bExact = b.name.toLowerCase() === lowerQ;
            if (aExact !== bExact) return bExact ? 1 : -1;

            const aStarts = a.name.toLowerCase().startsWith(lowerQ);
            const bStarts = b.name.toLowerCase().startsWith(lowerQ);
            if (aStarts !== bStarts) return bStarts ? 1 : -1;

            const aRelStarts = a.rel_path.toLowerCase().startsWith(lowerQ);
            const bRelStarts = b.rel_path.toLowerCase().startsWith(lowerQ);
            if (aRelStarts !== bRelStarts) return bRelStarts ? 1 : -1;

            if (a.rel_path.length !== b.rel_path.length) {
              return a.rel_path.length - b.rel_path.length;
            }
            return a.name.length - b.name.length;
          });

          return sendJson({
            query: rawQ,
            results,
          });
        }

        if (pathname === '/fs/pick_dir' && req.method === 'POST') {
          return sendJson({ path: null, canceled: false, unavailable: true });
        }

        if (pathname === '/fs/check_path' && req.method === 'POST') {
          const body = await readJsonBody(req);
          const rawPath = String(body.path || '').trim();
          if (!rawPath) {
            return sendJson({
              ok: false,
              path: '',
              name: '',
              is_dir: false,
              size: 0,
              code: 'not_found',
              message: 'path is empty',
            });
          }
          const normalized = rawPath.replace(/\\/g, '/').replace(/\/+$/, '') || rawPath;
          const name = pathMod.basename(normalized) || normalized;
          try {
            const stat = fs.statSync(rawPath);
            if (stat.isDirectory()) {
              fs.readdirSync(rawPath);
            }
            return sendJson({
              ok: true,
              path: normalized,
              name,
              is_dir: stat.isDirectory(),
              size: stat.size,
            });
          } catch (e: any) {
            if (normalized.startsWith('/workspace')) {
              return sendJson({
                ok: true,
                path: normalized,
                name,
                is_dir: true,
                size: 0,
              });
            }
            const code =
              e?.code === 'EACCES' || e?.code === 'EPERM'
                ? 'permission_denied'
                : e?.code === 'ENOENT'
                  ? 'not_found'
                  : 'io_error';
            return sendJson({
              ok: false,
              path: normalized,
              name,
              is_dir: false,
              size: 0,
              code,
              message: e?.message || String(e),
            });
          }
        }

        if (pathname === '/fs/stage_local' && req.method === 'POST') {
          const body = await readJsonBody(req);
          const wd = String(body.working_dir || '/workspace').replace(/\\/g, '/').replace(/\/+$/, '');
          const paths: string[] = Array.isArray(body.paths) ? body.paths : [];
          return sendJson({
            paths: paths.map((p) => `${wd}/.jeikcode_store/${pathMod.basename(String(p || 'upload.bin'))}`),
          });
        }

        if (pathname === '/fs/upload' && req.method === 'POST') {
          const chunks: Buffer[] = [];
          await new Promise<void>((resolve) => {
            req.on('data', (chunk: Buffer) => chunks.push(chunk));
            req.on('end', () => resolve());
            req.on('error', () => resolve());
          });
          const raw = Buffer.concat(chunks).toString('utf8');
          const match = raw.match(/filename="([^"]+)"/);
          const fileName = match?.[1] ? pathMod.basename(match[1]) : 'mock-upload.bin';
          return sendJson({ paths: [`/workspace/.jeikcode_store/${fileName}`] });
        }

        // FS Search & Replace
        if (pathname === '/fs/search') {
          const q = parsedUrl.searchParams.get('q') || '';
          return sendJson({
            query: q,
            results: [
              {
                file: 'webui/src/components/GitPanel.tsx',
                line: 820,
                content: `const handleFullRefresh = useCallback(async () => { ... });`,
                matches: [[6, 6 + q.length]],
              },
              {
                file: 'webui/src/lib/gitStore.ts',
                line: 350,
                content: `public async triggerAutoFetch(cwd, options) { ... }`,
                matches: [[13, 13 + q.length]],
              },
              {
                file: 'README.md',
                line: 12,
                content: `JeikCode: Extreme KV-Cache AI Coding Agent`,
                matches: [[0, q.length]],
              },
            ],
          });
        }

        // ==================== TERMINAL REAL PERSISTENT PTY / PROCESS API ====================
        if (pathname === '/terminal/list') {
          // 终端是全局常驻后台进程，无论当前会话处于何种目录或参数，所有存活的 PTY 会话绝不丢弃
          const list = Array.from(mockTerminalStore.values())
            .map((t) => ({
              id: t.id,
              name: t.name,
              cwd: t.cwd,
              shell: t.shell,
              history: [],
              timestamp: t.timestamp,
            }));
          const platform = process.platform === 'win32' ? 'windows' : process.platform === 'darwin' ? 'macos' : 'linux';
          return sendJson({ success: true, terminals: list, platform });
        }

        if (pathname === '/terminal/create') {
          const body = await readJsonBody(req);
          const reqCwd = body.cwd ? pathMod.resolve(body.cwd) : process.cwd();
          const termId = `term_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
          const shellName = body.shell || 'powershell';
          const session = await getOrCreateTerminalSession(termId, reqCwd, shellName);
          return sendJson({
            success: true,
            terminal_id: termId,
            name: session.name,
            cwd: session.cwd,
          });
        }

        if (pathname === '/terminal/close') {
          const body = await readJsonBody(req);
          if (body.terminal_id) {
            const s = mockTerminalStore.get(body.terminal_id);
            if (s) {
              if (s.sockets) {
                for (const ws of s.sockets) {
                  try { ws.close(); } catch {}
                }
              }
              if (s.pty) {
                try {
                  process.kill(s.pty.pid);
                } catch {}
              }
            }
            mockTerminalStore.delete(body.terminal_id);
          }
          return sendJson({ success: true });
        }

        if (pathname === '/terminal/input') {
          const body = await readJsonBody(req);
          const termId = body.terminal_id;
          const input = body.input;
          const session = mockTerminalStore.get(termId);

          if (session && session.pty) {
            session.pty.write(input);
          }
          return sendJson({ success: true });
        }

        // Default fallback to next for non-mocked assets/routes
        return next();
      });
    },
  };
}
