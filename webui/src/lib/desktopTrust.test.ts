import test from 'node:test';
import assert from 'node:assert/strict';
import {
  commitDesktopTokenTrust,
  getDesktopTrustedToken,
  isDesktopShell,
  prepareDesktopTokenTrust,
  revertDesktopTokenTrust,
} from './desktopTrust.ts';

test('isDesktopShell ignores query params when native Tauri bridge is absent', () => {
  const prev = (globalThis as any).window;
  try {
    (globalThis as any).window = { location: { search: '?desktop=1' } };
    assert.equal(isDesktopShell(), false);
  } finally {
    if (prev === undefined) delete (globalThis as any).window;
    else (globalThis as any).window = prev;
  }
});

test('desktopTrust invokes native bridge commands when __TAURI__ is present', async () => {
  const prev = (globalThis as any).window;
  const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = [];
  try {
    (globalThis as any).window = {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args?: Record<string, unknown>) => {
            calls.push({ cmd, args });
            if (cmd === 'desktop_get_trusted_token') {
              return { token: null, locked: true, reason: 'external_change' };
            }
            return undefined;
          },
        },
      },
    };
    assert.equal(isDesktopShell(), true);
    const status = await getDesktopTrustedToken();
    assert.deepEqual(status, { token: null, locked: true, reason: 'external_change' });
    assert.equal(await prepareDesktopTokenTrust('tok-new'), true);
    assert.equal(await commitDesktopTokenTrust('tok-new'), true);
    await revertDesktopTokenTrust();
    assert.deepEqual(
      calls.map((c) => c.cmd),
      [
        'desktop_get_trusted_token',
        'desktop_prepare_token_trust',
        'desktop_commit_token_trust',
        'desktop_revert_token_trust',
      ],
    );
  } finally {
    if (prev === undefined) delete (globalThis as any).window;
    else (globalThis as any).window = prev;
  }
});
