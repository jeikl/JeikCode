import { createPortal } from 'preact/compat';
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'preact/hooks';
import type { RefObject } from 'preact';
import { Info } from 'lucide-react';
import { getPageZoom } from '../lib/pageZoom';

/** 设置页 `(i)` 信息提示：使用 body Portal + fixed 坐标与缩放归一化，自动避开顶部滚动裁切与视口边缘。 */
export function SettingsInfoTip({ text, ariaLabel }: { text: string; ariaLabel?: string }) {
  const tipId = useId();
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popoverRef = useRef<HTMLSpanElement>(null);
  const [open, setOpen] = useState(false);
  const [coords, setCoords] = useState<{ top: number; left: number; placement: 'top' | 'bottom' } | null>(null);

  const updatePosition = useCallback(() => {
    const trigger = triggerRef.current;
    if (!trigger || typeof window === 'undefined') return;
    const zoom = getPageZoom() || 1.0;
    const vv = window.visualViewport;
    const vpLeft = (vv?.offsetLeft ?? 0) / zoom;
    const vpTop = (vv?.offsetTop ?? 0) / zoom;
    const vw = (vv?.width ?? window.innerWidth) / zoom;
    const vh = (vv?.height ?? window.innerHeight) / zoom;
    const rect = trigger.getBoundingClientRect();
    const popRect = popoverRef.current?.getBoundingClientRect();
    const popW = popRect ? popRect.width / zoom : 320;
    const popH = popRect ? popRect.height / zoom : 96;
    const pad = 10;
    const gap = 8;

    // 优先判断相对最近滚动容器（如 .system-settings-content）及可见视口的上下空间，顶部不足时自动翻转向下展开。
    const scrollParent = trigger.closest('.system-settings-content, .modal-body');
    const containerTop = scrollParent ? scrollParent.getBoundingClientRect().top / zoom : vpTop;
    const containerBottom = scrollParent ? scrollParent.getBoundingClientRect().bottom / zoom : vpTop + vh;
    const triggerTop = rect.top / zoom;
    const triggerBottom = rect.bottom / zoom;
    const spaceAbove = triggerTop - Math.max(containerTop, vpTop + pad);
    const spaceBelow = Math.min(containerBottom, vpTop + vh - pad) - triggerBottom;

    const placement: 'top' | 'bottom' =
      spaceAbove >= popH + gap || spaceAbove >= spaceBelow ? 'top' : 'bottom';
    const rawTop = placement === 'top' ? triggerTop - popH - gap : triggerBottom + gap;
    const top = Math.max(vpTop + pad, Math.min(vpTop + vh - popH - pad, rawTop));
    const left = Math.max(vpLeft + pad, Math.min(vpLeft + vw - popW - pad, rect.left / zoom));
    setCoords({ top, left, placement });
  }, []);

  useLayoutEffect(() => {
    if (!open) {
      setCoords(null);
      return;
    }
    updatePosition();
    const frame = requestAnimationFrame(updatePosition);
    const vv = window.visualViewport;
    window.addEventListener('resize', updatePosition);
    window.addEventListener('scroll', updatePosition, true);
    window.addEventListener('jeikcode:zoom_change', updatePosition);
    vv?.addEventListener('resize', updatePosition);
    vv?.addEventListener('scroll', updatePosition);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener('resize', updatePosition);
      window.removeEventListener('scroll', updatePosition, true);
      window.removeEventListener('jeikcode:zoom_change', updatePosition);
      vv?.removeEventListener('resize', updatePosition);
      vv?.removeEventListener('scroll', updatePosition);
    };
  }, [open, text, updatePosition]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open]);

  return (
    <span
      class="ds-info-tip"
      onMouseEnter={() => setOpen(true)}
      onMouseLeave={() => setOpen(false)}
    >
      <button
        ref={triggerRef}
        type="button"
        class="ds-info-tip-trigger"
        aria-label={ariaLabel || text}
        aria-describedby={open ? tipId : undefined}
        onFocus={() => setOpen(true)}
        onBlur={() => setOpen(false)}
        onClick={(e) => {
          e.stopPropagation();
          setOpen((v) => !v);
        }}
      >
        <Info size={13} strokeWidth={2} aria-hidden="true" />
      </button>
      {open &&
        typeof document !== 'undefined' &&
        createPortal(
          <span
            ref={popoverRef}
            id={tipId}
            class={`ds-info-tip-popover is-portal is-${coords?.placement ?? 'bottom'}`}
            role="tooltip"
            style={
              coords
                ? { top: `${coords.top}px`, left: `${coords.left}px`, visibility: 'visible' }
                : { top: '-9999px', left: '-9999px', visibility: 'hidden' }
            }
          >
            {text}
          </span>,
          document.body,
        )}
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
