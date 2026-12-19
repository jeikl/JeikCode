import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  sortReasoningLevels,
  STANDARD_REASONING_LEVELS,
} from './reasoningLevels.ts';

test('recommended reasoning levels are restored to the global ladder order', () => {
  assert.deepEqual(sortReasoningLevels(['high', 'low', 'max']), [
    'low',
    'high',
    'max',
  ]);
  assert.deepEqual(
    sortReasoningLevels(['max', 'off', 'medium', 'minimal', 'xhigh', 'high', 'low']),
    STANDARD_REASONING_LEVELS,
  );
  assert.deepEqual(
    sortReasoningLevels(['ultra', 'max', 'high', 'low', 'xhigh']),
    ['low', 'high', 'xhigh', 'max', 'ultra'],
  );
});

test('unknown reasoning levels keep their relative order after known levels', () => {
  assert.deepEqual(
    sortReasoningLevels(['max', 'ultra', 'low', 'turbo', 'HIGH']),
    ['low', 'HIGH', 'max', 'ultra', 'turbo'],
  );
});
