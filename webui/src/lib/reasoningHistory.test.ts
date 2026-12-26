import test from 'node:test';
import assert from 'node:assert/strict';
import { defaultReasoningHistory } from './reasoningHistory.ts';

test('reasoning models default to including reasoning history', () => {
  assert.equal(defaultReasoningHistory(true), 'include');
  assert.equal(defaultReasoningHistory(false), 'exclude');
});

test('explicit history choices are preserved', () => {
  assert.equal(defaultReasoningHistory(true, 'exclude'), 'exclude');
  assert.equal(defaultReasoningHistory(false, 'include'), 'include');
  assert.equal(defaultReasoningHistory(true, null), 'include');
});
