import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { isCommitHash } from './markdownCommit.ts';

test('recognizes complete hashes with nearby commit context', () => {
  assert.equal(isCommitHash('a1b2c3d', 'Commit: ', ''), true);
  assert.equal(isCommitHash('A'.repeat(40), '提交 ', ' 的修改'), true);
  assert.equal(isCommitHash('1234567', '', ' 提交'), true);
  assert.equal(isCommitHash('abcdef0', 'git cherry-pick ', ''), true);
});

test('rejects unrelated hex and malformed or out-of-range hashes', () => {
  assert.equal(isCommitHash('abcdef0', 'color: ', ''), false);
  assert.equal(isCommitHash('abcdef', 'commit ', ''), false);
  assert.equal(isCommitHash('a'.repeat(41), 'commit ', ''), false);
  assert.equal(isCommitHash('abcdefg', 'commit ', ''), false);
  assert.equal(isCommitHash('abcdef0 extra', 'commit ', ''), false);
  assert.equal(isCommitHash('abcdef0', 'commit describes the color ', ''), false);
});
