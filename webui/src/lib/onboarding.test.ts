import test from 'node:test';
import assert from 'node:assert/strict';

import {
  clearOnboardingDone,
  markOnboardingDone,
  onboardingDone,
  shouldOpenOnboardingAfterUpgradeCheck,
} from './onboarding.ts';

function installMockStorage() {
  const map = new Map<string, string>();
  const storage = {
    getItem(key: string) {
      return map.has(key) ? map.get(key)! : null;
    },
    setItem(key: string, val: string) {
      map.set(key, String(val));
    },
    removeItem(key: string) {
      map.delete(key);
    },
  };
  (globalThis as any).localStorage = storage;
  return () => {
    delete (globalThis as any).localStorage;
  };
}

test('onboarding storage helpers manage done flag cleanly', () => {
  const cleanup = installMockStorage();
  try {
    assert.equal(onboardingDone(), false);
    markOnboardingDone();
    assert.equal(onboardingDone(), true);
    clearOnboardingDone();
    assert.equal(onboardingDone(), false);
  } finally {
    cleanup();
  }
});

test('bootstrapped empty assets clear stale onboardingDone and open wizard when no models exist', () => {
  const res = shouldOpenOnboardingAfterUpgradeCheck({
    bootstrapped: true,
    shouldPrompt: false,
    diffsCount: 0,
    modelsCount: 0,
    done: true,
    handledInSession: false,
  });
  assert.deepEqual(res, { clearDone: true, openOnboarding: true });
});

test('non-bootstrapped WebUI opens wizard when no models exist and onboarding not yet done', () => {
  assert.deepEqual(
    shouldOpenOnboardingAfterUpgradeCheck({
      bootstrapped: false,
      shouldPrompt: false,
      diffsCount: 0,
      modelsCount: 0,
      done: false,
    }),
    { clearDone: false, openOnboarding: true },
  );
});

test('upgrade diff modal defers onboarding until diff modal finishes', () => {
  assert.deepEqual(
    shouldOpenOnboardingAfterUpgradeCheck({
      bootstrapped: false,
      shouldPrompt: true,
      diffsCount: 3,
      modelsCount: 0,
      done: false,
    }),
    { clearDone: false, openOnboarding: false },
  );
});

test('never opens onboarding when models exist or handled in current session', () => {
  assert.deepEqual(
    shouldOpenOnboardingAfterUpgradeCheck({
      bootstrapped: true,
      modelsCount: 1,
      done: true,
    }),
    { clearDone: false, openOnboarding: false },
  );
  assert.deepEqual(
    shouldOpenOnboardingAfterUpgradeCheck({
      bootstrapped: true,
      modelsCount: 0,
      done: true,
      handledInSession: true,
    }),
    { clearDone: false, openOnboarding: false },
  );
});
