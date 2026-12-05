import assert from 'node:assert/strict';
import test from 'node:test';
import { getMissingModelName, resolveModelSelection } from './modelSelection.ts';

const CATALOG = [
  { provider: 'auto-1mc', is_default: false },
  { provider: 'auto-1mc-coding', is_default: true },
];

test('empty or null values follow the default model', () => {
  const nullRes = resolveModelSelection(CATALOG, null, true);
  assert.equal(nullRes.status, 'default');
  assert.equal(nullRes.model?.provider, 'auto-1mc-coding');

  const blankRes = resolveModelSelection(CATALOG, '   ', true);
  assert.equal(blankRes.status, 'default');
  assert.equal(blankRes.model?.provider, 'auto-1mc-coding');
  assert.equal(getMissingModelName(CATALOG, null, true), null);
});

test('matched selection returns exact model entry', () => {
  const res = resolveModelSelection(CATALOG, ' auto-1mc ', true);
  assert.equal(res.status, 'matched');
  assert.equal(res.model.provider, 'auto-1mc');
  assert.equal(getMissingModelName(CATALOG, 'auto-1mc', true), null);
});

test('missing value before catalog loads reports loading instead of missing', () => {
  const res = resolveModelSelection([], 'auto-1mc-1M', false);
  assert.equal(res.status, 'loading');
  assert.equal(res.requested, 'auto-1mc-1M');
  assert.equal(getMissingModelName([], 'auto-1mc-1M', false), null);
});

test('missing value after catalog loads reports missing instead of falling back to default', () => {
  const res = resolveModelSelection(CATALOG, 'auto-1mc-1M', true);
  assert.equal(res.status, 'missing');
  assert.equal(res.requested, 'auto-1mc-1M');
  assert.equal(getMissingModelName(CATALOG, 'auto-1mc-1M', true), 'auto-1mc-1M');

  const emptyLoaded = resolveModelSelection([], 'auto-1mc-1M', true);
  assert.equal(emptyLoaded.status, 'missing');
  assert.equal(getMissingModelName([], 'auto-1mc-1M', true), 'auto-1mc-1M');
});
