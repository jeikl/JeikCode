import { useEffect, useId, useState } from 'preact/hooks';
import type { RefObject } from 'preact';
import { Info } from 'lucide-react';

export function SettingsInfoTip({ text, ariaLabel }: { text: string; ariaLabel?: string }) {
  const tipId = useId();
  return (
    <span class="ds-info-tip">
      <button
        type="button"
        class="ds-info-tip-trigger"
        aria-label={ariaLabel || text}
        aria-describedby={tipId}
      >
        <Info size={13} strokeWidth={2} aria-hidden="true" />
      </button>
      <span id={tipId} class="ds-info-tip-popover" role="tooltip">
        {text}
      </span>
    </span>
  );
}

export function SettingsToggleSwitch({
  checked,
  ariaLabel,
  disabled = false,
  onChange,
}: {
  checked: boolean;
  ariaLabel: string;
  disabled?: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <label class="ds-switch">
      <input
        type="checkbox"
        class="ds-switch-input"
        aria-label={ariaLabel}
        disabled={disabled}
        checked={checked}
        onChange={(e) => onChange((e.target as HTMLInputElement).checked)}
      />
      <span class="ds-switch-track" aria-hidden="true">
        <span class="ds-switch-thumb" />
      </span>
    </label>
  );
}

export function SettingsNumberInput({
  value,
  min,
  max,
  unit,
  ariaLabel,
  disabled = false,
  widthClass = 'cfg-num-w-md',
  inputRef,
  onCommit,
}: {
  value: number;
  min: number;
  max: number;
  unit?: string;
  ariaLabel: string;
  disabled?: boolean;
  widthClass?: string;
  inputRef?: RefObject<HTMLInputElement>;
  onCommit: (next: number) => void;
}) {
  const [text, setText] = useState(String(value));

  useEffect(() => {
    setText(String(value));
  }, [value]);

  const commit = () => {
    const parsed = Number(text.trim());
    if (!Number.isFinite(parsed)) {
      setText(String(value));
      return;
    }
    const clamped = Math.min(max, Math.max(min, Math.round(parsed)));
    setText(String(clamped));
    if (clamped !== value) {
      onCommit(clamped);
    }
  };

  return (
    <label class="cc-underline-field cfg-underline-field">
      <input
        ref={inputRef}
        type="text"
        inputMode="numeric"
        class={`cc-underline-input ${widthClass}`}
        aria-label={ariaLabel}
        disabled={disabled}
        value={text}
        onFocus={(e) => (e.target as HTMLInputElement).select()}
        onInput={(e) => setText((e.target as HTMLInputElement).value.replace(/[^\d]/g, '').slice(0, 7))}
        onKeyDown={(e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            commit();
            (e.target as HTMLInputElement).blur();
          } else if (e.key === 'Escape') {
            e.preventDefault();
            e.stopPropagation();
            setText(String(value));
          }
        }}
        onBlur={commit}
      />
      {unit && <span class="cc-underline-unit">{unit}</span>}
    </label>
  );
}
