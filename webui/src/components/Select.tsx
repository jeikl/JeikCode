import { ComponentChildren } from 'preact';
import { createPortal } from 'preact/compat';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { getPageZoom } from '../lib/pageZoom';

export interface SelectOption<T extends string> {
  value: T;
  label: ComponentChildren;
  selectedLabel?: ComponentChildren;
  title?: string;
  /** Plain text used by searchable selects; defaults to string labels or title. */
  searchText?: string;
}

interface PortalMenuPos {
  top: number;
  left: number;
  /** 菜单宽度：默认跟随触发器，内容更长时扩展 */
  width: number;
  /** 菜单最宽不超过可视视口 */
  maxWidth: number;
  maxHeight: number;
}

/** Portal 菜单的层级：挂在 body 时高于所有弹窗与确认框。 */
const PORTAL_MENU_Z_INDEX = 2_147_483_647;
let closeOpenSelect: (() => void) | null = null;

export function Select<T extends string>({
  value,
  options,
  onChange,
  class: className,
  disabled,
  ariaLabel,
  portal = false,
  placement = 'bottom',
  menuWidth,
  searchable = false,
  menuMaxHeight,
}: {
  value: T;
  options: SelectOption<T>[];
  onChange: (v: T) => void;
  class?: string;
  disabled?: boolean;
  ariaLabel?: string;
  /** 下拉挂到 document.body 并按视口定位，避免被弹窗 / 滚动容器裁切。 */
  portal?: boolean;
  /** 浮层展开方向；端点行使用左右侧向展开，避免遮挡下一行。 */
  placement?: 'bottom' | 'top' | 'left' | 'right';
  /** 侧向浮层的 preferred 宽度（layout px）。 */
  menuWidth?: number;
  /** Render an inline search field in the trigger and filter options as the user types. */
  searchable?: boolean;
  /** Cap the dropdown height in CSS pixels; the menu scrolls internally. */
  menuMaxHeight?: number;
}) {
  const [open, setOpen] = useState(false);
  const [dropUp, setDropUp] = useState(false);
  const [menuPos, setMenuPos] = useState<PortalMenuPos | null>(null);
  const [query, setQuery] = useState('');
  const [searching, setSearching] = useState(false);
  const [highlight, setHighlight] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const ref = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const listboxId = useRef(`select-${Math.random().toString(36).slice(2)}`).current;

  const normalizedQuery = query.trim().toLowerCase();
  const filteredOptions = searchable && normalizedQuery
    ? options.filter((option) => (
      option.searchText
        ?? (typeof option.label === 'string' ? option.label : option.title)
        ?? option.value
    ).toLowerCase().includes(normalizedQuery))
    : options;

  useEffect(() => {
    setHighlight(0);
  }, [normalizedQuery]);

  useEffect(() => {
    if (!open) {
      setQuery('');
      setSearching(false);
      return;
    }
    setQuery('');
    setSearching(false);
    setHighlight(Math.max(0, options.findIndex((option) => option.value === value)));
    if (searchable) {
      const raf = window.requestAnimationFrame(() => {
        inputRef.current?.focus();
        inputRef.current?.select();
      });
      return () => window.cancelAnimationFrame(raf);
    }
  }, [open, searchable]);

  useEffect(() => {
    if (!open || !menuRef.current) return;
    const menu = menuRef.current;
    const option = menu.querySelector<HTMLElement>('.custom-select-option.active');
    if (!option) return;
    const top = option.offsetTop;
    const bottom = top + option.offsetHeight;
    if (top < menu.scrollTop) menu.scrollTop = top;
    else if (bottom > menu.scrollTop + menu.clientHeight) {
      menu.scrollTop = bottom - menu.clientHeight;
    }
  }, [highlight, open, normalizedQuery]);

  // Click outside or Escape to close without dismissing outer settings modal.
  useEffect(() => {
    if (!open) return;
    const handler = (e: MouseEvent) => {
      const target = e.target as Node;
      if (ref.current?.contains(target) || menuRef.current?.contains(target)) return;
      setOpen(false);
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

  // Portal 菜单：固定定位在可视视口内，下方放不下就翻到上方，两侧都不够时限高并内部滚动。
  // rect 是 :root CSS zoom 之后的视觉坐标，fixed 的 top/left 会被根元素再放大一次，所以统一除以 zoom。
  useLayoutEffect(() => {
    if (!open || !portal) {
      setMenuPos(null);
      return;
    }
    const place = () => {
      const trigger = searchable ? inputRef.current : triggerRef.current;
      const anchor = ref.current ?? trigger;
      const menu = menuRef.current;
      if (!anchor || !menu) return;
      const zoom = getPageZoom() || 1.0;
      const rect = anchor.getBoundingClientRect();
      const visualViewport = window.visualViewport;
      const viewLeft = (visualViewport ? visualViewport.offsetLeft : 0) / zoom;
      const viewTop = (visualViewport ? visualViewport.offsetTop : 0) / zoom;
      const viewWidth = (visualViewport ? visualViewport.width : window.innerWidth) / zoom;
      const viewHeight = (visualViewport ? visualViewport.height : window.innerHeight) / zoom;
      const margin = 8;
      const gap = 4;
      const maxWidth = Math.max(0, viewWidth - margin * 2);
      // 先移除旧宽度约束，量出内容的 max-content 宽度，再以触发器宽度为下限。
      const previousWidth = menu.style.width;
      const previousMinWidth = menu.style.minWidth;
      const previousMaxWidth = menu.style.maxWidth;
      menu.style.width = 'max-content';
      menu.style.minWidth = '0';
      menu.style.maxWidth = `${maxWidth}px`;
      const naturalWidth = menu.getBoundingClientRect().width / zoom;
      menu.style.width = previousWidth;
      menu.style.minWidth = previousMinWidth;
      menu.style.maxWidth = previousMaxWidth;
      const minWidth = Math.max(rect.width / zoom, (menuWidth ?? 0) / zoom);
      const width = Math.max(0, Math.min(Math.max(minWidth, naturalWidth), maxWidth));
      const anchorLeft = rect.left / zoom;
      const anchorTop = rect.top / zoom;
      const anchorBottom = rect.bottom / zoom;
      // box-sizing: border-box 下 max-height 包含上下边框，补回边框高度避免短列表出现 2px 冗余滚动条
      const borderHeight = Math.max(0, menu.offsetHeight - menu.clientHeight);
      const naturalHeight = Math.ceil(menu.scrollHeight + borderHeight);
      let top = anchorBottom + gap;
      let left = anchorLeft;
      let maxHeight = Math.max(48, Math.min(
        menuMaxHeight ?? Number.POSITIVE_INFINITY,
        naturalHeight,
        viewTop + viewHeight - anchorBottom - gap - margin,
      ));

      if (placement === 'top') {
        maxHeight = Math.max(48, Math.min(
          menuMaxHeight ?? Number.POSITIVE_INFINITY,
          naturalHeight,
          anchorTop - viewTop - gap - margin,
        ));
        top = anchorTop - gap - maxHeight;
      } else if (placement === 'left' || placement === 'right') {
        const spaceRight = viewLeft + viewWidth - rect.right / zoom - gap - margin;
        const spaceLeft = anchorLeft - viewLeft - gap - margin;
        const openRight = placement === 'right'
          ? spaceRight >= width || spaceRight >= spaceLeft
          : spaceLeft < width && spaceRight >= width;
        left = openRight ? rect.right / zoom + gap : anchorLeft - width - gap;
        left = Math.max(viewLeft + margin, Math.min(left, viewLeft + viewWidth - width - margin));
        maxHeight = Math.max(48, Math.min(
          menuMaxHeight ?? Number.POSITIVE_INFINITY,
          naturalHeight,
          viewTop + viewHeight - anchorTop - margin,
        ));
        top = Math.max(viewTop + margin, Math.min(anchorTop, viewTop + viewHeight - maxHeight - margin));
      } else {
        const spaceBelow = viewTop + viewHeight - anchorBottom - gap - margin;
        const spaceAbove = anchorTop - viewTop - gap - margin;
        const openBelow = spaceBelow >= naturalHeight || spaceBelow >= spaceAbove;
        maxHeight = Math.max(48, Math.min(
          menuMaxHeight ?? Number.POSITIVE_INFINITY,
          naturalHeight,
          openBelow ? spaceBelow : spaceAbove,
        ));
        top = openBelow
          ? anchorBottom + gap
          : Math.max(viewTop + margin, anchorTop - gap - maxHeight);
        left = Math.max(viewLeft + margin, Math.min(anchorLeft, viewLeft + viewWidth - width - margin));
      }

      const next: PortalMenuPos = {
        top: Math.round(top),
        left: Math.round(left),
        width: Math.round(width),
        maxWidth: Math.round(Math.max(width, viewWidth - margin * 2)),
        maxHeight: Math.round(maxHeight),
      };
      setMenuPos((prev) => (
        prev && prev.top === next.top && prev.left === next.left && prev.width === next.width
          && prev.maxWidth === next.maxWidth && prev.maxHeight === next.maxHeight
          ? prev
          : next
      ));
    };
    place();
    // 第二遍：菜单按 min-width 变宽后重新夹一次左右位置
    const raf = window.requestAnimationFrame(place);
    window.addEventListener('resize', place);
    window.addEventListener('scroll', place, true);
    window.addEventListener('jeikcode:zoom_change', place);
    window.visualViewport?.addEventListener('resize', place);
    window.visualViewport?.addEventListener('scroll', place);
    return () => {
      window.cancelAnimationFrame(raf);
      window.removeEventListener('resize', place);
      window.removeEventListener('scroll', place, true);
      window.removeEventListener('jeikcode:zoom_change', place);
      window.visualViewport?.removeEventListener('resize', place);
      window.visualViewport?.removeEventListener('scroll', place);
    };
  }, [open, portal, placement, menuWidth, menuMaxHeight, filteredOptions.length, normalizedQuery]);

  const toggleOpen = () => {
    if (disabled) return;
    if (!open) {
      if (closeOpenSelect) closeOpenSelect();
      closeOpenSelect = () => setOpen(false);
    } else if (closeOpenSelect) {
      closeOpenSelect = null;
    }
    if (!open && !portal && ref.current) {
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

  const selected = options.find((o) => o.value === value);
  const selectedText = (typeof selected?.selectedLabel === 'string' ? selected.selectedLabel : undefined)
    ?? (typeof selected?.label === 'string' ? selected.label : selected?.title)
    ?? value;
  const selectedDisplay = selected?.selectedLabel ?? selected?.label;
  const hasCustomSelectedDisplay = selectedDisplay != null && typeof selectedDisplay !== 'string';

  const menu = open ? (
    <div
      ref={menuRef}
      class={'custom-select-dropdown' + (!portal && dropUp ? ' is-up' : '')}
      role="listbox"
      id={`select-listbox-${listboxId}`}
      aria-label={ariaLabel}
      style={portal
        ? (menuPos ? {
            position: 'fixed',
            top: `${menuPos.top}px`,
            left: `${menuPos.left}px`,
            right: 'auto',
            width: `${menuPos.width}px`,
            minWidth: `${menuPos.width}px`,
            maxWidth: `${menuPos.maxWidth}px`,
            maxHeight: `${menuPos.maxHeight}px`,
            overflowY: 'auto',
            zIndex: PORTAL_MENU_Z_INDEX,
          } : {
            // 首帧还没有坐标：先按最终宽度隐藏渲染，量出真实宽度后再定位（right 必须为 auto，否则会撑满视口）
            position: 'fixed',
            top: '0',
            left: '0',
            right: 'auto',
            width: 'max-content',
            visibility: 'hidden',
          })
        : undefined}
    >
      {filteredOptions.length === 0 && (
        <div class="custom-select-empty" role="presentation">—</div>
      )}
      {filteredOptions.map((o) => (
        <div
          key={o.value}
          id={`select-option-${listboxId}-${o.value}`}
          role="option"
          aria-selected={o.value === value}
          title={o.title}
          class={'custom-select-option' + (o.value === value ? ' selected' : '') + (filteredOptions[highlight]?.value === o.value ? ' active' : '')}
          onMouseEnter={() => setHighlight(filteredOptions.indexOf(o))}
          onClick={() => {
            onChange(o.value);
            setSearching(false);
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
  ) : null;

  const trigger = searchable ? (
    <div
      class={'custom-select-trigger custom-select-trigger--searchable' + (open ? ' open' : '')}
      onClick={() => { if (!open) toggleOpen(); }}
    >
      <span class="custom-select-searchable-body">
        {!searching && hasCustomSelectedDisplay && (
          <span class="custom-select-selected-display">{selectedDisplay}</span>
        )}
        <input
          ref={inputRef}
          type="text"
          role="combobox"
          aria-label={ariaLabel}
          aria-expanded={open}
          aria-controls={`select-listbox-${listboxId}`}
          aria-autocomplete="list"
          aria-activedescendant={open && filteredOptions[highlight]
            ? `select-option-${listboxId}-${filteredOptions[highlight]!.value}`
            : undefined}
          autoComplete="off"
          spellcheck={false}
          disabled={disabled}
          class={!searching && hasCustomSelectedDisplay ? 'has-custom-selected' : ''}
          value={searching ? query : selectedText}
          onFocus={() => { if (!open) toggleOpen(); }}
          onInput={(event) => {
            setSearching(true);
            setQuery((event.target as HTMLInputElement).value);
            if (!open) toggleOpen();
          }}
          onKeyDown={(event) => {
            if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
              event.preventDefault();
              if (!open) {
                setHighlight(event.key === 'ArrowUp' ? Math.max(0, filteredOptions.length - 1) : 0);
                toggleOpen();
              } else if (filteredOptions.length > 0) {
                const direction = event.key === 'ArrowDown' ? 1 : -1;
                setHighlight((current) => (current + direction + filteredOptions.length) % filteredOptions.length);
              }
            } else if (event.key === 'Enter') {
              event.preventDefault();
              const option = open ? filteredOptions[highlight] : selected;
              if (option) {
                onChange(option.value);
                setSearching(false);
                setOpen(false);
              }
            }
          }}
        />
      </span>
      <svg class="custom-select-arrow" width="12" height="12" viewBox="0 0 24 24" fill="none"
        stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <polyline points="6 9 12 15 18 9" />
      </svg>
    </div>
  ) : (
    <button
      ref={triggerRef}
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
  );

  return (
    <div ref={ref} class={'custom-select' + (className ? ' ' + className : '')}>
      {trigger}
      {menu && (portal && typeof document !== 'undefined' ? createPortal(menu, document.body) : menu)}
    </div>
  );
}
