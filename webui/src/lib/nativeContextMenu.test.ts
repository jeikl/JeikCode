import assert from 'node:assert/strict';
import { test } from 'node:test';
import { shouldSuppressNativeContextMenu } from './nativeContextMenu.ts';

function fakeTarget(options: { editable?: string; tagName?: string; type?: string } = {}): EventTarget {
  const editable = options.editable
    ? { tagName: options.tagName ?? 'TEXTAREA', type: options.type }
    : null;
  return {
    closest: (selector: string) => (editable && selector.includes('textarea') ? editable : null),
  } as unknown as EventTarget;
}

test('suppresses native context menu on blank areas and non-editable nodes', () => {
  assert.equal(shouldSuppressNativeContextMenu(null), true);
  assert.equal(shouldSuppressNativeContextMenu(fakeTarget()), true);
});

test('keeps native context menu inside editable inputs and textareas', () => {
  assert.equal(
    shouldSuppressNativeContextMenu(fakeTarget({ editable: 'textarea', tagName: 'TEXTAREA' })),
    false,
  );
  assert.equal(
    shouldSuppressNativeContextMenu(fakeTarget({ editable: 'input', tagName: 'INPUT', type: 'text' })),
    false,
  );
  assert.equal(
    shouldSuppressNativeContextMenu(fakeTarget({ editable: 'input', tagName: 'INPUT', type: 'checkbox' })),
    true,
  );
});
