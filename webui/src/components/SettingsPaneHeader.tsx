import { useEffect } from 'preact/hooks';
import { RotateCcw } from 'lucide-react';
import { useSettings } from '../settings';

export interface SettingsSubTabOption<T extends string> {
  key: T;
  label: string;
}

export interface SettingsPaneHeaderProps<T extends string = string> {
  title: string;
  subTabs?: SettingsSubTabOption<T>[];
  activeSubTab?: T;
  onSubTabChange?: (tab: T) => void;
  loading?: boolean;
  saving?: boolean;
  savedSuccess?: boolean;
  saveError?: string | null;
  dirty?: boolean;
  isAtDefaults?: boolean;
  onResetDefaults?: () => void;
  onSave: () => void;
}

export function SettingsPaneHeader<T extends string = string>({
  title,
  subTabs,
  activeSubTab,
  onSubTabChange,
  loading = false,
  saving = false,
  savedSuccess = false,
  saveError = null,
  dirty = false,
  isAtDefaults = false,
  onResetDefaults,
  onSave,
}: SettingsPaneHeaderProps<T>) {
  const { t } = useSettings();

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      if (e.key.toLowerCase() !== 's') return;
      e.preventDefault();
      if (!loading && !saving) onSave();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [loading, saving, onSave]);

  return (
    <div class="ds-pane-header">
      <div class="cc-header-left">
        <h4 class="system-settings-pane-title">{title}</h4>
        {subTabs && subTabs.length > 0 && onSubTabChange && (
          <div class="settings-v2-seg-group cc-subtab-group" role="tablist" aria-label={title}>
            {subTabs.map((item) => {
              const active = item.key === activeSubTab;
              return (
                <button
                  key={item.key}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  class={'settings-v2-seg-btn' + (active ? ' active' : '')}
                  onClick={() => onSubTabChange(item.key)}
                >
                  {item.label}
                </button>
              );
            })}
          </div>
        )}
      </div>
      <div class="ds-pane-header-actions">
        {saveError && (
          <span class="ds-save-error" role="alert">
            {saveError}
          </span>
        )}
        {savedSuccess && (
          <span class="system-settings-saved-hint" role="status">
            ✓ {t('settings.savedSuccess')}
          </span>
        )}
        {onResetDefaults && (
          <button
            type="button"
            class="btn btn-ghost cc-reset-btn"
            disabled={loading || saving || isAtDefaults}
            onClick={onResetDefaults}
            title={t('settings.contextResetDefaults')}
          >
            <RotateCcw size={13} strokeWidth={1.9} aria-hidden="true" />
            <span>{t('settings.contextResetDefaults')}</span>
          </button>
        )}
        <button
          type="button"
          class="btn btn-primary system-settings-save-btn ds-top-save-btn"
          disabled={loading || saving}
          onClick={onSave}
          data-dirty={dirty ? 'true' : undefined}
        >
          <span>{saving ? t('settings.saving') : t('settings.save')}</span>
          <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
            Ctrl + S
          </span>
        </button>
      </div>
    </div>
  );
}
