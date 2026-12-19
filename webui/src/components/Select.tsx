import { ComponentChildren } from 'preact';
import { createPortal } from 'preact/compat';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { getPageZoom } from '../lib/pageZoom';

export interface SelectOption<T extends string> {
  value: T;
  label: ComponentChildren;
  selectedLabel?: ComponentChildren;
  title?: string;
}

interface PortalMenuPos {
  top: number;
  left: number;
  /** 触发器宽度：菜单不窄于它 */
  width: number;
  /** 菜单最宽不超过可视视口 */
  maxWidth: number;
  maxHeight: number;
}

/** Portal 菜单的层级：与其它挂到 body 的浮层菜单一致，高于设置弹窗遮罩（99999）。 */
const PORTAL_MENU_Z_INDEX = 100001;

export function Select<T extends string>({
  value,
  options,
  onChange,
  class: className,
  disabled,
  ariaLabel,
  portal = false,
}: {
  value: T;
  options: SelectOption<T>[];
  onChange: (v: T) => void;
  class?: string;
  disabled?: boolean;
  ariaLabel?: string;
  /** 下拉挂到 document.body 并按视口定位：弹窗 / 滚动容器里不再被 overflow 裁掉。 */
  portal?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [dropUp, setDropUp] = useState(false);
  const [menuPos, setMenuPos] = useState<PortalMenuPos | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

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
      const trigger = triggerRef.current;
      const menu = menuRef.current;
      if (!trigger || !menu) return;
      const zoom = getPageZoom() || 1.0;
      const rect = trigger.getBoundingClientRect();
      const visualViewport = window.visualViewport;
      const viewLeft = (visualViewport ? visualViewport.offsetLeft : 0) / zoom;
      const viewTop = (visualViewport ? visualViewport.offsetTop : 0) / zoom;
      const viewWidth = (visualViewport ? visualViewport.width : window.innerWidth) / zoom;
      const viewHeight = (visualViewport ? visualViewport.height : window.innerHeight) / zoom;
      const margin = 8;
      const gap = 4;
      const width = Math.min(rect.width / zoom, viewWidth - margin * 2);
      const anchorLeft = Math.max(viewLeft + margin, Math.min(rect.left / zoom, viewLeft + viewWidth - width - margin));
      const spaceBelow = viewTop + viewHeight - rect.bottom / zoom - gap - margin;
      const spaceAbove = rect.top / zoom - viewTop - gap - margin;
      // scrollHeight 是完整内容高度，不受当前 max-height 影响
      const natural = menu.scrollHeight;
      const openBelow = spaceBelow >= natural || spaceBelow >= spaceAbove;
      const maxHeight = Math.max(96, Math.min(natural, openBelow ? spaceBelow : spaceAbove));
      const top = openBelow
        ? rect.bottom / zoom + gap
        : Math.max(viewTop + margin, rect.top / zoom - gap - maxHeight);
      // 菜单按内容撑宽（选项不折行）；比触发器宽时若超出视口右缘，整体左移
      const overflow = anchorLeft + menu.offsetWidth - (viewLeft + viewWidth - margin);
      const left = overflow > 0 ? Math.max(viewLeft + margin, anchorLeft - overflow) : anchorLeft;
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
  }, [open, portal, options.length]);

  const toggleOpen = () => {
    if (disabled) return;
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

  const menu = open ? (
    <div
      ref={menuRef}
      class={'custom-select-dropdown' + (!portal && dropUp ? ' is-up' : '')}
      role="listbox"
      aria-label={ariaLabel}
      style={portal
        ? (menuPos ? {
            position: 'fixed',
            top: `${menuPos.top}px`,
            left: `${menuPos.left}px`,
            right: 'auto',
            width: 'max-content',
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
  ) : null;

  return (
    <div ref={ref} class={'custom-select' + (className ? ' ' + className : '')}>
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
      {menu && (portal && typeof document !== 'undefined' ? createPortal(menu, document.body) : menu)}
    </div>
  );
}
