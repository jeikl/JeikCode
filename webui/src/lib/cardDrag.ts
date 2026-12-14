/**
 * Viewport-clamped dragging helpers for center-stage & corner-dock interactive cards.
 */

export interface DragOffset {
  x: number;
  y: number;
}

export interface CardHeaderDragProps {
  onPointerDown: (e: PointerEvent) => void;
  onPointerMove: (e: PointerEvent) => void;
  onPointerUp: (e: PointerEvent) => void;
  onPointerCancel: (e: PointerEvent) => void;
  onDblClick?: () => void;
  dragging?: boolean;
  title?: string;
}

export interface DragRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
  width: number;
  height: number;
}

/**
 * Return `true` when pointer-down hits an interactive control (close button,
 * inputs, links, etc.) inside the header so dragging never swallows clicks.
 */
export function isDragIgnoredTarget(target: EventTarget | null): boolean {
  if (typeof Element === 'undefined') {
    if (!target || typeof (target as { closest?: unknown }).closest !== 'function') {
      return false;
    }
  } else if (!(target instanceof Element)) {
    return false;
  }
  return (
    (target as Element).closest(
      'button, a, input, textarea, select, [role="button"], [contenteditable="true"]',
    ) !== null
  );
}

/**
 * Clamp a proposed drag offset so at least part of the card stays inside the
 * viewport and its draggable header always remains reachable.
 */
export function clampCardDragOffset(input: {
  baseOffset: DragOffset;
  deltaX: number;
  deltaY: number;
  cardRect: DragRect;
  viewportWidth: number;
  viewportHeight: number;
  margin?: number;
}): DragOffset {
  const {
    baseOffset,
    deltaX,
    deltaY,
    cardRect,
    viewportWidth,
    viewportHeight,
    margin = 12,
  } = input;
  const nextX = baseOffset.x + deltaX;
  const nextY = baseOffset.y + deltaY;

  const baseLeft = cardRect.left - baseOffset.x;
  const baseTop = cardRect.top - baseOffset.y;

  const minVisibleX = Math.min(120, Math.max(0, cardRect.width));
  const minLeft = margin - (cardRect.width - minVisibleX);
  const maxLeft = Math.max(minLeft, viewportWidth - margin - minVisibleX);
  const clampedLeft = Math.min(maxLeft, Math.max(minLeft, baseLeft + nextX));

  const headerKeepH = Math.min(56, Math.max(0, cardRect.height));
  const minTop = margin;
  const maxTop = Math.max(minTop, viewportHeight - headerKeepH - margin);
  const clampedTop = Math.min(maxTop, Math.max(minTop, baseTop + nextY));

  return {
    x: clampedLeft - baseLeft,
    y: clampedTop - baseTop,
  };
}
