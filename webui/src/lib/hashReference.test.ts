import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  detectHashReferenceRange,
  hasReferenceLabel,
  mergeHashReferences,
  replaceHashReferenceRange,
  upsertHashReference,
  type HashReferenceLabel,
} from './hashReference.ts';

test('hasReferenceLabel matches inline and multiline standalone tokens', () => {
  assert.equal(hasReferenceLabel('&projA/sess1 compare with &projB/sess2', '&projA/sess1'), true);
  assert.equal(hasReferenceLabel('&projA/sess1 compare with &projB/sess2', '&projB/sess2'), true);
  assert.equal(hasReferenceLabel('check\n&projA please', '&projA'), true);
  assert.equal(hasReferenceLabel('&projA_extra', '&projA'), false);
  assert.equal(hasReferenceLabel('http://host/?a=1&projA', '&projA'), false);
});

test('detectHashReferenceRange handles inline multi-reference and ignores URLs or &&', () => {
  const first = detectHashReferenceRange('compare &pro', 'compare &pro'.length, null);
  assert.deepEqual(first, { start: 8, end: 12, query: 'pro' });

  assert.equal(detectHashReferenceRange('https://x.test?a=1&b=2', 22, null), null);
  assert.equal(detectHashReferenceRange('cmd && echo', 6, null), null);

  const existing: HashReferenceLabel[] = [
    { label: '&projA', project_hash: '0123456789abcdef' },
  ];
  const second = detectHashReferenceRange(
    '&projA and &projB',
    '&projA and &projB'.length,
    null,
    existing,
  );
  assert.deepEqual(second, { start: 11, end: 17, query: 'projB' });

  const sessionDrill = detectHashReferenceRange(
    '&projA and &projB/my sess',
    '&projA and &projB/my sess'.length,
    'projB',
    existing,
  );
  assert.deepEqual(sessionDrill, { start: 11, end: 25, query: 'my sess' });
});

test('replaceHashReferenceRange preserves surrounding text and upsertHashReference deduplicates up to 8', () => {
  const text = 'Compare &projB with &projA';
  const range = detectHashReferenceRange(text, 'Compare &projB'.length, null)!;
  const replaced = replaceHashReferenceRange(text, range, '&projB/sess2 ');
  assert.equal(replaced.text, 'Compare &projB/sess2  with &projA');
  assert.equal(replaced.cursor, 'Compare &projB/sess2 '.length);

  let refs: HashReferenceLabel[] = [];
  for (let i = 0; i < 10; i++) {
    refs = upsertHashReference(refs, {
      label: `&p${i}`,
      project_hash: `000000000000000${i}`,
    });
  }
  assert.equal(refs.length, 8);
  assert.equal(refs[0].label, '&p2');

  const merged = mergeHashReferences(
    [{ label: '&p2', project_hash: '0000000000000002' }],
    [
      { label: '&p2', project_hash: '0000000000000002' },
      { label: '&p3', project_hash: '0000000000000003' },
    ],
  );
  assert.equal(merged.length, 2);
});
