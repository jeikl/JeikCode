/**
 * Composer auto-height measurement that never disturbs the transcript viewport.
 *
 * The usual `height:auto` → `scrollHeight` dance transiently collapses the
 * textarea. Because the composer is a flex sibling of the message timeline, the
 * timeline's scrollport grows during that measurement; the browser clamps the
 * current `scrollTop` to the new (smaller) maximum, and when the textarea is
 * restored the clamp stays. The final container height matches the pre-measure
 * height, so no ResizeObserver tick arrives and the bottom-follow is silently
 * left a composer-height above the tail. The clamp also emits a scroll event
 * that looks exactly like a reader scrolling up.
 *
 * Pinning the timeline to its current box for the synchronous measure removes
 * the clamp at the source: the scrollport never grows, so `scrollTop` is never
 * rewritten. The pin is restored in `finally` so an exception in the
 * measurement can never leave the layout frozen.
 */

/** Default maximum rendered composer height (px). */
export const COMPOSER_MAX_HEIGHT = 160;

export interface ComposerScrollerLike {
  clientHeight: number;
  style: { flex: string; height: string };
}

export interface ComposerTextareaLike {
  style: { height: string };
  scrollHeight: number;
}

/**
 * Run `mutate` while the timeline keeps its current height. The caller restores
 * the exact box afterwards; only synchronous layout work belongs here.
 */
export function withPinnedTimelineViewport<T>(
  scroller: ComposerScrollerLike | null,
  mutate: () => T,
): T {
  const viewport = scroller && scroller.clientHeight > 0 ? scroller.clientHeight : 0;
  if (!scroller || viewport === 0) return mutate();
  const prevFlex = scroller.style.flex;
  const prevHeight = scroller.style.height;
  // `flex: 1 1 0%` wins over an inline height in a column flex container, so
  // both the flex basis and the box height must be frozen together.
  scroller.style.flex = '0 0 auto';
  scroller.style.height = `${viewport}px`;
  try {
    return mutate();
  } finally {
    scroller.style.flex = prevFlex;
    scroller.style.height = prevHeight;
  }
}

/**
 * Resize the composer textarea to its content height (capped at `maxHeight`)
 * without letting the surrounding timeline scrollport change mid-measure.
 */
export function resizeComposerTextarea(
  textarea: ComposerTextareaLike | null,
  scroller: ComposerScrollerLike | null,
  maxHeight = COMPOSER_MAX_HEIGHT,
): void {
  if (!textarea) return;
  withPinnedTimelineViewport(scroller, () => {
    textarea.style.height = 'auto';
    textarea.style.height = `${Math.min(textarea.scrollHeight, maxHeight)}px`;
  });
}

/**
 * Collapse the composer back to its intrinsic one-line height without clamping
 * the timeline (used when a draft is cleared after sending).
 */
export function collapseComposerTextarea(
  textarea: ComposerTextareaLike | null,
  scroller: ComposerScrollerLike | null,
): void {
  if (!textarea) return;
  withPinnedTimelineViewport(scroller, () => {
    textarea.style.height = 'auto';
  });
}

/** 仅在以粗指针（触屏手机/平板）为主的设备上依赖软键盘开合状态控制收缩，避免窄屏桌面端误收起。 */
export function isTouchSoftKeyboardDevice(): boolean {
  if (typeof window === 'undefined') return false;
  if (typeof window.matchMedia === 'function') {
    if (window.matchMedia('(pointer: coarse)').matches) return true;
    if (window.matchMedia('(pointer: fine)').matches) return false;
  }
  return 'ontouchstart' in window;
}

export interface CompactSingleLineCapacityInput {
  /** `.input-box` 外框宽度（不受收起/展开类影响，避免临界宽度来回抖动）。 */
  boxWidth: number;
  /** 单行胶囊中是否显示上下文绿圈。 */
  hasContextRing: boolean;
  /** 单行胶囊右侧发送/停止控制按钮数量（1=单发送或单停止，2=运行中队列发送+停止）。 */
  turnControlCount: 1 | 2;
}

/**
 * 估算移动端单行胶囊（`.input-box.is-mobile-compact`）留给输入框文本的可用宽度。
 * 扣减尺寸与 CSS 保持一致：外框左右 padding `6*2=12`，附件按钮 `34+4=38`，
 * 可选绿圈 `32+4=36`，右侧按钮区 `34+4=38` 或 `(34+6+34)+4=78`，
 * 以及 textarea 左右 padding `4*2=8` 与 `2px` 余量。
 */
export function estimateCompactSingleLineCapacity(input: CompactSingleLineCapacityInput): number {
  if (!(input.boxWidth > 0)) return 0;
  const reserved =
    12 +
    38 +
    (input.hasContextRing ? 36 : 0) +
    (input.turnControlCount === 2 ? 78 : 38) +
    10;
  return Math.max(0, Math.max(0, input.boxWidth) - reserved);
}

let cachedMeasureCanvas: HTMLCanvasElement | null = null;

function estimateFallbackTextWidth(text: string): number {
  let width = 0;
  for (const ch of text) {
    const cp = ch.codePointAt(0) ?? 0;
    const isWide =
      cp >= 0x1100 &&
      (cp <= 0x115f ||
        cp === 0x2329 ||
        cp === 0x232a ||
        (cp >= 0x2e80 && cp <= 0xa4cf && cp !== 0x303f) ||
        (cp >= 0xac00 && cp <= 0xd7a3) ||
        (cp >= 0xf900 && cp <= 0xfaff) ||
        (cp >= 0xfe10 && cp <= 0xfe6f) ||
        (cp >= 0xff00 && cp <= 0xff60) ||
        (cp >= 0xffe0 && cp <= 0xffe6) ||
        cp >= 0x1f000);
    width += isWide ? 13.5 : 7.5;
  }
  return width;
}

/** 借助离屏 Canvas 按元素当前计算字体测量单行文本渲染宽度；无 2D 上下文时回退字符宽度估算。 */
export function measureElementTextWidth(el: HTMLElement, text: string): number {
  if (typeof document === 'undefined' || typeof window === 'undefined') {
    return estimateFallbackTextWidth(text);
  }
  if (!cachedMeasureCanvas) {
    cachedMeasureCanvas = document.createElement('canvas');
  }
  const ctx = cachedMeasureCanvas.getContext('2d');
  if (!ctx) return estimateFallbackTextWidth(text);
  const cs = window.getComputedStyle(el);
  const font =
    cs.font ||
    `${cs.fontStyle || 'normal'} ${cs.fontWeight || '400'} ${cs.fontSize || '13.5px'} ${cs.fontFamily || 'sans-serif'}`;
  ctx.font = font;
  return ctx.measureText(text).width;
}

/** 判断草稿是否超出单行胶囊可容纳范围（含显式换行或超出可用宽度）。 */
export function doesDraftExceedSingleLine(
  text: string,
  availableWidthPx: number,
  measureWidth?: (sample: string) => number,
): boolean {
  if (!text) return false;
  if (/[\r\n]/.test(text)) return true;
  if (availableWidthPx <= 0) return true;
  const width = measureWidth ? measureWidth(text) : estimateFallbackTextWidth(text);
  return width > availableWidthPx;
}

export interface MobileComposerCompactState {
  usesSoftKeyboard: boolean;
  softKeyboardOpen: boolean;
  composerFocused: boolean;
  draftExceedsSingleLine: boolean;
  hasAttachments: boolean;
  uploading: boolean;
  dragOver: boolean;
  hasAttachError: boolean;
  hasInlineMenuOpen: boolean;
}

/**
 * 移动端输入框动态收缩判定：
 * - 触屏软键盘设备：完全由 `softKeyboardOpen` 实时驱动，无软键盘且内容单行/无附件/无内联菜单时自动收缩为单行胶囊，
 *   即使手动收起软键盘未触发 blur 也会立即生效；
 * - 窄屏桌面端（`pointer: fine`）：保留 `composerFocused` 展开，确保仍可点选模型与模式控件。
 */
export function shouldMobileComposerBeCompact(state: MobileComposerCompactState): boolean {
  if (state.usesSoftKeyboard ? state.softKeyboardOpen : state.composerFocused) {
    return false;
  }
  if (
    state.draftExceedsSingleLine ||
    state.hasAttachments ||
    state.uploading ||
    state.dragOver ||
    state.hasAttachError ||
    state.hasInlineMenuOpen
  ) {
    return false;
  }
  return true;
}
