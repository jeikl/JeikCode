// The desktop process already listens on 0.0.0.0. This panel shows that
// port and the startup token. A token edit on the same port applies now.
// A different port is saved for the next launch. "No token" is not saved.

import { useEffect, useRef, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import {
  getRemoteAccess,
  getToken,
  postRemoteAccess,
  postRemoteTlsCancel,
  postRemoteTlsRetry,
  type RemoteAccessProtocol,
  type RemoteAccessStatus,
  type RemoteTlsMode,
  type RemoteTlsProvisioningStatus,
  type RemoteTlsStatus,
  type RemoteTlsTextEntry,
} from '../api';
import { type MsgKey } from '../i18n';
import { useBackdropDismiss } from '../lib/backdropDismiss';
import { onGlobalEvent } from '../lib/globalEvents';
import { useT } from '../settings';

function resolveTlsTextEntry(t: ReturnType<typeof useT>, entry: RemoteTlsTextEntry): string {
  const vars: Record<string, string | number> = { ...(entry.params ?? {}) };
  if (entry.detail_entry) {
    vars.detail = resolveTlsTextEntry(t, entry.detail_entry);
  }
  const translated = t(entry.key as MsgKey, vars);
  return translated === entry.key && entry.text ? entry.text : translated;
}

function buildHttpsUrlForHost(hostname: string, port: string, token: string, noToken: boolean): string {
  const cleanHost = hostname.trim();
  const hostPart = cleanHost.includes(':') && !cleanHost.startsWith('[') ? `[${cleanHost}]` : cleanHost;
  const cleanPort = port.trim();
  const base = cleanPort && cleanPort !== '443' ? `https://${hostPart}:${cleanPort}/` : `https://${hostPart}/`;
  const url = new URL(base);
  if (!noToken && token.trim()) {
    url.searchParams.set('token', token.trim());
  }
  return url.toString();
}

function rewriteLinkScheme(
  rawUrl: string,
  mode: RemoteAccessProtocol,
  port: string,
  token: string,
  noToken: boolean,
): string {
  try {
    const parsed = new URL(rawUrl);
    parsed.protocol = `${mode}:`;
    const cleanPort = port.trim();
    if (cleanPort) {
      parsed.port = cleanPort;
    }
    if (noToken) {
      parsed.searchParams.delete('token');
    } else if (token.trim()) {
      parsed.searchParams.set('token', token.trim());
    }
    return parsed.toString();
  } catch {
    return rawUrl.replace(/^https?:/i, `${mode}:`);
  }
}

export function RemoteAccessControl() {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [accessMode, setAccessMode] = useState<RemoteAccessProtocol>('http');
  const [tlsMode, setTlsMode] = useState<RemoteTlsMode>('self_signed');
  const [tlsDomain, setTlsDomain] = useState('');
  const [tlsCertPath, setTlsCertPath] = useState('');
  const [tlsKeyPath, setTlsKeyPath] = useState('');
  const [appliedTls, setAppliedTls] = useState<RemoteTlsStatus | null>(null);
  const [host, setHost] = useState(
    typeof window !== 'undefined' && window.location.hostname ? window.location.hostname : '127.0.0.1'
  );
  const currentUrlPort = (typeof window !== 'undefined' && window.location.port) ? window.location.port : '13457';
  const [port, setPort] = useState(currentUrlPort);
  const [token, setToken] = useState('');
  const [noToken, setNoToken] = useState(false);
  const [applying, setApplying] = useState(false);
  const [note, setNote] = useState('');
  const [links, setLinks] = useState<string[]>([]);
  const [lanLinks, setLanLinks] = useState<string[]>([]);
  const [listenHost, setListenHost] = useState('0.0.0.0');
  const [listenPort, setListenPort] = useState(currentUrlPort);
  const [firewall, setFirewall] = useState('');
  const [copied, setCopied] = useState(false);
  const [focusedIndex, setFocusedIndex] = useState(0);
  const [copiedIndex, setCopiedIndex] = useState<number | null>(null);
  const [active, setActive] = useState(false);
  const [ephemeral, setEphemeral] = useState(false);
  const [, setSavedPort] = useState(0);
  const [showRestartModal, setShowRestartModal] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const [showLogModal, setShowLogModal] = useState(false);
  const [tlsActionBusy, setTlsActionBusy] = useState(false);
  const applyingRef = useRef(false);
  const copiedTimerRef = useRef<number | null>(null);
  const autoApplyTimerRef = useRef<number | null>(null);
  const logListRef = useRef<HTMLDivElement | null>(null);
  const lastProvStatusRef = useRef<Map<string, RemoteTlsProvisioningStatus>>(new Map());
  const dismissedLogJobRef = useRef<string | null>(null);
  const revision = useRef(0);

  // 遮罩空白处点击关闭：仅在「按下」与「松开」都落在遮罩本身时生效，避免拖拽划词误关。
  const backdropDismiss = useBackdropDismiss(() => setOpen(false), { stopPropagation: true });
  const restartBackdropDismiss = useBackdropDismiss(() => {
    if (!restarting) setShowRestartModal(false);
  }, { stopPropagation: true });
  const logBackdropDismiss = useBackdropDismiss(() => {
    dismissLogModal(appliedTls?.provisioning?.job_id ?? null);
  }, { stopPropagation: true });

  function dismissLogModal(jobId: string | null) {
    if (jobId) {
      dismissedLogJobRef.current = jobId;
    }
    setShowLogModal(false);
  }

  function showStatus(status: RemoteAccessStatus) {
    const livePort = String(status.port || ((typeof window !== 'undefined' && window.location.port) ? window.location.port : 13457));
    const pending = status.next_port && status.next_port !== status.port ? status.next_port : 0;
    setActive(status.active);
    setEphemeral(!!status.ephemeral);
    const resolvedHost = (status.next_host && status.next_host.trim()) || status.host || '127.0.0.1';
    setHost(resolvedHost);
    setListenHost(status.host || '127.0.0.1');
    setListenPort(livePort);
    setNoToken(!!status.no_token);
    setSavedPort(pending);
    if (status.protocol === 'http' || status.protocol === 'https') {
      setAccessMode(status.protocol);
    }
    if (status.tls) {
      setAppliedTls(status.tls);
      setTlsMode(status.tls.mode);
      if (status.tls.domain) setTlsDomain(status.tls.domain);
      if (status.tls.cert_path) setTlsCertPath(status.tls.cert_path);
      if (status.tls.key_path) setTlsKeyPath(status.tls.key_path);
    } else {
      setAppliedTls(null);
    }
    if (status.token) setToken(status.token);
    setPort(pending ? String(pending) : livePort);
    const urls = (status.urls && status.urls.length > 0 ? status.urls : status.url ? [status.url] : [])
      .filter((item): item is string => !!item);
    setLinks(status.active ? urls : []);
    if (status.protocol !== 'https' || status.tls?.mode === 'self_signed') {
      setLanLinks(status.active ? urls : []);
    }
    setFirewall(status.firewall === 'prompt' ? status.firewall : '');
    const notes: string[] = [];
    if (pending) {
      notes.push(t('remote.portNext', { port: String(pending), listenPort: livePort }));
    }
    if (status.no_token) {
      notes.push(t('remote.noTokenSession'));
    } else if (!pending && status.active && urls.length === 0 && status.protocol !== 'https') {
      notes.push(t('remote.noLan', { port: livePort }));
    }
    setNote(notes.join(' '));

    const prov = status.tls?.provisioning;
    if (prov?.job_id) {
      const prevStatus = lastProvStatusRef.current.get(prov.job_id);
      lastProvStatusRef.current.set(prov.job_id, prov.status);

      if (prov.status === 'running') {
        if (dismissedLogJobRef.current !== prov.job_id) {
          setShowLogModal(true);
        }
      } else if (prevStatus === 'running' && prov.status === 'succeeded') {
        // 证书申请完成后，自动应用并弹出所有可访问链接
        if (autoApplyTimerRef.current) window.clearTimeout(autoApplyTimerRef.current);
        autoApplyTimerRef.current = window.setTimeout(() => {
          dismissedLogJobRef.current = prov.job_id;
          setShowLogModal(false);
          setOpen(true);
        }, 850);
      }
    }
  }

  // Once, so the globe and the token are filled before the panel opens.
  useEffect(() => {
    try {
      if (typeof window !== 'undefined' && window.location.search.includes('desktop=')) {
        sessionStorage.setItem('jeikcode_desktop', '1');
      }
    } catch {
      /* ignore */
    }
    const seen = revision.current;
    let cancelled = false;
    getRemoteAccess()
      .then((status) => {
        if (cancelled || revision.current !== seen) return;
        showStatus(status);
      })
      .catch(() => {});

    const unlisten = onGlobalEvent((event) => {
      if (event.type === 'remote_access_updated') {
        revision.current += 1;
        showStatus(event.status);
      }
    });

    return () => {
      cancelled = true;
      unlisten();
      if (autoApplyTimerRef.current) window.clearTimeout(autoApplyTimerRef.current);
      if (copiedTimerRef.current) window.clearTimeout(copiedTimerRef.current);
    };
  }, []);

  useEffect(() => {
    if (!showLogModal || !logListRef.current) return;
    logListRef.current.scrollTop = logListRef.current.scrollHeight;
  }, [showLogModal, appliedTls?.provisioning?.logs?.length]);

  useEffect(() => {
    if (!open && !showRestartModal && !showLogModal) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        if (showLogModal) {
          dismissLogModal(appliedTls?.provisioning?.job_id ?? null);
        } else if (showRestartModal && !restarting) {
          setShowRestartModal(false);
        } else if (open) {
          setOpen(false);
        }
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, showRestartModal, showLogModal, restarting, appliedTls?.provisioning?.job_id]);

  useEffect(() => {
    if (!open) return;
    const seen = revision.current;
    let cancelled = false;
    getRemoteAccess()
      .then((status) => {
        if (cancelled || revision.current !== seen) return;
        showStatus(status);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [open]);

  function clearPreviousLogsOptimistic() {
    setAppliedTls((prev) =>
      prev
        ? {
            ...prev,
            ready: false,
            error: undefined,
            provisioning: prev.provisioning
              ? {
                  ...prev.provisioning,
                  status: 'running',
                  logs: [],
                  error: null,
                }
              : null,
          }
        : prev
    );
  }

  async function apply(shouldRestart: boolean = false): Promise<boolean> {
    if (ephemeral) return false;
    revision.current += 1;
    const seen = revision.current;
    if (applyingRef.current) return false;
    applyingRef.current = true;
    setApplying(true);
    setCopied(false);
    if (accessMode === 'https' && !httpsCertReady) {
      clearPreviousLogsOptimistic();
    }
    const ctrl = new AbortController();
    const timer = window.setTimeout(() => ctrl.abort(), 12000);
    const targetHost = host.trim() || '127.0.0.1';
    try {
      const status = await postRemoteAccess({
        host: targetHost,
        port: Number(port) || 13457,
        protocol: accessMode,
        ...(accessMode === 'https'
          ? {
              tls_mode: tlsMode,
              tls_domain: tlsDomain.trim() || undefined,
              tls_cert_path: tlsCertPath.trim() || undefined,
              tls_key_path: tlsKeyPath.trim() || undefined,
            }
          : {}),
        token: noToken ? '' : token,
        no_token: noToken,
        apply_launch: true,
        restart: shouldRestart,
      }, ctrl.signal);
      showStatus(status);
      if (!shouldRestart && accessMode === 'http') {
        setOpen(false);
      }
      return true;
    } catch (err) {
      const aborted = err instanceof Error && err.name === 'AbortError';
      const message = err instanceof Error && !aborted ? err.message : t('remote.applyFailed');
      try {
        const fresh = await getRemoteAccess();
        if (revision.current !== seen) return false;
        showStatus(fresh);
      } catch {
        if (revision.current !== seen) return false;
      }
      if (revision.current !== seen) return false;
      setNote(message);
      return false;
    } finally {
      window.clearTimeout(timer);
      applyingRef.current = false;
      setApplying(false);
    }
  }

  async function cancelProvisioning() {
    if (tlsActionBusy) return;
    setTlsActionBusy(true);
    try {
      const next = await postRemoteTlsCancel();
      revision.current += 1;
      showStatus(next);
    } catch (err) {
      setNote(err instanceof Error ? err.message : t('remote.applyFailed'));
    } finally {
      setTlsActionBusy(false);
    }
  }

  async function retryProvisioning() {
    if (tlsActionBusy) return;
    dismissedLogJobRef.current = null;
    clearPreviousLogsOptimistic();
    setShowLogModal(true);
    setTlsActionBusy(true);
    try {
      const next = await postRemoteTlsRetry();
      revision.current += 1;
      showStatus(next);
    } catch (err) {
      setNote(err instanceof Error ? err.message : t('remote.applyFailed'));
    } finally {
      setTlsActionBusy(false);
    }
  }

  function handleApplyClick() {
    if (ephemeral) return;
    if (accessMode === 'https' && !httpsCertReady) {
      dismissedLogJobRef.current = null;
      void apply(false);
      return;
    }
    const currentHost = listenHost;
    const currentPort = Number(listenPort) || 13457;
    const targetHost = host.trim() || '127.0.0.1';
    const targetPort = Number(port) || 13457;
    const hostChanged = targetHost.toLowerCase() !== currentHost.toLowerCase();
    const portChanged = targetPort !== currentPort;
    if (hostChanged || portChanged) {
      setShowRestartModal(true);
    } else {
      void apply(false);
    }
  }

  async function triggerImmediateRestart() {
    setRestarting(true);
    const targetPortNum = Number(port) || 13457;
    const livePortNum = Number(listenPort) || 0;
    const samePort = targetPortNum === livePortNum;
    const targetToken = noToken ? '' : token;

    // 1. 发起后端保存并安全重启；后端拒绝（例如非回环地址关闭 Token）时不再转圈
    const accepted = await apply(true);
    if (!accepted) {
      setRestarting(false);
      return;
    }

    // 2. 探活地址：端口不变时走同源 /health（兼容反向代理 / 域名 / 默认 80、443 端口）；
    //    换端口时保留浏览器当前访问的主机名（禁止重定向到 0.0.0.0），只替换端口。
    let probeHost = window.location.hostname || '127.0.0.1';
    if (probeHost === '0.0.0.0') probeHost = '127.0.0.1';
    const proto = window.location.protocol || 'http:';
    const hostPart = probeHost.includes(':') && !probeHost.startsWith('[') ? `[${probeHost}]` : probeHost;
    const probeUrl = samePort ? '/health' : `${proto}//${hostPart}:${targetPortNum}/health`;

    // 跨端口即跨源，公网 IP / 域名访问时 CORS 会拦下普通 fetch；
    // no-cors 只关心「连得上」，服务起来后返回 opaque 响应，连不上则直接报错。
    const probeOnce = async (): Promise<boolean> => {
      try {
        const resp = await fetch(probeUrl, {
          signal: AbortSignal.timeout(1500),
          cache: 'no-store',
          mode: samePort ? 'same-origin' : 'no-cors',
        });
        return resp.ok || resp.type === 'opaque';
      } catch {
        return false;
      }
    };
    const sleep = (ms: number) => new Promise((r) => window.setTimeout(r, ms));

    // 3. 同端口重启时先等旧进程下线（最多 5 秒），避免探到即将退出的旧实例就提前刷新
    await sleep(500);
    if (samePort) {
      const downDeadline = Date.now() + 5000;
      while (Date.now() < downDeadline && (await probeOnce())) {
        await sleep(300);
      }
    }

    // 4. 等新实例上线（最多 45 秒，覆盖 systemd RestartSec / procd respawn 的延迟）
    const upDeadline = Date.now() + 45000;
    while (Date.now() < upDeadline) {
      if (await probeOnce()) {
        let currentToken = targetToken;
        if (!currentToken && !noToken) {
          // 统一走 getToken()：URL → 共享 localStorage → sessionStorage，
          // 避免旧标签页里 per-tab 的过期 sessionStorage 覆盖轮换后的新 token。
          currentToken = getToken();
        }
        const nextUrl = new URL(window.location.href);
        if (!samePort) nextUrl.port = String(targetPortNum);
        if (currentToken) {
          // Token 可能已更换，始终用新值覆盖
          nextUrl.searchParams.set('token', currentToken);
        } else {
          nextUrl.searchParams.delete('token');
        }
        let isDesktop = window.location.search.includes('desktop=');
        if (!isDesktop) {
          try {
            isDesktop = sessionStorage.getItem('jeikcode_desktop') === '1';
          } catch {
            /* ignore */
          }
        }
        if (isDesktop) nextUrl.searchParams.set('desktop', '1');
        window.location.href = nextUrl.toString();
        return;
      }
      await sleep(600);
    }
    setRestarting(false);
    setNote(t('remote.connectTimeout'));
  }

  async function copyText(text: string, index?: number) {
    if (!text) return;
    if (typeof index === 'number') {
      setFocusedIndex(index);
    }
    try {
      await navigator.clipboard?.writeText(text);
    } catch {
      /* fallback below */
      try {
        const el = document.createElement('textarea');
        el.value = text;
        el.style.position = 'fixed';
        el.style.opacity = '0';
        document.body.appendChild(el);
        el.select();
        document.execCommand('copy');
        document.body.removeChild(el);
      } catch {
        /* ignore */
      }
    }
    setCopied(true);
    setCopiedIndex(typeof index === 'number' ? index : null);
    if (copiedTimerRef.current) window.clearTimeout(copiedTimerRef.current);
    copiedTimerRef.current = window.setTimeout(() => {
      setCopied(false);
      setCopiedIndex(null);
    }, 1500);
  }

  const httpsCertReady = (() => {
    if (accessMode !== 'https' || !appliedTls?.ready || appliedTls.mode !== tlsMode) {
      return false;
    }
    if (tlsMode === 'acme') {
      const target = tlsDomain.trim().toLowerCase();
      return Boolean(target) && (appliedTls.domain || '').trim().toLowerCase() === target;
    }
    if (tlsMode === 'custom') {
      const c = tlsCertPath.trim();
      const k = tlsKeyPath.trim();
      return (
        Boolean(c && k) &&
        (appliedTls.cert_path || '').trim() === c &&
        (appliedTls.key_path || '').trim() === k &&
        (appliedTls.hosts?.length ?? 0) > 0
      );
    }
    return links.length > 0;
  })();

  const displayedLinks = (() => {
    const activePort = port.trim() || listenPort || '13457';
    const sourceLanLinks = lanLinks.length > 0 ? lanLinks : links;
    if (accessMode === 'http') {
      const seen = new Set<string>();
      const result: string[] = [];
      for (const item of sourceLanLinks) {
        const next = rewriteLinkScheme(item, 'http', activePort, token, noToken);
        if (!seen.has(next)) {
          seen.add(next);
          result.push(next);
        }
      }
      return result;
    }

    if (!httpsCertReady) {
      return [];
    }

    if (tlsMode === 'acme') {
      const domain = tlsDomain.trim();
      return domain ? [buildHttpsUrlForHost(domain, activePort, token, noToken)] : [];
    }

    if (tlsMode === 'custom') {
      const parsedHosts = (appliedTls?.hosts || []).map((h) => h.trim()).filter(Boolean);
      return Array.from(
        new Set(parsedHosts.map((h) => buildHttpsUrlForHost(h, activePort, token, noToken)))
      );
    }

    // 局域网自签：显示局域网 IP 链接
    const seen = new Set<string>();
    const result: string[] = [];
    for (const item of sourceLanLinks) {
      const next = rewriteLinkScheme(item, 'https', activePort, token, noToken);
      if (!seen.has(next)) {
        seen.add(next);
        result.push(next);
      }
    }
    return result;
  })();
  const safeFocusedIndex = focusedIndex < displayedLinks.length ? focusedIndex : 0;
  const provisioning = appliedTls?.provisioning ?? null;
  const provStatusLabel =
    provisioning?.status === 'running'
      ? t('remote.tlsStatusRunning')
      : provisioning?.status === 'succeeded'
        ? t('remote.tlsStatusSucceeded')
      : provisioning?.status === 'failed'
        ? t('remote.tlsStatusFailed')
        : provisioning?.status === 'cancelled'
          ? t('remote.tlsStatusCancelled')
          : '';
  const provStatusPill =
    provisioning && provisioning.status !== 'idle' ? (
      <span class={'remote-access-prov-pill is-' + provisioning.status}>
        {provisioning.status === 'running' && (
          <span class="remote-access-spinner" aria-hidden="true" />
        )}
        <span>{provStatusLabel}</span>
      </span>
    ) : null;

  const modalDialog = open && (
    <div
      class="modal-overlay remote-access-modal-overlay"
      {...backdropDismiss}
      role="dialog"
      aria-modal="true"
      aria-label={t('remote.bindTitle')}
    >
      <div
        class="modal-card remote-access-modal-card"
        onClick={(e) => e.stopPropagation()}
        onMouseDown={(e) => e.stopPropagation()}
        onPointerDown={(e) => e.stopPropagation()}
      >
        <div class="modal-header remote-streamlined-header">
          <div class="modal-title-row">
            <span class="modal-title-text">{t('remote.bindTitle')}</span>
          </div>
          <button
            type="button"
            class="modal-close-btn"
            onClick={() => setOpen(false)}
            aria-label={t('common.dismiss')}
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <line x1="18" y1="6" x2="6" y2="18" />
              <line x1="6" y1="6" x2="18" y2="18" />
            </svg>
          </button>
        </div>

        <div class="modal-body remote-access-modal-body">
          {ephemeral && (
            <div class="remote-access-note remote-access-ephemeral-note" role="note">
              {t('remote.ephemeralNotice')}
            </div>
          )}
          <div class="remote-access-row">
            <span class="remote-access-label-col">{t('remote.accessMode')}</span>
            <div class="remote-access-segmented" role="group" aria-label={t('remote.accessMode')}>
              <button
                type="button"
                class={'remote-access-seg-btn' + (accessMode === 'http' ? ' is-active' : '')}
                onClick={() => setAccessMode('http')}
              >
                {t('remote.http')}
              </button>
              <button
                type="button"
                class={'remote-access-seg-btn' + (accessMode === 'https' ? ' is-active' : '')}
                onClick={() => setAccessMode('https')}
              >
                {t('remote.https')}
              </button>
            </div>
          </div>

          <div class="remote-access-row">
            <label class="remote-access-label-col" for="remote-host-input">{t('remote.host')}</label>
            <div class="remote-access-row-controls remote-access-host-port">
              <div class="remote-access-host-group">
                <input
                  id="remote-host-input"
                  class="remote-access-host-inner-input"
                  value={host}
                  spellcheck={false}
                  placeholder="127.0.0.1 / 0.0.0.0"
                  onInput={(e) => setHost((e.target as HTMLInputElement).value.trim())}
                />
                <button
                  type="button"
                  class="remote-access-host-chip"
                  onClick={() => setHost(host === '0.0.0.0' ? '127.0.0.1' : '0.0.0.0')}
                  title="127.0.0.1 / 0.0.0.0"
                >
                  {host === '0.0.0.0' ? '127.0.0.1' : '0.0.0.0'}
                </button>
              </div>
              <div class="remote-access-port-group">
                <label class="remote-access-inline-sublabel" for="remote-port-input">{t('remote.port')}</label>
                <input
                  id="remote-port-input"
                  class="remote-access-input remote-access-port-input"
                  value={port}
                  inputMode="numeric"
                  onInput={(e) => setPort((e.target as HTMLInputElement).value.replace(/[^\d]/g, ''))}
                />
              </div>
            </div>
          </div>

          <div class="remote-access-row">
            <label class="remote-access-label-col" for="remote-token-input">{t('remote.token')}</label>
            <div class="remote-access-row-controls remote-access-token-row">
              <input
                id="remote-token-input"
                class={'remote-access-input remote-token-input' + (noToken ? ' is-blank' : '')}
                value={noToken ? '' : token}
                disabled={noToken}
                spellcheck={false}
                onInput={(e) => setToken((e.target as HTMLInputElement).value)}
              />
              <label class="remote-access-check">
                <input
                  type="checkbox"
                  checked={noToken}
                  onChange={(e) => setNoToken((e.target as HTMLInputElement).checked)}
                />
                <span>{t('remote.noToken')}</span>
              </label>
            </div>
          </div>

          {accessMode === 'https' && (
            <div class="remote-access-tls-panel">
              <div class="remote-access-row">
                <span class="remote-access-label-col">{t('remote.tlsMode')}</span>
                <div class="remote-access-row-controls remote-access-tls-mode-controls">
                  <div class="remote-access-segmented" role="group" aria-label={t('remote.tlsMode')}>
                    <button
                      type="button"
                      class={'remote-access-seg-btn' + (tlsMode === 'self_signed' ? ' is-active' : '')}
                      onClick={() => setTlsMode('self_signed')}
                    >
                      {t('remote.tlsSelfSigned')}
                    </button>
                    <button
                      type="button"
                      class={'remote-access-seg-btn' + (tlsMode === 'acme' ? ' is-active' : '')}
                      onClick={() => setTlsMode('acme')}
                    >
                      {t('remote.tlsAcme')}
                    </button>
                    <button
                      type="button"
                      class={'remote-access-seg-btn' + (tlsMode === 'custom' ? ' is-active' : '')}
                      onClick={() => setTlsMode('custom')}
                    >
                      {t('remote.tlsCustom')}
                    </button>
                  </div>
                  {httpsCertReady && (
                    <span class="remote-access-cert-ready-badge">{t('remote.tlsCertReady')}</span>
                  )}
                </div>
              </div>

              {tlsMode === 'self_signed' && (
                <div class="remote-access-tls-hint-row">
                  <span class="remote-access-tls-hint-text">{t('remote.tlsSelfSignedHint')}</span>
                </div>
              )}

              {tlsMode === 'acme' && (
                <>
                  <div class="remote-access-row remote-access-acme-row">
                    <label class="remote-access-inline-sublabel" for="remote-tls-domain">{t('remote.tlsDomain')}</label>
                    <input
                      id="remote-tls-domain"
                      class="remote-access-input"
                      value={tlsDomain}
                      placeholder="ai.example.com"
                      spellcheck={false}
                      onInput={(e) => setTlsDomain((e.target as HTMLInputElement).value)}
                    />
                  </div>
                  <div class="remote-access-tls-hint-row">
                    <span class="remote-access-tls-hint-text">{t('remote.tlsAcmeHint')}</span>
                  </div>
                </>
              )}

              {tlsMode === 'custom' && (
                <>
                  <div class="remote-access-row">
                    <label class="remote-access-label-col" for="remote-tls-cert">{t('remote.tlsCertPath')}</label>
                    <input
                      id="remote-tls-cert"
                      class="remote-access-input remote-access-flex-input"
                      value={tlsCertPath}
                      placeholder="/etc/ssl/cert.pem"
                      spellcheck={false}
                      onInput={(e) => setTlsCertPath((e.target as HTMLInputElement).value)}
                    />
                  </div>
                  <div class="remote-access-row">
                    <label class="remote-access-label-col" for="remote-tls-key">{t('remote.tlsKeyPath')}</label>
                    <input
                      id="remote-tls-key"
                      class="remote-access-input remote-access-flex-input"
                      value={tlsKeyPath}
                      placeholder="/etc/ssl/key.pem"
                      spellcheck={false}
                      onInput={(e) => setTlsKeyPath((e.target as HTMLInputElement).value)}
                    />
                  </div>
                </>
              )}

              {provisioning &&
                provisioning.status !== 'idle' &&
                (provisioning.mode === tlsMode || provisioning.status === 'running') && (
                <div class={'remote-access-prov-bar is-' + provisioning.status}>
                  <div class="remote-access-prov-info">
                    {provStatusPill}
                    {(provisioning.target_key || provisioning.target) && (
                      <span class="remote-access-prov-target">
                        {provisioning.target_key ? t(provisioning.target_key as MsgKey) : provisioning.target}
                      </span>
                    )}
                  </div>
                  <div class="remote-access-prov-actions">
                    {provisioning.status === 'running' && (
                      <button
                        type="button"
                        class="btn btn-secondary remote-access-mini-btn"
                        disabled={tlsActionBusy}
                        onClick={() => void cancelProvisioning()}
                      >
                        {t('remote.tlsStop')}
                      </button>
                    )}
                    {(provisioning.status === 'failed' || provisioning.status === 'cancelled') && (
                      <button
                        type="button"
                        class="btn btn-primary remote-access-mini-btn"
                        disabled={tlsActionBusy}
                        onClick={() => void retryProvisioning()}
                      >
                        {t('remote.tlsRetry')}
                      </button>
                    )}
                    <button
                      type="button"
                      class="btn btn-ghost remote-access-mini-btn"
                      onClick={() => {
                        dismissedLogJobRef.current = null;
                        setShowLogModal(true);
                      }}
                    >
                      {t('remote.tlsViewLog')}
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}

          {accessMode === 'https' && !httpsCertReady && provisioning?.status !== 'running' && (
            <div class={'remote-access-tls-status-pending' + (appliedTls?.error_entry || appliedTls?.error ? ' is-error' : '')}>
              {appliedTls?.error_entry
                ? resolveTlsTextEntry(t, appliedTls.error_entry)
                : appliedTls?.error || t('remote.tlsPendingApply')}
            </div>
          )}

          {displayedLinks.length > 0 && (
            <div class="remote-access-links-section">
              <div class="remote-access-links-title">{t('remote.listening')}</div>
              <ul class="remote-access-urls">
                {displayedLinks.map((item, idx) => {
                  const isFocused = idx === safeFocusedIndex;
                  const isRowCopied = idx === copiedIndex;
                  return (
                    <li key={item}>
                      <button
                        type="button"
                        class={
                          'remote-access-url-btn' +
                          (isFocused ? ' is-focused' : '') +
                          (isRowCopied ? ' is-copied' : '')
                        }
                        title={t('remote.clickToCopy')}
                        onClick={() => void copyText(item, idx)}
                      >
                        <span class="remote-access-url-text">{item}</span>
                        {isRowCopied && <span class="remote-access-url-badge">{t('remote.copied')}</span>}
                      </button>
                    </li>
                  );
                })}
              </ul>
            </div>
          )}
          {firewall === 'prompt' && <div class="remote-access-note">{t('remote.firewallPrompt')}</div>}
          {note && <div class="remote-access-note">{note}</div>}
        </div>

        <div class="modal-footer remote-access-actions">
          {displayedLinks.length > 0 && (
            <button
              type="button"
              class="btn btn-secondary"
              onClick={() => void copyText(displayedLinks[safeFocusedIndex] || displayedLinks[0], safeFocusedIndex)}
            >
              {copied ? t('remote.copied') : t('remote.copy')}
            </button>
          )}
          <button
            type="button"
            class="btn btn-primary"
            disabled={applying || ephemeral}
            title={ephemeral ? t('remote.ephemeralNotice') : undefined}
            onClick={handleApplyClick}
          >
            {t('remote.apply')}
          </button>
        </div>
      </div>
    </div>
  );

  const restartModalDialog = showRestartModal && (
    <div
      class="modal-overlay remote-access-restart-overlay"
      {...restartBackdropDismiss}
      role="dialog"
      aria-modal="true"
      style={{ zIndex: 10001 }}
    >
      <div
        class="modal-card remote-access-restart-card"
        onClick={(e) => e.stopPropagation()}
        onMouseDown={(e) => e.stopPropagation()}
        onPointerDown={(e) => e.stopPropagation()}
        style={{
          position: 'relative',
          maxWidth: '440px',
          padding: '24px',
          borderRadius: '16px',
          background: 'var(--bg-modal, rgba(28, 30, 36, 0.95))',
          backdropFilter: 'blur(16px)',
          WebkitBackdropFilter: 'blur(16px)',
          boxShadow: '0 20px 40px rgba(0, 0, 0, 0.4), 0 0 0 1px rgba(255, 255, 255, 0.1)',
        }}
      >
        {!restarting && (
          <button
            type="button"
            class="btn btn-ghost modal-close"
            onClick={() => setShowRestartModal(false)}
            aria-label={t('settings.close') || 'Close'}
            style={{
              position: 'absolute',
              top: '16px',
              right: '16px',
              padding: '6px',
              borderRadius: '8px',
              color: 'var(--text-muted, #9ca3af)',
              cursor: 'pointer',
            }}
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <line x1="18" y1="6" x2="6" y2="18" /><line x1="6" y1="6" x2="18" y2="18" />
            </svg>
          </button>
        )}
        <div style={{ textAlign: 'center', marginBottom: '18px' }}>
          <div
            style={{
              width: '54px',
              height: '54px',
              margin: '0 auto 14px',
              borderRadius: '50%',
              background: 'linear-gradient(135deg, rgba(59, 130, 246, 0.2), rgba(16, 185, 129, 0.2))',
              border: '1px solid rgba(59, 130, 246, 0.3)',
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'center',
              boxShadow: '0 0 20px rgba(59, 130, 246, 0.25)',
            }}
          >
            <svg
              width="26"
              height="26"
              viewBox="0 0 24 24"
              fill="none"
              stroke="var(--accent-color, #3b82f6)"
              stroke-width="2.2"
              stroke-linecap="round"
              stroke-linejoin="round"
              style={restarting ? { animation: 'spin 1s linear infinite' } : {}}
            >
              <path d="M21.5 2v6h-6M21.34 15.57a10 10 0 1 1-.57-8.38l5.67-5.67" />
            </svg>
          </div>
          <h3 style={{ margin: '0 0 8px', fontSize: '18px', fontWeight: 600 }}>
            {t('remote.restartPromptTitle')}
          </h3>
          <p style={{ margin: 0, fontSize: '13.5px', color: 'var(--text-muted, #9ca3af)', lineHeight: '1.5' }}>
            {t('remote.restartPromptDesc', {
              from: `${listenHost}:${listenPort}`,
              to: `${host.trim() || '127.0.0.1'}:${port.trim() || '13457'}`,
            })}
          </p>
        </div>

        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'center',
            gap: '10px',
            padding: '10px 14px',
            marginBottom: '20px',
            borderRadius: '10px',
            background: 'rgba(255, 255, 255, 0.04)',
            border: '1px solid rgba(255, 255, 255, 0.06)',
            fontSize: '13px',
            fontFamily: 'monospace',
          }}
        >
          <span style={{ color: 'var(--text-muted, #9ca3af)' }}>{listenHost}:{listenPort}</span>
          <span style={{ color: 'var(--accent-color, #3b82f6)' }}>➔</span>
          <span style={{ color: '#10b981', fontWeight: 600 }}>
            {host.trim() || '127.0.0.1'}:{port.trim() || '13457'}
          </span>
        </div>

        {restarting ? (
          <div style={{ textAlign: 'center', padding: '10px 0', color: 'var(--accent-color, #3b82f6)', fontSize: '14px', fontWeight: 500 }}>
            {t('remote.restarting')}
          </div>
        ) : (
          <div style={{ display: 'flex', gap: '10px', justifyContent: 'flex-end' }}>
            <button
              type="button"
              class="btn btn-secondary"
              onClick={() => {
                setShowRestartModal(false);
                void apply(false);
              }}
              style={{ flex: 1, padding: '9px 12px' }}
            >
              {t('remote.restartLater')}
            </button>
            <button
              type="button"
              class="btn btn-primary"
              onClick={triggerImmediateRestart}
              style={{
                flex: 1,
                padding: '9px 12px',
                background: 'linear-gradient(135deg, #2563eb, #1d4ed8)',
                boxShadow: '0 4px 14px rgba(37, 99, 235, 0.35)',
              }}
            >
              {t('remote.restartNow')}
            </button>
          </div>
        )}
      </div>
    </div>
  );

  const tlsLogModalDialog = showLogModal && (
    <div
      class="modal-overlay remote-access-log-overlay"
      {...logBackdropDismiss}
      role="dialog"
      aria-modal="true"
      aria-label={t('remote.tlsLogTitle')}
      style={{ zIndex: 10002 }}
    >
      <div
        class="modal-card remote-access-log-card"
        onClick={(e) => e.stopPropagation()}
        onMouseDown={(e) => e.stopPropagation()}
        onPointerDown={(e) => e.stopPropagation()}
      >
        <div class="modal-header remote-streamlined-header">
          <div class="modal-title-row remote-access-log-title-row">
            <span class="modal-title-text">{t('remote.tlsLogTitle')}</span>
            {provStatusPill}
          </div>
          <button
            type="button"
            class="modal-close-btn"
            onClick={() => dismissLogModal(provisioning?.job_id ?? null)}
            aria-label={t('remote.tlsClose')}
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <line x1="18" y1="6" x2="6" y2="18" /><line x1="6" y1="6" x2="18" y2="18" />
            </svg>
          </button>
        </div>

        <div class="remote-access-log-body">
          <div ref={logListRef} class="remote-access-log-box">
            {provisioning?.log_entries?.length ? (
              provisioning.log_entries.map((entry, i) => {
                const isErr = entry.level === 'error';
                const isOk = entry.level === 'ok';
                const isStop = entry.level === 'stop';
                return (
                  <div
                    key={`${provisioning.job_id}-${i}`}
                    class={
                      'remote-access-log-line' +
                      (isErr ? ' is-error' : isOk ? ' is-ok' : isStop ? ' is-stop' : '')
                    }
                  >
                    {resolveTlsTextEntry(t, entry)}
                  </div>
                );
              })
            ) : provisioning?.logs?.length ? (
              provisioning.logs.map((line, i) => {
                const isErr = line.includes('[ERR]');
                const isOk = line.includes('[OK]');
                const isStop = line.includes('[STOP]');
                return (
                  <div
                    key={`${provisioning.job_id}-${i}`}
                    class={
                      'remote-access-log-line' +
                      (isErr ? ' is-error' : isOk ? ' is-ok' : isStop ? ' is-stop' : '')
                    }
                  >
                    {line}
                  </div>
                );
              })
            ) : (
              <div class="remote-access-log-empty">{t('remote.tlsWaitingLogs')}</div>
            )}
          </div>

          {provisioning?.status === 'succeeded' && (
            <div class="remote-access-log-banner is-ok">{t('remote.tlsApplyingNow')}</div>
          )}
          {(provisioning?.error_entry || provisioning?.error) &&
            (provisioning.status === 'failed' || provisioning.status === 'cancelled') && (
              <div class="remote-access-log-banner is-error">
                {provisioning.error_entry
                  ? resolveTlsTextEntry(t, provisioning.error_entry)
                  : provisioning.error}
              </div>
            )}
        </div>

        <div class="modal-footer remote-access-actions">
          {provisioning?.status === 'running' && (
            <button
              type="button"
              class="btn btn-secondary"
              disabled={tlsActionBusy}
              onClick={() => void cancelProvisioning()}
            >
              {t('remote.tlsStop')}
            </button>
          )}
          {(provisioning?.status === 'failed' || provisioning?.status === 'cancelled') && (
            <button
              type="button"
              class="btn btn-primary"
              disabled={tlsActionBusy}
              onClick={() => void retryProvisioning()}
            >
              {t('remote.tlsRetry')}
            </button>
          )}
          <button
            type="button"
            class="btn btn-secondary"
            onClick={() => dismissLogModal(provisioning?.job_id ?? null)}
          >
            {t('remote.tlsClose')}
          </button>
        </div>
      </div>
    </div>
  );

  return (
    <div class="remote-access">
      <button
        type="button"
        class={'top-nav-btn' + (active ? ' remote-access-live' : '')}
        title={active ? `${t('remote.bindTitle')} (${listenPort})` : t('remote.bindTitle')}
        aria-label={active ? `${t('remote.bindTitle')} (${listenPort})` : t('remote.bindTitle')}
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="9" />
          <path d="M3 12h18" />
          <path d="M12 3a14 14 0 0 1 0 18" />
          <path d="M12 3a14 14 0 0 0 0 18" />
        </svg>
        {listenPort && <span class="remote-access-port-text">{listenPort}</span>}
        <span class="remote-access-label">{t('remote.bindTitle')}</span>
      </button>
      {modalDialog && (typeof document !== 'undefined' ? createPortal(modalDialog, document.body) : modalDialog)}
      {restartModalDialog && (typeof document !== 'undefined' ? createPortal(restartModalDialog, document.body) : restartModalDialog)}
      {tlsLogModalDialog && (typeof document !== 'undefined' ? createPortal(tlsLogModalDialog, document.body) : tlsLogModalDialog)}
    </div>
  );
}
