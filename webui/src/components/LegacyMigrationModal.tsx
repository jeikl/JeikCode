import { useEffect, useRef, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import { CheckCircle2, Database, ShieldCheck, AlertTriangle } from 'lucide-react';
import {
  dismissStorageMigration,
  getStorageStatus,
  startStorageMigration,
  StorageApiError,
  type StorageStatusSnapshot,
} from '../api';
import { clearAllSessionCache } from '../lib/sessionCache';
import { clearAllStreamCursors } from '../lib/streamCursor';
import { useT } from '../settings';
import type { MsgKey } from '../i18n';

interface LegacyMigrationModalProps {
  mode: 'auto' | 'manual';
  initialStatus: StorageStatusSnapshot;
  onClose: () => void;
  onCompleted: (next: StorageStatusSnapshot) => void;
}

const PHASES: readonly { id: string; labelKey: MsgKey }[] = [
  { id: 'scan', labelKey: 'storage.phaseScan' },
  { id: 'import', labelKey: 'storage.phaseImport' },
  { id: 'verify', labelKey: 'storage.phaseVerify' },
  { id: 'archive', labelKey: 'storage.phaseArchive' },
];

export function formatStorageBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(1)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb.toFixed(1)} MB`;
  return `${(mb / 1024).toFixed(2)} GB`;
}

export function LegacyMigrationModal({
  mode,
  initialStatus,
  onClose,
  onCompleted,
}: LegacyMigrationModalProps) {
  const t = useT();
  const [status, setStatus] = useState<StorageStatusSnapshot>(initialStatus);
  const [stage, setStage] = useState<'overview' | 'running' | 'done' | 'error'>(() => {
    if (initialStatus.progress.busy) return 'running';
    if (initialStatus.mode === 'sqlite' && initialStatus.progress.phase === 'done') return 'done';
    return 'overview';
  });
  const [dismissChecked, setDismissChecked] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(initialStatus.progress.error ?? null);
  const [submitting, setSubmitting] = useState(false);
  const pollRef = useRef<number | null>(null);
  const cacheClearedRef = useRef(false);

  const stopPolling = () => {
    if (pollRef.current != null) {
      window.clearInterval(pollRef.current);
      pollRef.current = null;
    }
  };

  const applyResetCacheIfRequested = async (snap: StorageStatusSnapshot) => {
    if (snap.progress.reset_client_cache && !cacheClearedRef.current) {
      cacheClearedRef.current = true;
      await clearAllSessionCache();
      clearAllStreamCursors();
    }
  };

  const startPolling = (intervalMs = 200) => {
    stopPolling();
    pollRef.current = window.setInterval(async () => {
      try {
        const snap = await getStorageStatus();
        setStatus(snap);
        await applyResetCacheIfRequested(snap);
        if (stage === 'running') {
          if (snap.progress.phase === 'error') {
            stopPolling();
            setErrorMsg(snap.progress.error || t('storage.errorTitle'));
            setStage('error');
          } else if (!snap.progress.busy && (snap.progress.phase === 'done' || snap.mode === 'sqlite')) {
            stopPolling();
            setStage('done');
          }
        } else if (!snap.scanning) {
          stopPolling();
        }
      } catch {
        /* transient poll error — keep waiting for next tick */
      }
    }, intervalMs);
  };

  useEffect(() => {
    if (stage === 'running') {
      startPolling(180);
    } else if (stage === 'overview' && status.scanning) {
      startPolling(220);
    } else {
      stopPolling();
    }
    return () => stopPolling();
  }, [stage, status.scanning]);

  useEffect(() => {
    if (stage !== 'running') return;
    const handleBeforeUnload = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = '';
    };
    window.addEventListener('beforeunload', handleBeforeUnload);
    return () => window.removeEventListener('beforeunload', handleBeforeUnload);
  }, [stage]);

  const handleStart = async () => {
    setSubmitting(true);
    setErrorMsg(null);
    cacheClearedRef.current = false;
    try {
      await startStorageMigration();
      setStatus((prev) => ({
        ...prev,
        progress: {
          ...prev.progress,
          phase: 'scan',
          percent: 1,
          percent_exact: 1,
          current: prev.scanning ? prev.legacy_session_count : 0,
          total: 0,
          busy: true,
          error: null,
        },
      }));
      setStage('running');
    } catch (err) {
      const msg =
        err instanceof StorageApiError && err.code === 'ACTIVE_TURNS'
          ? t('storage.activeTurnsError')
          : err instanceof Error
            ? err.message
            : t('storage.errorTitle');
      setErrorMsg(msg);
      setStage('error');
    } finally {
      setSubmitting(false);
    }
  };

  const handleCancel = async () => {
    if (mode === 'auto' && dismissChecked) {
      try {
        await dismissStorageMigration();
      } catch {
        /* ignore */
      }
    }
    stopPolling();
    onClose();
  };

  const handleFinish = () => {
    stopPolling();
    onCompleted(status);
  };

  const activePhaseIdx = Math.max(
    0,
    PHASES.findIndex((p) => p.id === status.progress.phase),
  );
  const rawPct =
    typeof status.progress.percent_exact === 'number' && Number.isFinite(status.progress.percent_exact)
      ? status.progress.percent_exact
      : (status.progress.percent || 0);
  const exactPercent = Math.max(0, Math.min(100, rawPct));
  const displayPercent =
    exactPercent > 0 && exactPercent < 100 && status.progress.phase !== 'done'
      ? `${exactPercent.toFixed(1)}%`
      : `${Math.round(exactPercent)}%`;
  const progCurrent = status.progress.current ?? 0;
  const progTotal = status.progress.total ?? 0;
  const phaseCounter =
    status.progress.phase === 'archive' && progTotal > 0
      ? `${formatStorageBytes(progCurrent)} / ${formatStorageBytes(progTotal)}`
      : progTotal > 0
        ? `${progCurrent} / ${progTotal}`
        : status.progress.phase === 'scan' && progCurrent > 0
          ? `${progCurrent}`
          : null;
  const activePhaseLabel =
    status.progress.phase === 'scan' && status.scanning
      ? t('storage.waitingScan')
      : t(PHASES[activePhaseIdx].labelKey);

  const modal = (
    <div class="modal-overlay" role="presentation">
      <div
        class="modal-card storage-mig-modal-card"
        role="dialog"
        aria-modal="true"
        aria-labelledby="storage-mig-title"
      >
        <div class="modal-header">
          <div class="storage-mig-title-row">
            <Database size={18} strokeWidth={2} aria-hidden="true" />
            <h3 id="storage-mig-title">{t('storage.modalTitle')}</h3>
          </div>
        </div>

        <div class="modal-body storage-mig-body">
          {stage === 'overview' && (
            <>
              <p class="storage-mig-subtitle">
                {t('storage.modalSubtitle', { n: status.shard_count })}
              </p>
              <div class="storage-mig-summary-list">
                <div class="storage-mig-summary-row">
                  <span class="storage-mig-row-label">{t('storage.rowSessions')}</span>
                  <span class="storage-mig-row-val storage-mig-tabular">
                    {t('storage.rowSessionsVal', {
                      count: status.legacy_session_count,
                      size: formatStorageBytes(status.legacy_total_bytes),
                    })}
                    {status.scanning ? ` · ${t('storage.scanning')}` : ''}
                  </span>
                </div>
                <div class="storage-mig-summary-row">
                  <span class="storage-mig-row-label">{t('storage.rowEstimate')}</span>
                  <span class="storage-mig-row-val">
                    {status.scanning
                      ? t('storage.scanning')
                      : t('storage.rowEstimateVal', {
                          min: status.estimated_seconds_min,
                          max: status.estimated_seconds_max,
                        })}
                  </span>
                </div>
                <div class="storage-mig-summary-row">
                  <span class="storage-mig-row-label">{t('storage.rowSafety')}</span>
                  <span class="storage-mig-row-val storage-mig-safe-val">
                    <ShieldCheck size={14} strokeWidth={2} aria-hidden="true" />
                    {t('storage.rowSafetyVal')}
                  </span>
                </div>
              </div>
              {mode === 'auto' && (
                <label class="storage-mig-dismiss-check">
                  <input
                    type="checkbox"
                    checked={dismissChecked}
                    onChange={(e) => setDismissChecked((e.target as HTMLInputElement).checked)}
                  />
                  <span>{t('storage.dismissLabel')}</span>
                </label>
              )}
            </>
          )}

          {stage === 'running' && (
            <div class="storage-mig-progress-wrap">
              <div class="storage-mig-progress-head">
                <span class="storage-mig-phase-title">
                  <span>{activePhaseLabel}</span>
                  {phaseCounter && (
                    <span class="storage-mig-phase-meta storage-mig-tabular">{phaseCounter}</span>
                  )}
                </span>
                <span class="storage-mig-percent storage-mig-tabular">{displayPercent}</span>
              </div>
              <div
                class="storage-mig-progress-track"
                role="progressbar"
                aria-valuenow={Math.round(exactPercent)}
                aria-valuemin={0}
                aria-valuemax={100}
              >
                <div class="storage-mig-progress-fill" style={{ width: `${exactPercent}%` }} />
              </div>
              <div class="storage-mig-steps">
                {PHASES.map((phase, idx) => {
                  const stateClass =
                    idx < activePhaseIdx
                      ? 'is-done'
                      : idx === activePhaseIdx
                        ? 'is-active'
                        : 'is-pending';
                  return (
                    <div key={phase.id} class={`storage-mig-step ${stateClass}`}>
                      <span class="storage-mig-step-dot" aria-hidden="true" />
                      <span>{t(phase.labelKey)}</span>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          {stage === 'done' && (
            <div class="storage-mig-result is-success">
              <CheckCircle2 size={28} strokeWidth={2} aria-hidden="true" />
              <div class="storage-mig-result-text">
                <strong>{t('storage.doneTitle')}</strong>
                <p>
                  {t('storage.doneDesc', {
                    n: status.shard_count,
                    archive: status.archive_file || t('storage.noArchive'),
                  })}
                </p>
              </div>
            </div>
          )}

          {stage === 'error' && (
            <div class="storage-mig-result is-error">
              <AlertTriangle size={26} strokeWidth={2} aria-hidden="true" />
              <div class="storage-mig-result-text">
                <strong>{t('storage.errorTitle')}</strong>
                <p>{errorMsg || t('storage.errorTitle')}</p>
              </div>
            </div>
          )}
        </div>

        <div class="modal-footer">
          {stage === 'overview' && (
            <>
              <button type="button" class="btn btn-secondary" onClick={handleCancel} disabled={submitting}>
                {t('storage.btnCancel')}
              </button>
              <button type="button" class="btn btn-primary" onClick={handleStart} disabled={submitting}>
                {t('storage.btnStart')}
              </button>
            </>
          )}
          {stage === 'running' && (
            <button type="button" class="btn btn-secondary storage-mig-tabular" disabled>
              {displayPercent}
            </button>
          )}
          {stage === 'done' && (
            <button type="button" class="btn btn-primary" onClick={handleFinish}>
              {t('storage.btnDone')}
            </button>
          )}
          {stage === 'error' && (
            <>
              <button type="button" class="btn btn-secondary" onClick={onClose}>
                {t('storage.btnCancel')}
              </button>
              <button type="button" class="btn btn-primary" onClick={handleStart} disabled={submitting}>
                {t('storage.btnRetry')}
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );

  return typeof document !== 'undefined' ? createPortal(modal, document.body) : modal;
}
