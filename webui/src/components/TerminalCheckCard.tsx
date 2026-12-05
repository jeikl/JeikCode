import { useCallback, useEffect, useState } from 'preact/hooks';
import { useSettings } from '../settings';
import {
  getTerminalCliStatus,
  hasTerminalCliIpc,
  probeTerminalCliAvailable,
  repairTerminalPath,
  type TerminalCliState,
  type TerminalCliStatus,
} from '../lib/terminalCli';

function IconTerminal({ size = 16 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <polyline points="4 17 10 11 4 5" />
      <line x1="12" y1="19" x2="20" y2="19" />
    </svg>
  );
}

function IconRefresh({ size = 15 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M21 12a9 9 0 1 1-3-6.7" />
      <polyline points="21 3 21 9 15 9" />
    </svg>
  );
}

function IconCopy({ size = 13 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="9" y="9" width="13" height="13" rx="2" />
      <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
    </svg>
  );
}

function IconCheck({ size = 13 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <polyline points="20 6 9 17 4 12" />
    </svg>
  );
}

function IconAlertTriangle({ size = 12 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z" />
      <line x1="12" y1="9" x2="12" y2="13" />
      <line x1="12" y1="17" x2="12.01" y2="17" />
    </svg>
  );
}

function IconWrench({ size = 14 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z" />
    </svg>
  );
}

function dotClass(state: string): string {
  switch (state) {
    case 'owned_current':
      return 'is-ok';
    case 'owned_outdated':
    case 'external_newer':
    case 'path_missing':
      return 'is-warn';
    case 'error':
      return 'is-danger';
    case 'external':
    case 'package_managed':
      return 'is-neutral';
    default:
      return 'is-muted';
  }
}

export function TerminalCheckCard() {
  const { t } = useSettings();
  const [status, setStatus] = useState<TerminalCliStatus | null>(null);
  const [loading, setLoading] = useState(false);
  const [repairing, setRepairing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [available, setAvailable] = useState(
    () => typeof window !== 'undefined' && hasTerminalCliIpc(),
  );

  useEffect(() => {
    if (available || typeof window === 'undefined') return;
    let cancelled = false;
    void probeTerminalCliAvailable().then((ok) => {
      if (!cancelled && ok) {
        setAvailable(true);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [available]);

  const refresh = useCallback(async () => {
    if (!available) return;
    setLoading(true);
    setError(null);
    try {
      const next = await getTerminalCliStatus();
      setStatus(next);
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [available]);

  useEffect(() => {
    if (!available) return;
    void refresh();
  }, [available, refresh]);

  if (!available) {
    return (
      <div class="system-settings-card-box terminal-check-card">
        <div class="terminal-check-head">
          <div class="terminal-check-title">
            <span class="terminal-check-title-icon" aria-hidden="true"><IconTerminal size={17} /></span>
            <span>{t('settings.terminalCheck.title')}</span>
          </div>
          <span class="settings-v2-tag">{t('settings.shortcutDesktopOnly')}</span>
        </div>
        <div class="system-settings-box-desc" style={{ marginBottom: 0 }}>
          {t('settings.terminalCheck.desc')}
        </div>
      </div>
    );
  }

  const state: TerminalCliState | string = status?.state ?? 'error';
  const stateLabel = (() => {
    switch (state) {
      case 'not_installed':
        return t('settings.terminalCheck.notInstalled');
      case 'owned_current':
        return t('settings.terminalCheck.ownedCurrent');
      case 'owned_outdated':
        return t('settings.terminalCheck.ownedOutdated');
      case 'external':
        return t('settings.terminalCheck.external');
      case 'external_newer':
        return t('settings.terminalCheck.externalNewer');
      case 'package_managed':
        return t('settings.terminalCheck.packageManaged');
      case 'path_missing':
        return t('settings.terminalCheck.pathMissing');
      default:
        return t('settings.terminalCheck.detectionError');
    }
  })();

  const active = status?.active ?? null;
  const target = status?.target ?? null;
  const primaryEntry = active ?? target;
  const primaryPath =
    primaryEntry?.path ??
    (status?.managed_by_installer ? status.desktop_cli.path : status?.target_path) ??
    '';
  const primaryVersion = primaryEntry?.version ?? status?.desktop_cli.version ?? '';
  const desktopVersion = status?.desktop_cli.version ?? '';
  const desktopAppPath = status?.desktop_app?.path ?? '';
  const desktopAppVersion = status?.desktop_app?.version ?? desktopVersion;
  const resolvedVersion = status?.path_resolved_version ?? active?.version ?? null;

  const resolvedPath =
    status?.path_resolved !== undefined
      ? status.path_resolved
      : status?.active_on_path || status?.path_has_target
        ? (active?.path ?? target?.path ?? null)
        : null;
  const pathMatches =
    status?.path_matches_desktop !== undefined
      ? status.path_matches_desktop
      : Boolean(resolvedPath && status?.desktop_cli.path && resolvedPath === status.desktop_cli.path);
  const terminalNewer = Boolean(status?.active_newer_than_desktop);
  const showWrench = Boolean(status && !pathMatches && (status.can_repair_path || status.platform === 'windows'));

  async function copyPath() {
    if (!primaryPath) return;
    try {
      await navigator.clipboard.writeText(primaryPath);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      /* ignore */
    }
  }

  async function handleRepairPath() {
    if (!status || repairing) return;
    setRepairing(true);
    setError(null);
    try {
      const needsUnixInstall =
        !status.managed_by_installer && (!status.target?.owned || status.state === 'owned_outdated');
      const res = await repairTerminalPath({ replace: needsUnixInstall });
      if (!res.success) {
        setError(res.error || t('settings.terminalCheck.errorInstall'));
      } else {
        await refresh();
      }
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRepairing(false);
    }
  }

  const refreshLabel = loading ? t('settings.terminalCheck.detecting') : t('settings.terminalCheck.detect');
  const repairLabel = repairing
    ? t('settings.terminalCheck.pathRepairing')
    : t('settings.terminalCheck.actionRepairPath');

  return (
    <div class="system-settings-card-box terminal-check-card" aria-busy={loading || repairing}>
      <div class="terminal-check-head">
        <div class="terminal-check-title">
          <span class="terminal-check-title-icon" aria-hidden="true"><IconTerminal size={17} /></span>
          <span>{t('settings.terminalCheck.title')}</span>
        </div>
        <button
          type="button"
          class="btn btn-secondary terminal-check-refresh"
          onClick={() => void refresh()}
          disabled={loading || repairing}
          aria-label={refreshLabel}
          title={refreshLabel}
        >
          {loading ? <span class="terminal-install-spinner" /> : <IconRefresh size={15} />}
        </button>
      </div>
      <div class="system-settings-box-desc">{t('settings.terminalCheck.desc')}</div>

      {error && (
        <div class="terminal-install-notice is-danger terminal-check-error">{error}</div>
      )}

      {!status && loading && (
        <div class="terminal-check-skeleton" aria-hidden="true">
          <span /><span /><span />
        </div>
      )}

      {status && (
        <>
          <div class="terminal-check-state" role="status">
            <span class={`terminal-check-dot ${dotClass(state)}`} aria-hidden="true" />
            <span class="terminal-check-state-label">{stateLabel}</span>
            <span class="terminal-check-version" dir="ltr">
              {primaryVersion ? `v${primaryVersion}` : ''}
            </span>
          </div>

          <div class="terminal-check-path-row">
            <code class="terminal-check-path" dir="ltr">{primaryPath || '—'}</code>
            <button
              type="button"
              class={'terminal-check-copy' + (copied ? ' is-copied' : '')}
              onClick={() => void copyPath()}
              aria-label={copied ? t('settings.terminalCheck.copied') : t('settings.terminalCheck.actionCopyPath')}
              title={copied ? t('settings.terminalCheck.copied') : t('settings.terminalCheck.actionCopyPath')}
            >
              {copied ? <IconCheck size={13} /> : <IconCopy />}
            </button>
          </div>

          <div class="terminal-check-meta">
            <span class="terminal-check-meta-label">{t('settings.terminalCheck.engine')}</span>
            <div class="terminal-check-meta-value terminal-check-path-cell">
              <div class="terminal-check-inline-row">
                {desktopAppPath && (
                  <span class="terminal-check-path-text" dir="ltr">{desktopAppPath}</span>
                )}
                {desktopAppVersion && (
                  <span class="terminal-check-ver-pill" dir="ltr">v{desktopAppVersion}</span>
                )}
              </div>
              <div class="terminal-check-subtip-muted">
                {t('settings.terminalCheck.engineUpdateNote')}
              </div>
            </div>

            <span class="terminal-check-meta-label">{t('settings.terminalCheck.dependentCli')}</span>
            <div class="terminal-check-meta-value">
              <div class="terminal-check-inline-row">
                <span class="terminal-check-path-text" dir="ltr">{status.desktop_cli.path || '—'}</span>
                {desktopVersion && (
                  <span class="terminal-check-ver-pill" dir="ltr">v{desktopVersion}</span>
                )}
              </div>
            </div>

            <span class="terminal-check-meta-label">{t('settings.terminalCheck.cliPathLabel')}</span>
            <div class="terminal-check-meta-value terminal-check-path-cell">
              <div class="terminal-check-inline-row">
                {resolvedPath ? (
                  <span class="terminal-check-path-text" dir="ltr">{resolvedPath}</span>
                ) : (
                  <span class="terminal-check-path-missing-text">
                    {t('settings.terminalCheck.pathMissingShort')}
                  </span>
                )}
                {resolvedVersion && (
                  <span class="terminal-check-ver-pill" dir="ltr">v{resolvedVersion}</span>
                )}
                {pathMatches ? (
                  <span class="terminal-check-badge is-ok">
                    <IconCheck size={12} />
                    <span>{t('settings.terminalCheck.pathConsistent')}</span>
                  </span>
                ) : terminalNewer ? (
                  <span class="terminal-check-badge is-ok">
                    <IconCheck size={12} />
                    <span>{t('settings.terminalCheck.pathConsistent')}</span>
                  </span>
                ) : (
                  <span class="terminal-check-badge is-warn">
                    <IconAlertTriangle size={12} />
                    <span>
                      {resolvedPath
                        ? t('settings.terminalCheck.pathMismatchWarn')
                        : t('settings.terminalCheck.pathMissingWarn')}
                    </span>
                  </span>
                )}
                {showWrench && (
                  <button
                    type="button"
                    class="terminal-check-wrench"
                    onClick={() => void handleRepairPath()}
                    disabled={repairing || loading}
                    aria-label={repairLabel}
                    title={repairLabel}
                  >
                    {repairing ? <span class="terminal-install-spinner" /> : <IconWrench size={14} />}
                  </button>
                )}
              </div>
              {terminalNewer && !pathMatches && (
                <div class="terminal-check-subtip">
                  {t('settings.terminalCheck.terminalNewerHint')}
                </div>
              )}
            </div>
          </div>

          {status.managed_by_installer && (
            <div class="terminal-install-notice is-info terminal-check-note">
              {t('settings.terminalCheck.noticeWindowsInstaller')}
            </div>
          )}
        </>
      )}
    </div>
  );
}
