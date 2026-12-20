/**
 * Suppress the browser / WebView native context menu while preserving
 * application-owned context menus (they open from their own contextmenu
 * handlers and remain unaffected by preventing the default action).
 *
 * Native editing menus stay available inside real text inputs and
 * contenteditable elements so cut/copy/paste keeps working there.
 */

type ContextTarget = {
  closest?: (selector: string) => unknown;
  tagName?: string;
  type?: string;
};

const EDITABLE_SELECTOR =
  'input, textarea, [contenteditable=""], [contenteditable="true"], [contenteditable="plaintext-only"]';

const NON_TEXT_INPUT_TYPES = new Set([
  'button',
  'checkbox',
  'color',
  'file',
  'hidden',
  'image',
  'radio',
  'range',
  'reset',
  'submit',
]);

function isEditableContextTarget(target: EventTarget | null): boolean {
  const el = target as ContextTarget | null;
  if (!el || typeof el.closest !== 'function') return false;
  const editable = el.closest(EDITABLE_SELECTOR) as ContextTarget | null;
  if (!editable) return false;
  if (editable.tagName?.toLowerCase() === 'input') {
    return !NON_TEXT_INPUT_TYPES.has((editable.type || 'text').toLowerCase());
  }
  return true;
}

export function shouldSuppressNativeContextMenu(target: EventTarget | null): boolean {
  return !isEditableContextTarget(target);
}

export function installNativeContextMenuSuppression(doc: Document = document): () => void {
  const onContextMenu = (event: Event) => {
    if (shouldSuppressNativeContextMenu(event.target)) {
      event.preventDefault();
    }
  };
  doc.addEventListener('contextmenu', onContextMenu, { capture: true });
  return () => doc.removeEventListener('contextmenu', onContextMenu, { capture: true });
}
