import { useEffect, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import { applyUpgradeDiffs, dismissUpgradeDiffs, ConfigDiffItem } from '../api';
import { DiffViewer } from './DiffViewer';
import { useT } from '../settings';

interface ConfigSyncModalProps {
  diffs: ConfigDiffItem[];
  onDone: (appliedCount: number) => void;
  onSkip: () => void;
}

export function ConfigSyncModal({ diffs, onDone, onSkip }: ConfigSyncModalProps) {
  const t = useT();
  const [selectedMap, setSelectedMap] = useState<Record<string, boolean>>(() => {
    const initial: Record<string, boolean> = {};
    for (const d of diffs) {
      initial[d.relative_path] = d.selected;
    }
    return initial;
  });
  const [submitting, setSubmitting] = useState(false);
  const [previewDiffItem, setPreviewDiffItem] = useState<ConfigDiffItem | null>(null);

  useEffect(() => {
    if (!previewDiffItem) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        setPreviewDiffItem(null);
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [previewDiffItem]);

  const selectedCount = Object.values(selectedMap).filter(Boolean).length;
  const allSelected = selectedCount === diffs.length;

  const handleToggleAll = () => {
    const nextVal = !allSelected;
    const next: Record<string, boolean> = {};
    for (const d of diffs) {
      next[d.relative_path] = nextVal;
    }
    setSelectedMap(next);
  };

  const handleToggleItem = (path: string) => {
    setSelectedMap((prev) => ({
      ...prev,
      [path]: !prev[path],
    }));
  };

  const handleConfirm = async () => {
    const selectedPaths = Object.entries(selectedMap)
      .filter(([_, sel]) => sel)
      .map(([path]) => path);

    setSubmitting(true);
    try {
      const res = await applyUpgradeDiffs(selectedPaths);
      onDone(res.applied_count);
    } catch (e) {
      console.error('Failed to apply config diffs', e);
      setSubmitting(false);
    }
  };

  const handleSkip = async () => {
    setSubmitting(true);
    try {
      await dismissUpgradeDiffs();
      onSkip();
    } catch (e) {
      console.error('Failed to dismiss config diffs', e);
      onSkip();
    }
  };

  return (
    <div class="modal-overlay">
      <div
        class="modal-card config-sync-modal-card"
        role="dialog"
        aria-labelledby="config-sync-title"
      >
        <div class="modal-header">
          <h3 id="config-sync-title">{t('configSync.dialogTitle')}</h3>
        </div>

        <div class="modal-body config-sync-body">
          <p class="config-sync-desc-text">
            {t('configSync.dialogDesc')}
          </p>

          <div class="config-sync-toolbar">
            <button
              type="button"
              class="config-sync-toggle-all-btn"
              onClick={handleToggleAll}
            >
              {allSelected ? t('configSync.unselectAll') : t('configSync.selectAll')}
            </button>
            <span class="config-sync-count-tag">
              {t('configSync.selectedCount', { n: selectedCount, total: diffs.length })}
            </span>
          </div>

          <div class="config-sync-list">
            {diffs.map((item) => {
              const isChecked = !!selectedMap[item.relative_path];
              const kindBadgeClass =
                item.kind === 'new'
                  ? 'badge-new'
                  : item.kind === 'modified'
                    ? 'badge-modified'
                    : 'badge-obsolete';
              const kindBadgeText =
                item.kind === 'new'
                  ? t('configSync.kindNew')
                  : item.kind === 'modified'
                    ? t('configSync.kindModified')
                    : t('configSync.kindObsolete');

              return (
                <div
                  key={item.relative_path}
                  class={`config-sync-item ${isChecked ? 'selected' : ''}`}
                  onClick={() => handleToggleItem(item.relative_path)}
                >
                  <input
                    type="checkbox"
                    class="config-sync-checkbox"
                    checked={isChecked}
                    onChange={() => handleToggleItem(item.relative_path)}
                    onClick={(e) => e.stopPropagation()}
                  />
                  <div class="config-sync-item-info">
                    <div class="config-sync-item-top">
                      <span class="config-sync-item-path">
                        {item.relative_path}
                      </span>
                      <span class="config-sync-item-badges">
                        {item.kind !== 'obsolete' && item.unified_diff && (
                          <button
                            type="button"
                            class="config-sync-view-diff-btn"
                            onClick={(e) => {
                              e.stopPropagation();
                              setPreviewDiffItem(item);
                            }}
                          >
                            {t('configSync.viewDiff')}
                          </button>
                        )}
                        <span class={`config-sync-kind-badge ${kindBadgeClass}`}>
                          {kindBadgeText}
                        </span>
                      </span>
                    </div>
                    <div class="config-sync-item-desc">
                      {item.description}
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        </div>

        <div class="modal-footer config-sync-footer">
          <button
            type="button"
            class="btn btn-secondary"
            onClick={handleSkip}
            disabled={submitting}
          >
            {t('configSync.btnSkip')}
          </button>
          <button
            type="button"
            class="btn btn-primary config-sync-confirm-btn"
            onClick={handleConfirm}
            disabled={submitting}
          >
            {submitting ? t('configSync.applying') : t('configSync.btnApply')}
          </button>
        </div>
      </div>

      {previewDiffItem &&
        createPortal(
          <div
            class="modal-overlay config-sync-diff-overlay"
            style={{ zIndex: 100080 }}
            onClick={(e) => {
              if (e.target === e.currentTarget) setPreviewDiffItem(null);
            }}
          >
            <div
              class="modal-card config-sync-diff-modal-card"
              role="dialog"
              aria-modal="true"
              aria-label={previewDiffItem.relative_path}
            >
              <div class="modal-header">
                <h3>{previewDiffItem.relative_path}</h3>
                <button
                  type="button"
                  class="modal-close-btn"
                  onClick={() => setPreviewDiffItem(null)}
                  aria-label={t('preview.close')}
                >
                  ✕
                </button>
              </div>
              <div class="config-sync-diff-body">
                <DiffViewer
                  diffText={previewDiffItem.unified_diff || ''}
                  filePath={previewDiffItem.relative_path}
                  commitMessage={previewDiffItem.description}
                />
              </div>
            </div>
          </div>,
          document.body,
        )}
    </div>
  );
}
