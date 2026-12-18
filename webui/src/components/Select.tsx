import { ComponentChildren } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { getPageZoom } from '../lib/pageZoom';

export interface SelectOption<T extends string> {
  value: T;
  label: ComponentChildren;
  selectedLabel?: ComponentChildren;
  title?: string;
}

export function Select<T extends string>({
  value,
  options,
  onChange,
  class: className,
  disabled,
  ariaLabel,
}: {
  value: T;
  options: SelectOption<T>[];
  onChange: (v: T) => void;
  class?: string;
  disabled?: boolean;
  ariaLabel?: string;
}) {
  const [open, setOpen] = useState(false);
  const [dropUp, setDropUp] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const selected = options.find((o) => o.value === value);

  // Click outside or Escape to close without dismissing outer settings modal.
  useEffect(() => {
    if (!open) return;
    const handler = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
      }
    };
    document.addEventListener('mousedown', handler);
    window.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('mousedown', handler);
      window.removeEventListener('keydown', onKeyDown, true);
    };
  }, [open]);

  const toggleOpen = () => {
    if (disabled) return;
    if (!open && ref.current) {
      // rect / bounds 为 :root CSS zoom 后的视觉坐标，换算回布局像素再与菜单高度阈值比较。
      const zoom = getPageZoom() || 1.0;
      const rect = ref.current.getBoundingClientRect();
      const scrollParent = ref.current.closest('.system-settings-content, .modal-body, .modal-content');
      const bounds = scrollParent ? scrollParent.getBoundingClientRect() : { top: 0, bottom: window.innerHeight };
      const spaceBelow = (bounds.bottom - rect.bottom) / zoom;
      const spaceAbove = (rect.top - bounds.top) / zoom;
      setDropUp(spaceBelow < 220 && spaceAbove > spaceBelow);
    }
    setOpen((prev) => !prev);
  };

  return (
    <div ref={ref} class={'custom-select' + (className ? ' ' + className : '')}>
      <button
        type="button"
        class={'custom-select-trigger' + (open ? ' open' : '')}
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        title={selected?.title}
        disabled={disabled}
        onClick={toggleOpen}
      >
        <span class="custom-select-value">{selected?.selectedLabel ?? selected?.label ?? value}</span>
        <svg class="custom-select-arrow" width="12" height="12" viewBox="0 0 24 24" fill="none"
          stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
          <polyline points="6 9 12 15 18 9" />
        </svg>
      </button>
      {open && (
        <div class={'custom-select-dropdown' + (dropUp ? ' is-up' : '')} role="listbox" aria-label={ariaLabel}>
          {options.map((o) => (
            <div
              key={o.value}
              role="option"
              aria-selected={o.value === value}
              title={o.title}
              class={'custom-select-option' + (o.value === value ? ' selected' : '')}
              onClick={() => {
                onChange(o.value);
                setOpen(false);
              }}
            >
              {o.label}
              {o.value === value && (
                <svg class="custom-select-check" width="12" height="12" viewBox="0 0 24 24" fill="none"
                  stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round">
                  <polyline points="20 6 9 17 4 12" />
                </svg>
              )}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
