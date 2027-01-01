import { useCallback, useEffect, useState } from 'preact/hooks';
import { Database, RotateCcw, Trash2 } from 'lucide-react';
import {
  cleanStorageArchives,
  getStorageStatus,
  startStorageRollback,
  StorageApiError,
  type StorageStatusSnapshot,
} from '../api';
import { clearAllSessionCache } from '../lib/sessionCache';
import { clearAllStreamCursors } from '../lib/streamCursor';
import { useT } from '../settings';
import { ConfirmDialog } from './ConfirmDialog';
import { formatStorageBytes, LegacyMigrationModal } from './LegacyMigrationModal';
import { showToast } from './Toast';

interface StorageEngineCardProps {
  onStorageChanged?: () => void;
}

export function StorageEngineCard({ onStorageChanged }: StorageEngineCardProps) {
  const t = useT();
  const [status, setStatus] = useState<StorageStatusSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [showWizard, setShowWizard] = useState(false);
  const [confirmRollback, setConfirmRollback] = useState(false);

  const load = useCallback(async () => {
    try {
      const snap = await getStorageStatus();
      setStatus(snap);
    } catch {
      /* ignore transient fetch failures */
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    if (!status || status.mode !== 'legacy' || !status.scanning) return;
    const timer = window.setInterval(() => {
      void load();
    }, 250);
    return () => window.clearInterval(timer);
  }, [status?.mode, status?.scanning, load]);

  const handleRollback = async () => {
    setConfirmRollback(false);
    setBusy(true);
    try {
      await startStorageRollback();
      await clearAllSessionCache();
      clearAllStreamCursors();
      showToast(t('storage.rollbackDoneToast'), 'success');
      await load();
      onStorageChanged?.();
    } catch (err) {
      const msg =
        err instanceof StorageApiError && err.code === 'ACTIVE_TURNS'
          ? t('storage.activeTurnsError')
          : err instanceof Error
            ? err.message
            : t('storage.errorTitle');
      showToast(msg, 'error');
    } finally {
      setBusy(false);
    }
  };

  const handleCleanArchive = async () => {
    setBusy(true);
    try {
      const res = await cleanStorageArchives();
      showToast(
        t('storage.archiveCleanedToast', { size: formatStorageBytes(res.freedBytes) }),
        'success',
      );
      await load();
    } catch (err) {
      showToast(err instanceof Error ? err.message : t('storage.errorTitle'), 'error');
    } finally {
      setBusy(false);
    }
  };

  if (loading || !status) {
    return null;
  }

  const isSqlite = status.mode === 'sqlite';

  return (
    <>
      <div class="system-settings-card-box storage-engine-card">
        <div class="storage-engine-head">
          <div class="storage-engine-title-wrap">
            <Database size={15} strokeWidth={2} aria-hidden="true" />
            <span class="ds-setting-title">{t('storage.cardTitle')}</span>
          </div>
          <span class={`storage-engine-badge ${isSqlite ? 'is-sqlite' : 'is-legacy'}`}>
            {isSqlite
              ? t('storage.modeSqlite', { n: status.shard_count })
              : t('storage.modeLegacy')}
          </span>
        </div>

        <div class="storage-engine-meta">
          {isSqlite ? (
            <div class="storage-engine-row">
              <span class="ds-setting-desc">{t('storage.archiveLabel')}</span>
              <span class="storage-engine-value">
                {status.archive_file
                  ? `${status.archive_file} (${formatStorageBytes(status.archive_bytes)})`
                  : t('storage.noArchive')}
              </span>
            </div>
          ) : (
            <div class="storage-engine-row">
              <span class="ds-setting-desc">{t('storage.rowSessions')}</span>
              <span class="storage-engine-value">
                {t('storage.rowSessionsVal', {
                  count: status.legacy_session_count,
                  size: formatStorageBytes(status.legacy_total_bytes),
                })}
                {status.scanning ? ` · ${t('storage.scanning')}` : ''}
              </span>
            </div>
          )}
        </div>

        <div class="storage-engine-actions">
          {!isSqlite && status.runtime_ready && (
            <button
              type="button"
              class="btn btn-primary"
              disabled={busy}
              onClick={() => setShowWizard(true)}
            >
              {t('storage.btnMigrate')}
            </button>
          )}
          {isSqlite && (
            <>
              <button
                type="button"
                class="btn btn-secondary"
                disabled={busy}
                onClick={() => setConfirmRollback(true)}
              >
                <RotateCcw size={13} strokeWidth={2} aria-hidden="true" />
                <span>{t('storage.btnRollback')}</span>
              </button>
              {status.archive_file && (
                <button
                  type="button"
                  class="btn btn-secondary"
                  disabled={busy}
                  onClick={handleCleanArchive}
                >
                  <Trash2 size={13} strokeWidth={2} aria-hidden="true" />
                  <span>{t('storage.btnCleanArchive')}</span>
                </button>
              )}
            </>
          )}
        </div>
      </div>

      {showWizard && (
        <LegacyMigrationModal
          mode="manual"
          initialStatus={status}
          onClose={() => {
            setShowWizard(false);
            load();
          }}
          onCompleted={(next) => {
            setShowWizard(false);
            setStatus(next);
            onStorageChanged?.();
          }}
        />
      )}

      {confirmRollback && (
        <ConfirmDialog
          title={t('storage.rollbackConfirmTitle')}
          body={t('storage.rollbackConfirmBody')}
          confirmLabel={t('storage.btnRollback')}
          cancelLabel={t('storage.btnCancel')}
          danger={true}
          onConfirm={handleRollback}
          onClose={() => setConfirmRollback(false)}
        />
      )}
    </>
  );
}
