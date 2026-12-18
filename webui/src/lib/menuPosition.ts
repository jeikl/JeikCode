// Fixed-position menu coordinates under `:root { zoom }`.
//
// The app implements page zoom with CSS `zoom` on <html>. `clientX/clientY` are
// visual coordinates (already zoomed), while a fixed menu's `top/left` are
// zoomed AGAIN by the root element. Dividing by the zoom factor once (and
// clamping against the zoomed viewport) keeps the menu exactly under the
// cursor at every scale — the same strict anti-drift recipe used by the file
// explorer context menu.

import { getPageZoom } from './pageZoom.ts';

export interface MenuPoint {
  left: number;
  top: number;
}

export interface AnchoredMenuPos {
  left: number;
  top?: number;
  bottom?: number;
}

export interface AnchorRectLike {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

export interface AnchoredDropdownOptions {
  /** Estimated menu height, in zoom-normalized layout pixels. */
  menuHeight: number;
  /** Minimum menu width, in zoom-normalized layout pixels. */
  minWidth?: number;
  margin?: number;
  zoom?: number;
  viewportLeft?: number;
  viewportTop?: number;
  viewportWidth?: number;
  viewportHeight?: number;
}

export interface AnchoredDropdownCoords {
  left: number;
  top: number;
  width: number;
}

export interface MenuPointOptions {
  /** Viewport edge padding, in the same (zoom-normalized) coordinate space. */
  margin?: number;
  /** Override for tests / callers that already resolved the zoom. */
  zoom?: number;
  viewportWidth?: number;
  viewportHeight?: number;
}

/**
 * Pure geometry: anchor a dropdown menu to a button's left edge so it expands
 * toward the right (keeping clear of the window's left edge even inside narrow
 * sidebars), clamping cleanly against the viewport right edge on narrow screens
 * and flipping above the button when vertical space below is insufficient.
 */
export function anchoredMenuCoords(
  anchorRect: AnchorRectLike,
  estWidth: number,
  estHeight: number,
  options: MenuPointOptions = {},
): AnchoredMenuPos {
  const zoom = options.zoom || (getPageZoom() || 1.0);
  const viewportWidth = options.viewportWidth
    ?? (typeof window !== 'undefined' ? window.innerWidth : 0);
  const viewportHeight = options.viewportHeight
    ?? (typeof window !== 'undefined' ? window.innerHeight : 0);
  const margin = options.margin ?? 8;

  const vw = viewportWidth / zoom;
  const preferredLeft = anchorRect.left / zoom;
  const maxLeft = Math.max(margin, vw - estWidth - margin);
  const left = Math.round(Math.max(margin, Math.min(preferredLeft, maxLeft)));

  const spaceBelow = (viewportHeight - anchorRect.bottom) / zoom;
  if (spaceBelow < estHeight + margin) {
    return {
      left,
      bottom: Math.round((viewportHeight - anchorRect.top + 4) / zoom),
    };
  }
  return {
    left,
    top: Math.round((anchorRect.bottom + 4) / zoom),
  };
}

/**
 * Pure geometry: anchor a fixed dropdown below its trigger while normalizing
 * root CSS `zoom` and respecting the visible viewport (including mobile
 * `visualViewport` offsets when the soft keyboard pans the page).
 */
export function anchoredDropdownCoords(
  anchorRect: AnchorRectLike,
  options: AnchoredDropdownOptions,
): AnchoredDropdownCoords {
  const zoom = options.zoom || (getPageZoom() || 1.0);
  const viewportWidth = (options.viewportWidth
    ?? (typeof window !== 'undefined' ? window.innerWidth : 0)) / zoom;
  const viewportHeight = (options.viewportHeight
    ?? (typeof window !== 'undefined' ? window.innerHeight : 0)) / zoom;
  const viewportLeft = (options.viewportLeft ?? 0) / zoom;
  const viewportTop = (options.viewportTop ?? 0) / zoom;
  const margin = options.margin ?? 8;
  const anchorLeft = anchorRect.left / zoom;
  const anchorTop = anchorRect.top / zoom;
  const anchorBottom = anchorRect.bottom / zoom;
  const width = Math.max(
    (anchorRect.right - anchorRect.left) / zoom,
    options.minWidth ?? 0,
  );
  const maxLeft = Math.max(viewportLeft + margin, viewportLeft + viewportWidth - width - margin);
  const left = Math.max(viewportLeft + margin, Math.min(anchorLeft, maxLeft));
  const spaceBelow = viewportTop + viewportHeight - anchorBottom;
  const spaceAbove = anchorTop - viewportTop;
  const top = spaceBelow >= options.menuHeight || spaceBelow >= spaceAbove
    ? anchorBottom + 4
    : Math.max(viewportTop + margin, anchorTop - options.menuHeight - 4);
  return {
    left: Math.round(left),
    top: Math.round(top),
    width: Math.round(width),
  };
}

/**
 * Pure geometry: keep the menu's top-left inside the viewport, flipping to the
 * other side of the anchor when it would overflow the right/bottom edge.
 */
export function clampMenuPoint(
  rawX: number,
  rawY: number,
  width: number,
  height: number,
  viewportWidth: number,
  viewportHeight: number,
  margin = 10,
): MenuPoint {
  const maxX = viewportWidth - margin;
  const maxY = viewportHeight - margin;
  const left = rawX + width > maxX ? Math.max(margin, rawX - width) : rawX;
  const top = rawY + height > maxY ? Math.max(margin, rawY - height) : rawY;
  return { left, top };
}

/**
 * Convert a mouse event's viewport point into `position: fixed` menu
 * coordinates, accounting for page zoom.
 */
export function menuPointFromEvent(
  clientX: number,
  clientY: number,
  width: number,
  height: number,
  options: MenuPointOptions = {},
): MenuPoint {
  const zoom = options.zoom ?? (getPageZoom() || 1.0);
  const viewportWidth = options.viewportWidth
    ?? (typeof window !== 'undefined' ? window.innerWidth : 0);
  const viewportHeight = options.viewportHeight
    ?? (typeof window !== 'undefined' ? window.innerHeight : 0);
  return clampMenuPoint(
    Math.round(clientX / zoom),
    Math.round(clientY / zoom),
    width,
    height,
    viewportWidth / zoom,
    viewportHeight / zoom,
    options.margin ?? 10,
  );
}
