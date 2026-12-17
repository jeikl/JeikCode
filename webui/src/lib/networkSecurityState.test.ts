import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import {
  applySecurityPresetMode,
  canSyncNetworkSecurity,
  normalizeWhitelistEntry,
  sanitizeWhitelist,
} from './networkSecurityState.ts';

test('remote network security snapshots sync only when the editor is idle', () => {
  assert.equal(canSyncNetworkSecurity(false, false), true);
  assert.equal(canSyncNetworkSecurity(true, false), false);
  assert.equal(canSyncNetworkSecurity(false, true), false);
  assert.equal(canSyncNetworkSecurity(true, true), false);
});

test('normalizeWhitelistEntry appends /32 to bare IPv4 and validates CIDR masks', () => {
  assert.equal(normalizeWhitelistEntry('192.168.1.5'), '192.168.1.5/32');
  assert.equal(normalizeWhitelistEntry(' 10.0.0.0/8 '), '10.0.0.0/8');
  assert.equal(normalizeWhitelistEntry('172.16.0.0/16'), '172.16.0.0/16');
  assert.equal(normalizeWhitelistEntry('192.168.1.0/24'), '192.168.1.0/24');
  assert.equal(normalizeWhitelistEntry('192.168.1.5/32'), '192.168.1.5/32');
  assert.equal(normalizeWhitelistEntry('::1'), '::1/128');
  assert.equal(normalizeWhitelistEntry('FD00::/8'), 'fd00::/8');
  assert.equal(normalizeWhitelistEntry('192.168.1.256'), null);
  assert.equal(normalizeWhitelistEntry('192.168.1.0/33'), null);
  assert.equal(normalizeWhitelistEntry('192.168.1.0/abc'), null);
  assert.equal(normalizeWhitelistEntry('::1/129'), null);
  assert.equal(normalizeWhitelistEntry(''), null);
  assert.equal(normalizeWhitelistEntry('example.com'), null);
});

test('sanitizeWhitelist deduplicates and preserves valid entries in order', () => {
  assert.deepEqual(
    sanitizeWhitelist(['192.168.1.5', '192.168.1.5/32', '10.0.0.0/8', 'bad']),
    ['192.168.1.5/32', '10.0.0.0/8'],
  );
});

test('applySecurityPresetMode preserves whitelist while resetting preset flags', () => {
  const custom = {
    mode: 'custom' as const,
    allow_loopback: true,
    allow_private: true,
    allow_link_local: false,
    allow_cgnat: false,
    allow_whitelist: true,
    whitelist: ['192.168.50.0/24'],
    require_intranet_https: true,
    require_public_https: true,
  };
  const strict = applySecurityPresetMode(custom, 'strict');
  assert.equal(strict.allow_whitelist, false);
  assert.equal(strict.allow_loopback, false);
  assert.equal(strict.require_intranet_https, false);
  assert.equal(strict.require_public_https, false);
  assert.deepEqual(strict.whitelist, ['192.168.50.0/24']);
  const intranetHttps = applySecurityPresetMode(strict, 'intranet_https');
  assert.equal(intranetHttps.mode, 'intranet_https');
  assert.equal(intranetHttps.allow_loopback, true);
  assert.equal(intranetHttps.allow_private, true);
  assert.equal(intranetHttps.allow_cgnat, true);
  assert.equal(intranetHttps.allow_link_local, false);
  assert.equal(intranetHttps.allow_whitelist, false);
  assert.equal(intranetHttps.require_intranet_https, true);
  assert.equal(intranetHttps.require_public_https, false);
  assert.deepEqual(intranetHttps.whitelist, ['192.168.50.0/24']);
  const backToCustom = applySecurityPresetMode(intranetHttps, 'custom');
  assert.equal(backToCustom.mode, 'custom');
  assert.equal(backToCustom.require_intranet_https, true);
  assert.equal(backToCustom.require_public_https, false);
  assert.deepEqual(backToCustom.whitelist, ['192.168.50.0/24']);
});
