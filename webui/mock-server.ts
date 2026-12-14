import type { Plugin } from 'vite';
import fs from 'node:fs';
import fsPromises from 'node:fs/promises';
import os from 'node:os';
import pathMod from 'node:path';
import { MockSettingsStore } from './mock-settings-state';
import {
  normalizeImageCleanScope,
  normalizeImageCompressionMode,
  normalizeMaxHistoryImageMb,
  normalizeMaxHistoryImages,
  normalizeMaxSingleRequestImages,
} from './src/lib/contextCompaction.ts';
import { extractSessionSearchMatches } from './src/lib/canvasSearch.ts';

const mockSettingsStore = new MockSettingsStore();

type MockToolCall = {
  id: string;
  name: string;
  arguments: string;
  display?: string;
  started_at?: number;
  finished_at?: number;
  duration_ms?: number;
  switch_ms?: number;
  status?: 'running' | 'done' | 'error' | 'incomplete';
  output?: string;
};
type MockMsg = {
  id?: string;
  role: 'user' | 'assistant';
  content: string;
  created_at: number;
  reasoning?: string;
  tool_calls?: MockToolCall[];
  elapsed_ms?: number;
  switch_to?: string;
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
const MOCK_REMOTE_STATE_FILE = pathMod.join(os.tmpdir(), 'jeikcode-webui-mock-remote-access.json');
const MOCK_UPDATE_SOURCE_FILE = pathMod.join(os.tmpdir(), 'jeikcode-webui-mock-update-source.json');
const mockGlobalEventSubscribers = new Set<{ write: (chunk: string) => void }>();

type MockUpdateSourceState = {
  region: 'global' | 'china';
  mirror: string;
  custom_mirrors: string[];
};

function loadMockUpdateSourceState(): MockUpdateSourceState {
  const fallback: MockUpdateSourceState = {
    region: 'global',
    mirror: 'https://v4.gh-proxy.org',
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
    host: '0.0.0.0',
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
  const baseHosts = host === '0.0.0.0' ? MOCK_LAN_IPS : [host];
  let urls: string[] = [];

  if (protocol === 'http') {
    urls = baseHosts.map((h) => `http://${h}:${port}${q}`);
  } else if (tls.ready) {
    if (tls.mode === 'acme' && tls.domain) {
      urls = [`https://${tls.domain}:${port}${q}`];
    } else if (tls.mode === 'custom' && tls.hosts.length > 0) {
      urls = tls.hosts.map((h) => `https://${h}:${port}${q}`);
    } else if (tls.mode === 'self_signed') {
      urls = baseHosts.map((h) => `https://${h}:${port}${q}`);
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
  const baseHosts = host === '0.0.0.0' ? MOCK_LAN_IPS : [host];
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
  const host = typeof body.host === 'string' && body.host.trim() ? body.host.trim() : '0.0.0.0';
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
        ? host === '0.0.0.0'
          ? MOCK_LAN_IPS
          : [host]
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
        '交叉验证全部通过！\n\n| 验证项 | 关键细节模式表现 | 完整过程模式表现 |\n|---|---|---|\n| 纯工具多轮聚合 | 顶部折叠为 1 条核心过程摘要，附带 `+N -M` 与步骤数 | 全量思考块与各轮工具逐行平铺 |\n| 含阶段汇报的长轮次 | 外层自动收起全部过程组，点击顶栏按因果顺序逐段展开 | 过程行与阶段汇报穿插平铺 |\n| 冷启动与异地刷新 | `/api/bootstrap` 首帧即直出设置，零闪跳切换 | 首帧直出平铺全量视角 |\n\n> 💬 **试试发送一条新消息**：Mock 服务器还会为你实时演示 **「运行中单行闪烁状态 → 完成后自动收敛」** 的动态效果（发送包含 `失败` 的消息还可演示报错自动豁免展开）。',
      created_at: mockShowcaseNow - 168000,
      elapsed_ms: 10500,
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
    },
    {
      id: 'mock_bash',
      name: 'run_command',
      arguments: JSON.stringify({
        summary: '校验工作区并运行前端测试',
        command: 'git status --short && npm run typecheck && npm test -- --test-name-pattern=toolDisplay',
        shell: 'default',
        background: false,
        settle_secs: 3,
      }),
      status: 'done',
      started_at: mockShowcaseNow - 13700,
      finished_at: mockShowcaseNow - 4900,
      duration_ms: 8800,
      switch_ms: 240,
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
    },
    {
      id: 'mock_glob',
      name: 'glob',
      arguments: JSON.stringify({ pattern: '**/*.{tsx,ts,css}', path: 'webui/src', limit: 300 }),
      status: 'done',
      started_at: mockShowcaseNow - 4600,
      finished_at: mockShowcaseNow - 4550,
      duration_ms: 50,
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
    },
    {
      id: 'mock_config',
      name: 'jeikcode_config',
      arguments: JSON.stringify({ action: 'guide', topic: 'models', lang: 'zh' }),
      status: 'done',
      started_at: mockShowcaseNow - 3900,
      finished_at: mockShowcaseNow - 3800,
      duration_ms: 100,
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
    },
    {
      id: 'mock_skill',
      name: 'use_skill',
      arguments: JSON.stringify({ name: 'unslop' }),
      status: 'done',
      started_at: mockShowcaseNow - 1100,
      finished_at: mockShowcaseNow - 1080,
      duration_ms: 20,
    },
    {
      id: 'mock_fetch',
      name: 'web_fetch',
      arguments: JSON.stringify({ url: 'https://example.com/docs/tooling/typography' }),
      status: 'done',
      started_at: mockShowcaseNow - 1000,
      finished_at: mockShowcaseNow - 880,
      duration_ms: 120,
    },
    {
      id: 'mock_search',
      name: 'web_search',
      arguments: JSON.stringify({ query: 'CSS text baseline alignment monospace sans', max_results: 5 }),
      status: 'done',
      started_at: mockShowcaseNow - 800,
      finished_at: mockShowcaseNow - 560,
      duration_ms: 240,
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
        ...(m.switch_to ? { switch_to: m.switch_to } : {}),
        ...(m.tool_calls ? { tool_calls: m.tool_calls } : {}),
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
      .map((m, index) => (m.role === 'user' ? { index, text: String(m.content || '').slice(0, 80) } : null))
      .filter((t): t is { index: number; text: string } => t != null)
      .map((t, i) => ({ ...t, ordinal: i + 1 }));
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
      project_hash: s.project_hash,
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
        server.httpServer?.on('upgrade', (req, socket, head) => {
          const url = new URL(req.url || '', 'http://localhost');
          if (url.pathname === '/terminal/ws') {
            wss.handleUpgrade(req, socket, head, (ws: any) => {
              wss.emit('connection', ws, req);
            });
          }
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
          pathname === '/config/reload' ||
          pathname === '/models' ||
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
            models: [
              {
                id: 'gemini-2.5-pro',
                name: 'gemini-2.5-pro',
                provider: 'gemini-2.5-pro',
                type: 'gemini',
                supports_vision: true,
                context_window: 1000000,
                max_output_tokens: 65536,
                effort_applicable: true,
                reasoning_effort: 'high',
                reasoning_levels: ['off', 'low', 'medium', 'high'],
                is_default: true,
              },
              {
                id: 'claude-3-7-sonnet',
                name: 'claude-3-7-sonnet',
                provider: 'claude-3-7-sonnet',
                type: 'anthropic',
                supports_vision: true,
                context_window: 200000,
                max_output_tokens: 64000,
                effort_applicable: true,
                reasoning_effort: 'medium',
                reasoning_levels: ['low', 'medium', 'high'],
              },
              {
                id: 'openkodo/deepseek-v4.1-flash-0820-preview',
                name: 'openkodo/deepseek-v4.1-flash-0820-preview',
                provider: 'openkodo/deepseek-v4.1-flash-0820-preview',
                display_name: 'openkodo/deepseek-v4.1-flash-0820-preview',
                type: 'openai',
                supports_vision: true,
                context_window: 1000000,
                max_output_tokens: 65536,
                effort_applicable: true,
                reasoning_effort: 'max',
                reasoning_levels: ['off', 'low', 'medium', 'high', 'max'],
              },
            ],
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
            path: 'E:/code/jeikcode/config.toml',
            default_provider: 'gemini-2.5-pro',
            providers: [
              {
                name: 'gemini-2.5-pro',
                model_id: 'gemini-2.5-pro',
                type: 'gemini',
                base_url: 'https://generativelanguage.googleapis.com',
                context_window: 1000000,
                max_output_tokens: 65536,
                supports_vision: true,
                reasoning_effort: 'high',
                reasoning_history: 'include',
                account: 'google-default',
                is_default: true,
              },
              {
                name: 'claude-3-7-sonnet',
                model_id: 'claude-3-7-sonnet-20250219',
                type: 'anthropic',
                base_url: 'https://api.anthropic.com',
                context_window: 200000,
                max_output_tokens: 64000,
                supports_vision: true,
                reasoning_effort: 'medium',
                account: 'anthropic-primary',
              },
              {
                name: 'o3-mini',
                model_id: 'o3-mini',
                type: 'openai',
                context_window: 200000,
                max_output_tokens: 100000,
                reasoning_effort: 'high',
                account: 'openai-default',
              },
              {
                name: 'openkodo/deepseek-v4.1-flash-0820-preview',
                display_name: 'openkodo/deepseek-v4.1-flash-0820-preview',
                model_id: 'deepseek-v4.1-flash-0820-preview',
                type: 'openai',
                base_url: 'https://api.openai.com/v1',
                context_window: 1000000,
                max_output_tokens: 65536,
                supports_vision: true,
                reasoning_effort: 'max',
                account: 'openai-default',
              },
            ],
            accounts: [
              {
                id: 'google-default',
                type: 'gemini',
                base_url: 'https://generativelanguage.googleapis.com',
                has_api_key: true,
              },
              {
                id: 'anthropic-primary',
                type: 'anthropic',
                base_url: 'https://api.anthropic.com',
                has_api_key: true,
              },
              {
                id: 'openai-default',
                type: 'openai',
                base_url: 'https://api.openai.com/v1',
                has_api_key: true,
              },
            ],
            language: 'zh',
          });
        }

        // Models
        if (pathname === '/models') {
          return sendJson([
            {
              id: 'gemini-2.5-pro',
              name: 'gemini-2.5-pro',
              provider: 'gemini-2.5-pro',
              type: 'gemini',
              supports_vision: true,
              context_window: 1000000,
              max_output_tokens: 65536,
              effort_applicable: true,
              reasoning_effort: 'high',
              reasoning_levels: ['off', 'low', 'medium', 'high'],
              is_default: true,
            },
            {
              id: 'claude-3-7-sonnet',
              name: 'claude-3-7-sonnet',
              provider: 'claude-3-7-sonnet',
              type: 'anthropic',
              supports_vision: true,
              context_window: 200000,
              max_output_tokens: 64000,
              effort_applicable: true,
              reasoning_effort: 'medium',
              reasoning_levels: ['low', 'medium', 'high'],
            },
            {
              id: 'o3-mini',
              name: 'o3-mini',
              provider: 'o3-mini',
              type: 'openai',
              supports_vision: false,
              context_window: 200000,
              max_output_tokens: 100000,
              effort_applicable: true,
              reasoning_effort: 'high',
              reasoning_levels: ['low', 'medium', 'high'],
            },
            {
              id: 'openkodo/deepseek-v4.1-flash-0820-preview',
              name: 'openkodo/deepseek-v4.1-flash-0820-preview',
              provider: 'openkodo/deepseek-v4.1-flash-0820-preview',
              display_name: 'openkodo/deepseek-v4.1-flash-0820-preview',
              account: 'openai-default',
              type: 'openai',
              supports_vision: true,
              context_window: 1000000,
              max_output_tokens: 65536,
              effort_applicable: true,
              reasoning_effort: 'max',
              reasoning_levels: ['off', 'low', 'medium', 'high', 'max'],
            },
          ]);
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
            notes: `### ${tag}\n- Announcements and release notes continue to use \`https://jeikcode.top/api/releases\`.`,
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
              mockSettingsStore.desktopSettings = {
                ...mockSettingsStore.desktopSettings,
                ...body,
              };
              broadcastMockGlobalEvent({
                type: 'desktop_settings',
                settings: mockSettingsStore.desktopSettings,
              });
              sendJson({ ok: true, settings: mockSettingsStore.desktopSettings });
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
              sendJson({ ok: true, settings: mockSettingsStore.contextSettings });
            });
            return;
          }
          return sendJson(mockSettingsStore.contextSettings);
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

        if (pathname === '/chat/watch') {
          res.statusCode = 200;
          res.setHeader('Content-Type', 'text/event-stream; charset=utf-8');
          res.setHeader('Cache-Control', 'no-cache');
          res.write(`data: ${JSON.stringify({ type: 'done', session_id: parsedUrl.searchParams.get('session_id') || '', tokens: null, tool_calls: null })}\n\n`);
          res.end();
          return;
        }

        // Chat Stream SSE Mock (supports multi-step live process streaming + error demo)
        if (pathname === '/chat') {
          void readJsonBody(req).then((body) => {
            const userText = typeof body.message === 'string' ? body.message : '';
            let sess = typeof body.session_id === 'string' ? findSession(body.session_id) : undefined;
            if (!sess) {
              const title = (userText.split('\n')[0] || '').trim().slice(0, 20);
              sess = createSessionRecord(body.working_dir, title || undefined);
            }
            const now = mockNow();
            sess.messages.push({ role: 'user', content: userText, created_at: now });
            sess.updated_at = now;
            if (sess.name.startsWith('session-') && userText.trim()) {
              sess.name = userText.trim().slice(0, 20);
            }
            runningChats.add(sess.id);

            res.statusCode = 200;
            res.setHeader('Content-Type', 'text/event-stream; charset=utf-8');
            res.setHeader('Cache-Control', 'no-cache');
            res.setHeader('Connection', 'keep-alive');

            const sendEvent = (payload: unknown) => {
              if (!res.writableEnded) {
                res.write(`data: ${JSON.stringify(payload)}\n\n`);
              }
            };
            const timers: Array<ReturnType<typeof setTimeout>> = [];
            req.on('close', () => {
              for (const timer of timers) clearTimeout(timer);
            });

            const requestId = 1;
            const finalReply = `已完成模拟回答。

这段文字会以随机速度逐块渲染，用于预览 TTFT 与 TPS 的实时变化。

- TTFT 等待期间动态增长
- TPS 随输出速度实时波动
- 结束后冻结最终值`;
            const chunks = finalReply.match(/[\s\S]{1,4}/g) ?? [finalReply];
            const ttftMs = 350 + Math.floor(Math.random() * 900);
            let cursor = 0;
            let perfElapsed = 0;
            let tps = 80 + Math.random() * 40;
            const sendPerf = () => sendEvent({
              type: 'model_perf_update',
              request_id: requestId,
              message_id: liveMsgId,
              ttft_ms: ttftMs,
              tps: Math.round(tps),
            });

            sendEvent({ type: 'model_request_started', request_id: requestId });

            const streamFinalAnswer = () => {
              if (res.writableEnded) return;
              if (cursor === 0) {
                sendEvent({
                  type: 'model_first_token',
                  request_id: requestId,
                  message_id: liveMsgId,
                  ttft_ms: ttftMs,
                });
              }
              if (cursor < chunks.length) {
                const chunk = chunks[cursor++]!;
                sendEvent({ type: 'text', content: chunk, message_id: liveMsgId });
                const delay = 45 + Math.floor(Math.random() * 150);
                perfElapsed += delay;
                tps = Math.max(35, Math.min(160, tps + (Math.random() - 0.5) * 28));
                if (perfElapsed >= 250 || cursor === chunks.length) {
                  perfElapsed = 0;
                  sendPerf();
                }
                timers.push(setTimeout(streamFinalAnswer, delay));
                return;
              }

              const endNow = mockNow();
              sess!.messages.push({
                id: liveMsgId,
                role: 'assistant',
                content: finalReply,
                created_at: endNow,
                elapsed_ms: ttftMs + chunks.length * 90,
              });
              sess!.updated_at = endNow;
              runningChats.delete(sess!.id);
              sendEvent({
                type: 'done',
                session_id: sess!.id,
                tokens: {
                  prompt: 2400,
                  completion: Math.ceil(finalReply.length / 3.5),
                  total: 2400 + Math.ceil(finalReply.length / 3.5),
                  cached: 1200,
                  request_id: requestId,
                  message_id: liveMsgId,
                  ttft_ms: ttftMs,
                  output_tps: Math.round(tps),
                },
                tool_calls: null,
              });
              if (!res.writableEnded) res.end();
            };

            timers.push(setTimeout(streamFinalAnswer, ttftMs));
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
