import assert from 'node:assert/strict';
import test from 'node:test';
import { shouldAcceptUserFrame, userMessageAlreadyOnCanvas } from './chatTerminal.ts';

test('userMessageAlreadyOnCanvas matches both persisted id and clientInputId', () => {
  const messages = [
    { role: 'user', id: 'u-disk-1', parts: [{ kind: 'text', text: 'hello' }] },
    { role: 'user', clientInputId: 'u-client-2', parts: [{ kind: 'text', text: 'world' }] },
  ];

  assert.equal(userMessageAlreadyOnCanvas(messages, 'hello', undefined, 'u-disk-1'), true);
  assert.equal(userMessageAlreadyOnCanvas(messages, 'world', undefined, 'u-client-2'), true);
  assert.equal(userMessageAlreadyOnCanvas(messages, 'other', undefined, 'u-missing-3'), false);
  assert.equal(userMessageAlreadyOnCanvas(messages, 'hello', undefined, undefined), false);
});

test('shouldAcceptUserFrame rejects duplicates and legacy no-id replay frames', () => {
  const messages = [
    { role: 'user', id: 'u-1', clientInputId: 'u-1', parts: [{ kind: 'text', text: 'one' }] },
  ];

  // Duplicate by id (live or replay)
  assert.equal(
    shouldAcceptUserFrame({ messages, knownUserId: 'u-1', isReplay: true }),
    false,
  );
  assert.equal(
    shouldAcceptUserFrame({ messages, knownUserId: 'u-1', isReplay: false }),
    false,
  );

  // Legacy replay without any correlation id must not append blindly
  assert.equal(
    shouldAcceptUserFrame({ messages, knownUserId: undefined, isReplay: true }),
    false,
  );

  // Fresh live or id-bearing unpersisted replay frame is accepted once
  assert.equal(
    shouldAcceptUserFrame({ messages, knownUserId: 'u-2', isReplay: true }),
    true,
  );
  assert.equal(
    shouldAcceptUserFrame({ messages, knownUserId: undefined, isReplay: false }),
    true,
  );
});
