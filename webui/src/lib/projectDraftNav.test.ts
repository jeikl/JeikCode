import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import {
  resolveNewSessionProjectHash,
  shouldApplyBootstrapProject,
  shouldApplyRestoredSession,
} from './projectDraftNav.ts';

test('resolveNewSessionProjectHash syncs target project hash when switching projects', () => {
  assert.equal(resolveNewSessionProjectHash('hash-old', '/repo/b', 'hash-b'), 'hash-b');
  assert.equal(resolveNewSessionProjectHash('hash-old', '/repo/b', undefined), '');
  assert.equal(resolveNewSessionProjectHash('hash-old', undefined, 'hash-b'), 'hash-old');
});

test('shouldApplyBootstrapProject discards stale bootstrap after user navigation', () => {
  assert.equal(shouldApplyBootstrapProject(false, { working_dir: '/a' }, 0), true);
  assert.equal(shouldApplyBootstrapProject(false, { working_dir: '/a' }, 1), false);
  assert.equal(shouldApplyBootstrapProject(true, { working_dir: '/a' }, 0), false);
  assert.equal(shouldApplyBootstrapProject(false, null, 0), false);
});

test('shouldApplyRestoredSession discards stale restore when navSeq advances mid-flight', () => {
  assert.equal(shouldApplyRestoredSession(false, 0, 0), true);
  assert.equal(shouldApplyRestoredSession(false, 0, 1), false);
  assert.equal(shouldApplyRestoredSession(true, 1, 1), false);
});
