import { useT } from '../settings';

/** Shared two-state thinking-history control used by model settings and the effort menu. */
export function ReasoningHistoryControl({
  value,
  onChange,
  disabled = false,
}: {
  value: 'include' | 'exclude';
  onChange: (value: 'include' | 'exclude') => void;
  disabled?: boolean;
}) {
  const t = useT();
  return (
    <div class="reasoning-history-pills" role="group" aria-label={t('settings.reasoningHistory')}>
      <button
        type="button"
        class={'history-pill' + (value === 'include' ? ' active' : '')}
        disabled={disabled}
        aria-pressed={value === 'include'}
        onClick={() => onChange('include')}
      >
        {t('settings.historyInclude')}
      </button>
      <button
        type="button"
        class={'history-pill' + (value === 'exclude' ? ' active' : '')}
        disabled={disabled}
        aria-pressed={value === 'exclude'}
        onClick={() => onChange('exclude')}
      >
        {t('settings.historyExclude')}
      </button>
    </div>
  );
}
