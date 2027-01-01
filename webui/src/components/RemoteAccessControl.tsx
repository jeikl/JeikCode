// The desktop process already listens on 0.0.0.0. This panel shows that
// port and the startup token. A token edit on the same port applies now.
// A different port is saved for the next launch. "No token" is not saved.

import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import { ArrowRight } from 'lucide-react';
import {
  adoptActiveWebuiToken,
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
import {
  CIDR_SCENARIOS,
  IPV4_PRESET_CIDRS,
  IPV6_PRESET_CIDRS,
  addCidrWithExclusivity,
  cidrFamily,
  ipMatchesAnyCidr,
  ipv6Prefix64,
  isIpLiteralHost,
  isLoopbackOnlyCidrs,
  isValidIpv6,
  normalizeCidrEntry,
  parseHostCidrList,
  sameCidrSet,
  toggleCidrWithExclusivity,
} from '../lib/cidrHost';
import { type MsgKey } from '../i18n';
import { useBackdropDismiss } from '../lib/backdropDismiss';
import { copyTextToClipboard } from '../lib/clipboard';
import {
  commitDesktopTokenTrust,
  isDesktopShell,
  prepareDesktopTokenTrust,
  revertDesktopTokenTrust,
} from '../lib/desktopTrust';
import { onGlobalEvent } from '../lib/globalEvents';
import { getPageZoom } from '../lib/pageZoom';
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
  const [hostDraft, setHostDraft] = useState('');
  const [hostError, setHostError] = useState<string | null>(null);
  const [hostMenuOpen, setHostMenuOpen] = useState(false);
  const [detectedIpv4, setDetectedIpv4] = useState<string[]>([]);
  const [detectedIpv6, setDetectedIpv6] = useState<string[]>([]);
  const [hostPopoverPos, setHostPopoverPos] = useState<{
    top: number;
    left: number;
    width: number;
    maxHeight: number;
  } | null>(null);
  const hostBoxRef = useRef<HTMLDivElement | null>(null);
  const hostInputRef = useRef<HTMLInputElement | null>(null);
  const hostPopoverRef = useRef<HTMLDivElement | null>(null);
  const currentUrlPort = (typeof window !== 'undefined' && window.location.port) ? window.location.port : '13457';
  const [port, setPort] = useState(currentUrlPort);
  const [token, setToken] = useState('');
  const [appliedToken, setAppliedToken] = useState('');
  const [launchMode, setLaunchMode] = useState('');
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
  const [restartShowsDesktopLock, setRestartShowsDesktopLock] = useState(false);
  const [showDesktopLockModal, setShowDesktopLockModal] = useState(false);
  const [pendingLockAction, setPendingLockAction] = useState<'apply' | 'restart'>('apply');
  const [lockTokenCopied, setLockTokenCopied] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const [activeSessionCount, setActiveSessionCount] = useState(0);
  const [pendingRestart, setPendingRestart] = useState(false);
  const [showLogModal, setShowLogModal] = useState(false);
  const [tlsActionBusy, setTlsActionBusy] = useState(false);
  const applyingRef = useRef(false);
  const copiedTimerRef = useRef<number | null>(null);
  const lockCopiedTimerRef = useRef<number | null>(null);
  const autoApplyTimerRef = useRef<number | null>(null);
  const logListRef = useRef<HTMLDivElement | null>(null);
  const lastProvStatusRef = useRef<Map<string, RemoteTlsProvisioningStatus>>(new Map());
  const dismissedLogJobRef = useRef<string | null>(null);
  const revision = useRef(0);

  // 遮罩空白处点击关闭：仅在「按下」与「松开」都落在遮罩本身时生效，避免拖拽划词误关。
  const backdropDismiss = useBackdropDismiss(() => setOpen(false), { stopPropagation: true });
  const restartBackdropDismiss = useBackdropDismiss(() => {
    if (!restarting) {
      setShowRestartModal(false);
      setRestartShowsDesktopLock(false);
    }
  }, { stopPropagation: true });
  const desktopLockBackdropDismiss = useBackdropDismiss(() => {
    setShowDesktopLockModal(false);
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
    const normalizeDetectedList = (items?: string[] | null): string[] => {
      if (!Array.isArray(items)) return [];
      const seen = new Set<string>();
      const out: string[] = [];
      for (const raw of items) {
        const canonical = normalizeCidrEntry(raw).cidr;
        if (canonical && !seen.has(canonical)) {
          seen.add(canonical);
          out.push(canonical);
        }
      }
      return out;
    };
    setDetectedIpv4(normalizeDetectedList(status.detected_ipv4));
    setDetectedIpv6(normalizeDetectedList(status.detected_ipv6));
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
    if (typeof status.token === 'string') setAppliedToken(status.token);
    setLaunchMode(status.launch_mode || '');
    setActiveSessionCount(status.active_session_count ?? 0);
    setPendingRestart(Boolean(status.pending_restart));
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
        if (hostMenuOpen) {
          setHostMenuOpen(false);
        } else if (showLogModal) {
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
  }, [open, showRestartModal, showLogModal, restarting, hostMenuOpen, appliedTls?.provisioning?.job_id]);

  useEffect(() => {
    if (!open) {
      setHostMenuOpen(false);
      setHostDraft('');
      setHostError(null);
      return;
    }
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

  const hostEntries = useMemo(() => parseHostCidrList(host), [host]);
  const loopbackOnly = useMemo(() => isLoopbackOnlyCidrs(hostEntries), [hostEntries]);
  const bareIpv6Candidate = useMemo(() => {
    const trimmed = hostDraft.trim().replace(/^\[|\]$/g, '');
    if (!trimmed.includes(':') || trimmed.includes('/') || !isValidIpv6(trimmed)) return null;
    return { raw: trimmed, subnet64: ipv6Prefix64(trimmed) };
  }, [hostDraft]);
  const currentClientIp = typeof window !== 'undefined' ? window.location.hostname || '' : '';
  const clientOutsideScope = useMemo(() => {
    if (hostEntries.length === 0 || !isIpLiteralHost(currentClientIp)) return false;
    return !ipMatchesAnyCidr(currentClientIp, hostEntries);
  }, [hostEntries, currentClientIp]);

  useEffect(() => {
    if (!hostMenuOpen || !open) {
      setHostPopoverPos(null);
      return;
    }
    const updatePos = () => {
      const el = hostBoxRef.current;
      if (!el) return;
      const zoom = getPageZoom() || 1.0;
      const vv = window.visualViewport;
      const vpLeft = (vv?.offsetLeft ?? 0) / zoom;
      const vpTop = (vv?.offsetTop ?? 0) / zoom;
      const vpWidth = (vv?.width ?? window.innerWidth) / zoom;
      const vpHeight = (vv?.height ?? window.innerHeight) / zoom;
      const margin = 12;
      const rect = el.getBoundingClientRect();
      const boxLeft = rect.left / zoom;
      const boxTop = rect.top / zoom;
      const boxBottom = rect.bottom / zoom;
      const boxWidth = rect.width / zoom;
      const minPreferred = vpWidth <= 520 ? vpWidth - margin * 2 : 460;
      const width = Math.max(220, Math.min(Math.max(boxWidth, minPreferred), vpWidth - margin * 2));
      const left = Math.max(
        vpLeft + margin,
        Math.min(boxLeft, vpLeft + vpWidth - width - margin),
      );
      const spaceBelow = vpTop + vpHeight - boxBottom - margin - 6;
      const spaceAbove = boxTop - vpTop - margin - 6;
      const openBelow = spaceBelow >= 220 || spaceBelow >= spaceAbove;
      const maxHeight = Math.max(160, Math.min(390, openBelow ? spaceBelow : spaceAbove));
      const top = openBelow
        ? boxBottom + 6
        : Math.max(vpTop + margin, boxTop - maxHeight - 6);
      setHostPopoverPos({
        top: Math.round(top),
        left: Math.round(left),
        width: Math.round(width),
        maxHeight: Math.round(maxHeight),
      });
    };
    updatePos();
    const rafId = window.requestAnimationFrame(updatePos);
    window.addEventListener('resize', updatePos);
    window.addEventListener('scroll', updatePos, true);
    window.addEventListener('jeikcode:zoom_change', updatePos);
    const vv = window.visualViewport;
    vv?.addEventListener('resize', updatePos);
    vv?.addEventListener('scroll', updatePos);
    const ro = typeof ResizeObserver !== 'undefined'
      ? new ResizeObserver(updatePos)
      : null;
    if (ro && hostBoxRef.current) {
      ro.observe(hostBoxRef.current);
      const modalCard = hostBoxRef.current.closest('.remote-access-modal-card');
      if (modalCard) ro.observe(modalCard);
    }
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (hostBoxRef.current?.contains(target) || hostPopoverRef.current?.contains(target)) return;
      setHostMenuOpen(false);
    };
    // Capture 阶段监听：避免 .remote-access-modal-card 的 stopPropagation 吞掉弹窗内其他区域的点击。
    document.addEventListener('mousedown', onDown, true);
    return () => {
      window.cancelAnimationFrame(rafId);
      window.removeEventListener('resize', updatePos);
      window.removeEventListener('scroll', updatePos, true);
      window.removeEventListener('jeikcode:zoom_change', updatePos);
      vv?.removeEventListener('resize', updatePos);
      vv?.removeEventListener('scroll', updatePos);
      ro?.disconnect();
      document.removeEventListener('mousedown', onDown, true);
    };
  }, [hostMenuOpen, open, hostEntries.length, accessMode, tlsMode, hostError, clientOutsideScope]);

  const setHostEntries = (next: string[]) => {
    setHost(next.join(','));
    setHostError(null);
  };

  const commitHostDraft = (override?: string) => {
    const raw = (override ?? hostDraft).trim();
    if (!raw) return;
    let next = hostEntries;
    for (const piece of raw.split(',')) {
      const part = piece.trim();
      if (!part) continue;
      if (part.toLowerCase() === 'localhost') {
        next = addCidrWithExclusivity(addCidrWithExclusivity(next, '127.0.0.1/32'), '::1/128');
        continue;
      }
      const norm = normalizeCidrEntry(part);
      if (!norm.cidr) {
        setHostError(
          norm.invalidReason === 'prefix_v4'
            ? t('remote.cidrErrPrefixV4')
            : norm.invalidReason === 'prefix_v6'
              ? t('remote.cidrErrPrefixV6')
              : norm.invalidReason === 'ipv6'
                ? t('remote.cidrErrIpv6', { value: part })
                : t('remote.cidrErrInvalid', { value: part }),
        );
        return;
      }
      next = addCidrWithExclusivity(next, norm.cidr);
    }
    setHostEntries(next);
    setHostDraft('');
  };

  const cidrPresetDesc = (cidr: string): string => {
    if (cidr === '0.0.0.0/0') return t('remote.cidrDescAllV4');
    if (cidr === '127.0.0.1/32') return t('remote.cidrDescLoopback');
    if (cidr === '192.168.0.0/16') return t('remote.cidrDescPrivate192');
    if (cidr === '10.0.0.0/8') return t('remote.cidrDescPrivate10');
    if (cidr === '172.16.0.0/12') return t('remote.cidrDescPrivate172');
    if (cidr === '::/0') return t('remote.cidrDescAllV6');
    if (cidr === '::1/128') return t('remote.cidrDescLoopback');
    if (cidr === 'fc00::/7') return t('remote.cidrDescV6Ula');
    if (cidr === 'fe80::/10') return t('remote.cidrDescV6LinkLocal');
    if (cidr.endsWith('/64')) return t('remote.cidrDescDetectedSubnet');
    if (cidr.endsWith('/24')) return t('remote.cidrDescDetectedSubnet');
    return t('remote.cidrDescDetectedHost');
  };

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

  async function apply(
    shouldRestart: boolean = false,
    opts?: { restartWhenIdle?: boolean; cancelPendingRestart?: boolean },
  ): Promise<boolean> {
    if (ephemeral) return false;
    revision.current += 1;
    const seen = revision.current;
    if (applyingRef.current) return false;
    applyingRef.current = true;
    setApplying(true);
    setCopied(false);
    const restartWhenIdle = Boolean(opts?.restartWhenIdle);
    const cancelPendingRestart = Boolean(opts?.cancelPendingRestart);
    if (accessMode === 'https' && !httpsCertReady && !cancelPendingRestart) {
      clearPreviousLogsOptimistic();
    }
    const ctrl = new AbortController();
    const timer = window.setTimeout(() => ctrl.abort(), 12000);
    const targetHost = host.trim() || '127.0.0.1';
    const targetPortNum = Number(port) || 13457;
    const sameEndpoint =
      targetHost.toLowerCase() === listenHost.toLowerCase() &&
      targetPortNum === (Number(listenPort) || 13457);
    const desktopInitiated = isDesktopShell();
    const preparedDesktopToken =
      desktopInitiated && !cancelPendingRestart && !noToken ? token.trim() : '';
    let preparedTrust = false;
    try {
      if (preparedDesktopToken) {
        preparedTrust = await prepareDesktopTokenTrust(preparedDesktopToken);
      }
      const status = await postRemoteAccess({
        host: targetHost,
        port: targetPortNum,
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
        apply_launch: !cancelPendingRestart,
        restart: shouldRestart,
        restart_when_idle: restartWhenIdle,
        cancel_pending_restart: cancelPendingRestart,
      }, ctrl.signal);
      if (desktopInitiated && !cancelPendingRestart && !noToken && status.token) {
        await commitDesktopTokenTrust(status.token);
      } else if (preparedTrust) {
        await revertDesktopTokenTrust();
      }
      if (
        !cancelPendingRestart &&
        !shouldRestart &&
        !restartWhenIdle &&
        sameEndpoint &&
        !noToken &&
        status.token
      ) {
        // 发起 Token 热更新的当前窗口/标签页立即接管新凭据，避免把自己锁死；
        // 其他所有设备/旧标签页仍会立即收到 401 并全屏锁定。
        adoptActiveWebuiToken(status.token);
      }
      showStatus(status);
      if (!shouldRestart && !restartWhenIdle && !cancelPendingRestart && accessMode === 'http') {
        setOpen(false);
      }
      return true;
    } catch (err) {
      if (preparedTrust) {
        await revertDesktopTokenTrust();
      }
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
    if (hostDraft.trim()) {
      commitHostDraft();
      return;
    }
    if (hostEntries.length === 0) {
      setHostError(t('remote.cidrErrEmpty'));
      return;
    }
    if (noToken && !loopbackOnly) {
      setHostError(t('remote.cidrErrTokenRequired'));
      return;
    }
    if (accessMode === 'https' && !httpsCertReady) {
      dismissedLogJobRef.current = null;
      void apply(false);
      return;
    }
    const currentHost = listenHost;
    const currentPort = Number(listenPort) || 13457;
    const targetHost = hostEntries.join(',');
    const targetPort = Number(port) || 13457;
    const hostChanged = targetHost.toLowerCase() !== currentHost.toLowerCase();
    const portChanged = targetPort !== currentPort;
    const nextToken = token.trim();
    const willLockDesktop =
      launchMode === 'desktop' &&
      !isDesktopShell() &&
      !noToken &&
      Boolean(nextToken) &&
      nextToken !== appliedToken.trim();
    if (hostChanged || portChanged) {
      void (async () => {
        let liveCount = activeSessionCount;
        try {
          const fresh = await getRemoteAccess();
          liveCount = fresh.active_session_count ?? 0;
          setActiveSessionCount(liveCount);
          setPendingRestart(Boolean(fresh.pending_restart));
        } catch {
          /* fall back to last known count */
        }
        if (liveCount === 0) {
          if (willLockDesktop) {
            setLockTokenCopied(false);
            setPendingLockAction('restart');
            setShowDesktopLockModal(true);
          } else {
            void triggerImmediateRestart();
          }
        } else {
          setLockTokenCopied(false);
          setRestartShowsDesktopLock(willLockDesktop);
          setShowRestartModal(true);
        }
      })();
    } else if (willLockDesktop) {
      setLockTokenCopied(false);
      setPendingLockAction('apply');
      setShowDesktopLockModal(true);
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
    const ok = await copyTextToClipboard(text);
    if (!ok) return;
    setCopied(true);
    setCopiedIndex(typeof index === 'number' ? index : null);
    if (copiedTimerRef.current) window.clearTimeout(copiedTimerRef.current);
    copiedTimerRef.current = window.setTimeout(() => {
      setCopied(false);
      setCopiedIndex(null);
    }, 1500);
  }

  async function copyPendingLockToken() {
    const clean = token.trim();
    if (!clean) return;
    const ok = await copyTextToClipboard(clean);
    if (!ok) return;
    setLockTokenCopied(true);
    if (lockCopiedTimerRef.current) window.clearTimeout(lockCopiedTimerRef.current);
    lockCopiedTimerRef.current = window.setTimeout(() => {
      setLockTokenCopied(false);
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
    const listeningEntries = parseHostCidrList(listenHost);
    const listeningLoopback = isLoopbackOnlyCidrs(listeningEntries);
    const sourceLanLinks = lanLinks.length > 0 ? lanLinks : links;
    const loopbackLinks = (scheme: 'http' | 'https') => {
      const out: string[] = [];
      const allowV4 = listeningEntries.length === 0 || ipMatchesAnyCidr('127.0.0.1', listeningEntries);
      const allowV6 = listeningEntries.length === 0 || ipMatchesAnyCidr('::1', listeningEntries);
      if (allowV4) out.push(rewriteLinkScheme(`${scheme}://127.0.0.1/`, scheme, activePort, token, noToken));
      if (allowV6) out.push(rewriteLinkScheme(`${scheme}://[::1]/`, scheme, activePort, token, noToken));
      return out;
    };
    if (accessMode === 'http') {
      if (listeningLoopback) {
        return loopbackLinks('http');
      }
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

    // 局域网自签：显示局域网 IP 链接；仅本机模式补 IPv4/IPv6 回环链接方便复制
    if (listeningLoopback) {
      return loopbackLinks('https');
    }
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
                onClick={() => {
                  setHostMenuOpen(false);
                  setAccessMode('http');
                }}
              >
                {t('remote.http')}
              </button>
              <button
                type="button"
                class={'remote-access-seg-btn' + (accessMode === 'https' ? ' is-active' : '')}
                onClick={() => {
                  setHostMenuOpen(false);
                  setAccessMode('https');
                }}
              >
                {t('remote.https')}
              </button>
            </div>
          </div>

          <div class="remote-access-row remote-access-host-row">
            <label class="remote-access-label-col" for="remote-host-input">{t('remote.host')}</label>
            <div class="remote-access-row-controls remote-access-host-port-chips">
              <div class="remote-access-chip-field">
                <div
                  ref={hostBoxRef}
                  class={
                    'remote-access-chip-box' +
                    (hostMenuOpen ? ' is-open' : '') +
                    (hostError ? ' has-error' : '')
                  }
                  onClick={() => {
                    hostInputRef.current?.focus();
                    setHostMenuOpen(true);
                  }}
                >
                  <div class="remote-access-chip-list">
                    {hostEntries.map((cidr) => (
                      <span
                        key={cidr}
                        class={'remote-access-chip ' + (cidrFamily(cidr) === 'v6' ? 'is-v6' : 'is-v4')}
                        title={cidr}
                      >
                        <span class="remote-access-chip-cidr">{cidr}</span>
                        <button
                          type="button"
                          class="remote-access-chip-remove"
                          aria-label={cidr}
                          onClick={(e) => {
                            e.stopPropagation();
                            setHostEntries(hostEntries.filter((item) => item !== cidr));
                          }}
                        >
                          <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <line x1="18" y1="6" x2="6" y2="18" />
                            <line x1="6" y1="6" x2="18" y2="18" />
                          </svg>
                        </button>
                      </span>
                    ))}
                    <input
                      id="remote-host-input"
                      ref={hostInputRef}
                      name="jeikcode_listen_cidr_filter"
                      class={'remote-access-chip-input' + (hostEntries.length === 0 ? ' is-empty' : '')}
                      style={
                        hostDraft
                          ? {
                              width: `${Math.max(3, hostDraft.length + 1.5)}ch`,
                              minWidth: `${Math.min(220, Math.max(32, (hostDraft.length + 2) * 7.5))}px`,
                            }
                          : undefined
                      }
                      value={hostDraft}
                      autoComplete="off"
                      autoCorrect="off"
                      autoCapitalize="none"
                      aria-autocomplete="none"
                      data-lpignore="true"
                      data-1p-ignore="true"
                      data-form-type="other"
                      spellcheck={false}
                      placeholder={hostEntries.length === 0 ? '0.0.0.0/0 · 192.168.0.0/16' : ''}
                      onFocus={() => setHostMenuOpen(true)}
                      onInput={(e) => {
                        setHostDraft((e.target as HTMLInputElement).value);
                        if (hostError) setHostError(null);
                      }}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' || e.key === ',') {
                          e.preventDefault();
                          commitHostDraft();
                        } else if (e.key === 'Backspace' && !hostDraft && hostEntries.length > 0) {
                          setHostEntries(hostEntries.slice(0, -1));
                        }
                      }}
                    />
                  </div>
                  <button
                    type="button"
                    class={'remote-access-chip-toggle' + (hostMenuOpen ? ' is-open' : '')}
                    aria-label={t('remote.cidrToggleMenu')}
                    aria-expanded={hostMenuOpen}
                    onClick={(e) => {
                      e.stopPropagation();
                      setHostMenuOpen((v) => !v);
                    }}
                  >
                    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <polyline points="6 9 12 15 18 9" />
                    </svg>
                  </button>
                </div>

                {bareIpv6Candidate && (
                  <div class="remote-access-v6-assist">
                    <span>{t('remote.cidrV6Assist')}</span>
                    <button
                      type="button"
                      class="remote-access-v6-assist-btn"
                      onClick={() => commitHostDraft(`${bareIpv6Candidate.raw}/128`)}
                    >
                      {t('remote.cidrV6Single')}
                    </button>
                    {bareIpv6Candidate.subnet64 && (
                      <button
                        type="button"
                        class="remote-access-v6-assist-btn"
                        onClick={() => commitHostDraft(bareIpv6Candidate.subnet64!)}
                      >
                        {t('remote.cidrV6Subnet', { subnet: bareIpv6Candidate.subnet64 })}
                      </button>
                    )}
                  </div>
                )}

                {hostError && (
                  <div class="remote-access-cidr-summary is-error">
                    {hostError}
                  </div>
                )}

                {clientOutsideScope && !hostError && (
                  <div class="remote-access-cidr-warn">
                    {t('remote.cidrSelfLockoutWarn', { ip: currentClientIp })}
                  </div>
                )}
              </div>

              <div class="remote-access-port-group remote-access-port-top">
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
                  {!hostEntries.includes('0.0.0.0/0') && !hostEntries.includes('::/0') && (
                    <div class="remote-access-cidr-warn">{t('remote.tlsAcmeLanWarn')}</div>
                  )}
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

              {pendingRestart && (
                <div class="remote-access-cidr-warn" style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '8px' }}>
                  <span>{t('remote.pendingRestartBanner', { count: activeSessionCount })}</span>
                  <button
                    type="button"
                    class="remote-access-bare-btn"
                    onClick={() => void apply(false, { cancelPendingRestart: true })}
                  >
                    {t('remote.pendingRestartCancel')}
                  </button>
                </div>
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

  const desktopLockWarningBlock = (
    <div
      style={{
        marginBottom: '16px',
        padding: '12px',
        borderRadius: '10px',
        background: 'rgba(245, 158, 11, 0.1)',
        border: '1px solid rgba(245, 158, 11, 0.35)',
        display: 'flex',
        flexDirection: 'column',
        gap: '10px',
      }}
    >
      <div
        style={{
          fontSize: '12.5px',
          lineHeight: '1.5',
          color: '#fbbf24',
        }}
      >
        {t('remote.desktopLockWarning')}
      </div>
      <div style={{ display: 'flex', gap: '8px', alignItems: 'center' }}>
        <input
          type="text"
          readOnly
          value={token.trim()}
          onFocus={(e) => (e.target as HTMLInputElement).select()}
          style={{
            flex: 1,
            minWidth: 0,
            padding: '6px 10px',
            borderRadius: '8px',
            border: '1px solid rgba(245, 158, 11, 0.35)',
            background: 'rgba(0, 0, 0, 0.25)',
            color: 'var(--text-primary, #f3f4f6)',
            fontFamily: 'monospace',
            fontSize: '12.5px',
          }}
        />
        <button
          type="button"
          class="btn btn-secondary"
          onClick={() => void copyPendingLockToken()}
          style={{ whiteSpace: 'nowrap', padding: '6px 10px' }}
        >
          {lockTokenCopied ? t('remote.copied') : t('remote.copyToken')}
        </button>
      </div>
    </div>
  );

  const desktopLockModalDialog = showDesktopLockModal && (
    <div
      class="modal-overlay remote-access-restart-overlay"
      {...desktopLockBackdropDismiss}
      role="dialog"
      aria-modal="true"
      aria-label={t('remote.desktopLockTitle')}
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
          padding: '22px 24px',
          borderRadius: '16px',
          background: 'var(--bg-modal, rgba(28, 30, 36, 0.95))',
          backdropFilter: 'blur(16px)',
          WebkitBackdropFilter: 'blur(16px)',
          boxShadow: '0 20px 40px rgba(0, 0, 0, 0.4), 0 0 0 1px rgba(255, 255, 255, 0.1)',
        }}
      >
        <h3 style={{ margin: '0 0 14px', fontSize: '16.5px', fontWeight: 600 }}>
          {t('remote.desktopLockTitle')}
        </h3>
        {desktopLockWarningBlock}
        <div style={{ display: 'flex', gap: '8px', justifyContent: 'flex-end' }}>
          <button
            type="button"
            class="btn btn-secondary"
            onClick={() => setShowDesktopLockModal(false)}
          >
            {t('remote.restartCancel')}
          </button>
          <button
            type="button"
            class="btn btn-primary"
            onClick={() => {
              const action = pendingLockAction;
              setShowDesktopLockModal(false);
              if (action === 'restart') {
                void triggerImmediateRestart();
              } else {
                void apply(false);
              }
            }}
          >
            {t('remote.desktopLockConfirm')}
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
            {t('remote.restartBusyTitle')}
          </h3>
          <p style={{ margin: 0, fontSize: '13.5px', color: 'var(--text-muted, #9ca3af)', lineHeight: '1.5' }}>
            {t('remote.restartBusyDesc', { count: activeSessionCount })}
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
          <ArrowRight size={14} strokeWidth={2} style={{ color: 'var(--accent-color, #3b82f6)', flexShrink: 0 }} aria-hidden="true" />
          <span style={{ color: '#10b981', fontWeight: 600 }}>
            {host.trim() || '127.0.0.1'}:{port.trim() || '13457'}
          </span>
        </div>

        {restartShowsDesktopLock && desktopLockWarningBlock}

        {restarting ? (
          <div style={{ textAlign: 'center', padding: '10px 0', color: 'var(--accent-color, #3b82f6)', fontSize: '14px', fontWeight: 500 }}>
            {t('remote.restarting')}
          </div>
        ) : (
          <div style={{ display: 'flex', gap: '8px', justifyContent: 'flex-end', flexWrap: 'wrap' }}>
            <button
              type="button"
              class="btn btn-secondary"
              onClick={() => {
                setShowRestartModal(false);
                setRestartShowsDesktopLock(false);
              }}
              style={{ padding: '9px 12px' }}
            >
              {t('remote.restartCancel')}
            </button>
            <button
              type="button"
              class="btn btn-secondary"
              onClick={() => {
                setShowRestartModal(false);
                setRestartShowsDesktopLock(false);
                void apply(false, { restartWhenIdle: true });
              }}
              style={{ flex: 1, padding: '9px 12px', whiteSpace: 'nowrap' }}
            >
              {t('remote.restartWhenIdle')}
            </button>
            <button
              type="button"
              class="btn btn-primary"
              onClick={() => {
                setRestartShowsDesktopLock(false);
                void triggerImmediateRestart();
              }}
              style={{
                padding: '9px 12px',
                whiteSpace: 'nowrap',
                background: 'linear-gradient(135deg, #2563eb, #1d4ed8)',
                boxShadow: '0 4px 14px rgba(37, 99, 235, 0.35)',
              }}
            >
              {t('remote.restartForce')}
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

  const hostPopoverDialog = open && hostMenuOpen && hostPopoverPos && (
    <div
      ref={hostPopoverRef}
      class="remote-access-dual-popover"
      style={{
        top: `${hostPopoverPos.top}px`,
        left: `${hostPopoverPos.left}px`,
        width: `${hostPopoverPos.width}px`,
        maxHeight: `${hostPopoverPos.maxHeight}px`,
      }}
      onClick={(e) => e.stopPropagation()}
      onMouseDown={(e) => e.stopPropagation()}
    >
      <div class="remote-access-preset-bar">
        <span class="remote-access-preset-label">{t('remote.cidrPresets')}</span>
        {(
          [
            ['loopback', 'remote.cidrPresetLoopback', false],
            ['lan', 'remote.cidrPresetLan', false],
            ['all', 'remote.cidrPresetAll', true],
          ] as const
        ).map(([id, labelKey, warn]) => {
          const cidrs = CIDR_SCENARIOS[id];
          const isMatch = sameCidrSet(hostEntries, cidrs);
          return (
            <button
              key={id}
              type="button"
              class={
                'remote-access-preset-btn' +
                (isMatch ? ' is-active' : '') +
                (warn ? ' is-warn' : '')
              }
              onClick={() => setHostEntries([...cidrs])}
            >
              {t(labelKey)}
            </button>
          );
        })}
      </div>

      <div class="remote-access-dual-grid">
        <div class="remote-access-dual-col">
          <div class="remote-access-dual-col-head">
            <span>IPv4</span>
          </div>
          {IPV4_PRESET_CIDRS.map((cidr) => {
            const selected = hostEntries.includes(cidr);
            return (
              <button
                key={cidr}
                type="button"
                class={'remote-access-dual-opt' + (selected ? ' is-selected' : '')}
                onClick={() => setHostEntries(toggleCidrWithExclusivity(hostEntries, cidr))}
              >
                <span class="remote-access-dual-opt-main">
                  <span class="remote-access-dual-opt-cidr">{cidr}</span>
                  <span class="remote-access-dual-opt-desc">{cidrPresetDesc(cidr)}</span>
                </span>
                <span class="remote-access-dual-opt-check" aria-hidden="true">
                  {selected && (
                    <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
                      <polyline points="20 6 9 17 4 12" />
                    </svg>
                  )}
                </span>
              </button>
            );
          })}
          {detectedIpv4.length > 0 && (
            <>
              <div class="remote-access-dual-subhead">{t('remote.cidrDetected')}</div>
              {detectedIpv4.map((cidr) => {
                const canonical = normalizeCidrEntry(cidr).cidr ?? cidr;
                const selected = hostEntries.includes(canonical);
                return (
                  <button
                    key={canonical}
                    type="button"
                    title={canonical}
                    class={'remote-access-dual-opt' + (selected ? ' is-selected' : '')}
                    onClick={() => setHostEntries(toggleCidrWithExclusivity(hostEntries, canonical))}
                  >
                    <span class="remote-access-dual-opt-main">
                      <span class="remote-access-dual-opt-cidr">{canonical}</span>
                      <span class="remote-access-dual-opt-desc">{cidrPresetDesc(canonical)}</span>
                    </span>
                    <span class="remote-access-dual-opt-check" aria-hidden="true">
                      {selected && (
                        <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
                          <polyline points="20 6 9 17 4 12" />
                        </svg>
                      )}
                    </span>
                  </button>
                );
              })}
            </>
          )}
        </div>

        <div class="remote-access-dual-col">
          <div class="remote-access-dual-col-head">
            <span>IPv6</span>
          </div>
          {IPV6_PRESET_CIDRS.map((cidr) => {
            const selected = hostEntries.includes(cidr);
            return (
              <button
                key={cidr}
                type="button"
                class={'remote-access-dual-opt is-v6' + (selected ? ' is-selected' : '')}
                onClick={() => setHostEntries(toggleCidrWithExclusivity(hostEntries, cidr))}
              >
                <span class="remote-access-dual-opt-main">
                  <span class="remote-access-dual-opt-cidr">{cidr}</span>
                  <span class="remote-access-dual-opt-desc">{cidrPresetDesc(cidr)}</span>
                </span>
                <span class="remote-access-dual-opt-check" aria-hidden="true">
                  {selected && (
                    <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
                      <polyline points="20 6 9 17 4 12" />
                    </svg>
                  )}
                </span>
              </button>
            );
          })}
          {detectedIpv6.length > 0 && (
            <>
              <div class="remote-access-dual-subhead">{t('remote.cidrDetected')}</div>
              {detectedIpv6.map((cidr) => {
                const canonical = normalizeCidrEntry(cidr).cidr ?? cidr;
                const selected = hostEntries.includes(canonical);
                return (
                  <button
                    key={canonical}
                    type="button"
                    title={canonical}
                    class={'remote-access-dual-opt is-v6' + (selected ? ' is-selected' : '')}
                    onClick={() => setHostEntries(toggleCidrWithExclusivity(hostEntries, canonical))}
                  >
                    <span class="remote-access-dual-opt-main">
                      <span class="remote-access-dual-opt-cidr">{canonical}</span>
                      <span class="remote-access-dual-opt-desc">{cidrPresetDesc(canonical)}</span>
                    </span>
                    <span class="remote-access-dual-opt-check" aria-hidden="true">
                      {selected && (
                        <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
                          <polyline points="20 6 9 17 4 12" />
                        </svg>
                      )}
                    </span>
                  </button>
                );
              })}
            </>
          )}
        </div>
      </div>

      <div class="remote-access-dual-foot">
        <span>{t('remote.cidrManualHint')}</span>
        <button
          type="button"
          class="remote-access-dual-done"
          onClick={() => setHostMenuOpen(false)}
        >
          {t('remote.cidrDone')}
        </button>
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
      {hostPopoverDialog && (typeof document !== 'undefined' ? createPortal(hostPopoverDialog, document.body) : hostPopoverDialog)}
      {restartModalDialog && (typeof document !== 'undefined' ? createPortal(restartModalDialog, document.body) : restartModalDialog)}
      {desktopLockModalDialog && (typeof document !== 'undefined' ? createPortal(desktopLockModalDialog, document.body) : desktopLockModalDialog)}
      {tlsLogModalDialog && (typeof document !== 'undefined' ? createPortal(tlsLogModalDialog, document.body) : tlsLogModalDialog)}
    </div>
  );
}
