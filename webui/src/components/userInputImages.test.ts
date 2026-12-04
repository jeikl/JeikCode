import { test } from 'node:test';
import assert from 'node:assert/strict';
import { convertPastedImages, pasteText } from './userInputImages.ts';

test('image-only paste preserves selected text; mixed paste replaces selection', () => {
  assert.equal(pasteText('original text', '', 0, 8), 'original text');
  assert.equal(pasteText('original text', 'new', 0, 8), 'new text');
});

test('image conversion keeps valid responses and reports large, null and thrown failures', async () => {
  const files = [
    { name: 'good.png', size: 3 }, { name: 'large.png', size: 11 },
    { name: 'bad.png', size: 2 }, { name: 'throws.png', size: 1 },
    { name: 'second.png', size: 1 },
  ] as File[];
  const errors: string[] = [];
  const images = await convertPastedImages(files, 10, async (file) => {
    if (file.name === 'throws.png') throw new Error('decode failed');
    if (file.name === 'bad.png') return null;
    return { media_type: 'image/png', data: file.name };
  }, (kind, file) => errors.push(`${kind}:${file.name}`));
  assert.deepEqual(images, [
    { media_type: 'image/png', data: 'good.png' },
    { media_type: 'image/png', data: 'second.png' },
  ]);
  assert.deepEqual(errors, ['large:large.png', 'decode:bad.png', 'decode:throws.png']);
});
