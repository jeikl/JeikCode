import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { canSyncNetworkSecurity } from './networkSecurityState.ts';

test('remote network security snapshots sync only when the editor is idle', () => {
  assert.equal(canSyncNetworkSecurity(false, false), true);
  assert.equal(canSyncNetworkSecurity(true, false), false);
  assert.equal(canSyncNetworkSecurity(false, true), false);
  assert.equal(canSyncNetworkSecurity(true, true), false);
});
