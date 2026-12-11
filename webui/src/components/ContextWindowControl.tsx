import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import { Select } from './Select';
import { useT } from '../settings';

/** 上下文窗口预设（计算机标准二进制 1024 进制：256K / 512K / 1M / 2M）。 */
export const CONTEXT_WINDOW_PRESETS = [262144, 524288, 1048576, 2097152];

/** 把 context_window 数值格式化为标准计算机 M/K 标签。 */
export function fmtContextWindow(v: number): string {
  if (v <= 0) return String(v);
  if (v >= 1048576 && v % 1048576 === 0) return `${v / 1048576}M`;
  if (v >= 1000000 && v % 1000000 === 0) return `${v / 1000000}M`;
  if (v >= 950000 && v <= 1100000) return '1M';
  if (v >= 1900000 && v <= 2200000) return '2M';
  if (v >= 1024) {
    const k = v % 1024 === 0 ? v / 1024 : v % 1000 === 0 ? v / 1000 : Math.round(v / 1024);
    return `${k}K`;
  }
  return String(v);
}

function contextOptions(t: (key: any) => string) {
  return [
    ...CONTEXT_WINDOW_PRESETS.map((preset) => ({
      value: String(preset),
      label: `${fmtContextWindow(preset)} tokens`,
    })),
    { value: 'custom', label: t('settings.customTokens') },
  ];
}

/**
 * Shared context-window editor for model settings and the compact session row.
 * Both variants use the same presets and custom-input semantics. The compact
 * variant renders its menu in a portal so the model list cannot clip it.
 */
export function ContextWindowControl({
  value,
  onChange,
  compact = false,
  disabled = false,
  onCommit,
}: {
  value: number | '';
  onChange: (value: number | '') => void;
  compact?: boolean;
  disabled?: boolean;
  onCommit?: (value: number) => void | Promise<boolean>;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [customOpen, setCustomOpen] = useState(false);
  const [draft, setDraft] = useState<number | ''>(value);
  const [saving, setSaving] = useState(false);
  const [position, setPosition] = useState<{ top: number; left: number; width: number } | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const customInputRef = useRef<HTMLInputElement>(null);
  const commitInFlightRef = useRef(false);
  const selected = value === '' || !CONTEXT_WINDOW_PRESETS.includes(Number(value))
    ? 'custom'
    : String(value);

  useEffect(() => setDraft(value), [value]);

  const commitValue = async (next: number) => {
    if (disabled || saving || commitInFlightRef.current) return;
    commitInFlightRef.current = true;
    setSaving(true);
    setDraft(next);
    onChange(next);
    if (compact) setOpen(false);
    try {
      const committed = await onCommit?.(next);
      if (committed === false) setDraft(value);
    } catch {
      setDraft(value);
    } finally {
      commitInFlightRef.current = false;
      setSaving(false);
      setCustomOpen(false);
    }
  };

  const commitCustom = (raw: string) => {
    const parsed = Number(raw);
    if (Number.isFinite(parsed) && parsed > 0) {
      void commitValue(Math.floor(parsed));
    } else {
      setDraft(value);
      setCustomOpen(false);
      if (compact) setOpen(false);
    }
  };

  useLayoutEffect(() => {
    if (!compact || !open) return;
    const place = () => {
      const rect = triggerRef.current?.getBoundingClientRect();
      if (!rect) return;
      const width = Math.max(rect.width, 156);
      const menuHeight = customOpen ? 132 : 186;
      const spaceBelow = window.innerHeight - rect.bottom;
      setPosition({
        top: spaceBelow >= menuHeight || spaceBelow >= rect.top ? rect.bottom + 4 : rect.top - menuHeight - 4,
        left: Math.max(8, Math.min(rect.left, window.innerWidth - width - 8)),
        width,
      });
    };
    place();
    window.addEventListener('resize', place);
    window.addEventListener('scroll', place, true);
    return () => {
      window.removeEventListener('resize', place);
      window.removeEventListener('scroll', place, true);
    };
  }, [compact, open, customOpen]);

  useLayoutEffect(() => {
    if (compact && customOpen) customInputRef.current?.focus();
  }, [compact, customOpen]);

  if (compact) {
    return (
      <>
        <button
          ref={triggerRef}
          type="button"
          class="context-window-compact-trigger"
          disabled={disabled || saving}
          title={t('settings.contextWindow')}
          aria-label={t('settings.contextWindow')}
          aria-expanded={open}
          onClick={(event) => {
            event.preventDefault();
            event.stopPropagation();
            setOpen(!open);
          }}
          onMouseDown={(event) => event.stopPropagation()}
        >
          <span>{draft === '' ? '—' : fmtContextWindow(Number(draft))}</span>
          <span class="context-window-compact-chevron">▾</span>
        </button>
        {open && position && typeof document !== 'undefined' && createPortal(
          <>
            <div
              class="context-window-compact-backdrop"
              onMouseDown={(event) => {
                event.preventDefault();
                event.stopPropagation();
                setOpen(false);
                setCustomOpen(false);
                setDraft(value);
              }}
            />
            <div
              class="context-window-compact-menu"
              style={position}
              role="listbox"
              aria-label={t('settings.contextWindow')}
              onClick={(event) => event.stopPropagation()}
              onMouseDown={(event) => event.stopPropagation()}
            >
              {contextOptions(t).map((option) => (
                <button
                  type="button"
                  role="option"
                  aria-selected={selected === option.value}
                  class={'context-window-compact-option' + (selected === option.value ? ' selected' : '')}
                  key={option.value}
                  disabled={disabled || saving}
                  onClick={() => {
                    if (option.value === 'custom') {
                      setCustomOpen(true);
                    } else {
                      void commitValue(Number(option.value));
                    }
                  }}
                >
                  <span>{option.label}</span>
                  {selected === option.value && <span class="context-window-compact-check">✓</span>}
                </button>
              ))}
              {customOpen && (
                <input
                  ref={customInputRef}
                  type="number"
                  class="menu-input context-window-compact-input"
                  min="1"
                  step="1"
                  placeholder="Tokens"
                  disabled={disabled || saving}
                  value={draft}
                  onInput={(event) => {
                    const raw = Number((event.target as HTMLInputElement).value);
                    const next = Number.isFinite(raw) && raw > 0 ? Math.floor(raw) : '';
                    setDraft(next);
                    onChange(next);
                  }}
                  onKeyDown={(event) => {
                    if (event.key === 'Enter') {
                      event.preventDefault();
                      commitCustom((event.target as HTMLInputElement).value);
                    } else if (event.key === 'Escape') {
                      setOpen(false);
                      setCustomOpen(false);
                      setDraft(value);
                    }
                  }}
                  onBlur={(event) => commitCustom((event.target as HTMLInputElement).value)}
                />
              )}
            </div>
          </>,
          document.body,
        )}
      </>
    );
  }

  return (
    <div class="context-window-control">
      <div class="context-window-select">
        <Select
          value={selected}
          disabled={disabled || saving}
          options={contextOptions(t)}
          onChange={(next) => {
            if (next === 'custom') {
              setCustomOpen(true);
            } else {
              setCustomOpen(false);
              onChange(Number(next));
            }
          }}
        />
      </div>
      <input
        type="number"
        class="menu-input context-window-input"
        min="1"
        step="1"
        placeholder="Tokens"
        disabled={disabled || saving}
        value={value}
        onInput={(event) => {
          const raw = Number((event.target as HTMLInputElement).value);
          onChange(Number.isFinite(raw) && raw > 0 ? Math.floor(raw) : '');
        }}
        onKeyDown={(event) => {
          if (event.key === 'Enter') {
            event.preventDefault();
            commitCustom((event.target as HTMLInputElement).value);
          }
        }}
        onBlur={() => setCustomOpen(false)}
      />
    </div>
  );
}
