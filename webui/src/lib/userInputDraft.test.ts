import assert from 'node:assert/strict';
import test from 'node:test';
import type { UserInputRequestEvent } from '../api.ts';
import {
  answerStateToStepDraft,
  clearUserInputDraft,
  emptyAnswerState,
  emptyStepDraft,
  isTextEditingTarget,
  loadUserInputDraft,
  OTHER_OPTION_SENTINEL,
  resolveMaxStepImageBytes,
  resolveUserInputActionShortcut,
  resolveUserInputOptionIndex,
  saveUserInputDraft,
  stepDraftToAnswerState,
  stepDraftToWireResponse,
  toggleSingleOptionSelection,
} from './userInputDraft.ts';

function makeMemoryStorage() {
  const store = new Map<string, string>();
  return {
    getItem: (k: string) => (store.has(k) ? store.get(k)! : null),
    setItem: (k: string, v: string) => {
      store.set(k, v);
    },
    removeItem: (k: string) => {
      store.delete(k);
    },
    clear: () => store.clear(),
    key: (idx: number) => Array.from(store.keys())[idx] ?? null,
    get length() {
      return store.size;
    },
  };
}

const g = globalThis as unknown as {
  window?: { localStorage: Storage; sessionStorage: Storage };
};
const localStorageMock = makeMemoryStorage();
const sessionStorageMock = makeMemoryStorage();
g.window = {
  localStorage: localStorageMock as unknown as Storage,
  sessionStorage: sessionStorageMock as unknown as Storage,
};

function makeBatchReq(requestId = 11): UserInputRequestEvent {
  return {
    type: 'user_input_request',
    request_id: requestId,
    session_id: 'sess-alpha',
    header: 'Batch',
    question: 'Fallback',
    mode: 'single',
    options: [],
    questions: [
      {
        header: 'Q1',
        question: 'Pick one option',
        mode: 'single',
        options: [{ label: 'Alpha' }, { label: 'Beta' }],
      },
      {
        header: 'Q2',
        question: 'Pick multiple or other',
        mode: 'multiple',
        options: [{ label: 'X' }, { label: 'Y' }],
      },
      {
        header: 'Q3',
        question: 'Explain details',
        mode: 'text',
        options: [],
      },
    ],
  };
}

test('batch draft persists active step, all answered steps, partial text, and images across reloads', () => {
  localStorageMock.clear();
  sessionStorageMock.clear();

  const req = makeBatchReq(101);
  const img1 = [{ media_type: 'image/png', data: 'ZmFrZS1wbmctMQ==' }];
  const img2 = [{ media_type: 'image/jpeg', data: 'ZmFrZS1qcGVnLTI=' }];

  const step0 = answerStateToStepDraft({
    ...emptyAnswerState(),
    singleSelected: 'Alpha',
    images: img1,
  });
  const step1Partial = answerStateToStepDraft({
    ...emptyAnswerState(),
    multiSelected: new Set(['Y']),
    otherChecked: true,
    freeText: 'custom partial note',
    images: img2,
  });
  const step2Skipped = { ...emptyStepDraft(), declined: true };

  saveUserInputDraft('sess-alpha', req, 1, [step0, step1Partial, step2Skipped]);

  const loaded = loadUserInputDraft('sess-alpha', req);
  assert.ok(loaded);
  assert.equal(loaded.step, 1);
  assert.equal(loaded.steps.length, 3);
  assert.equal(loaded.steps[0]?.singleSelected, 'Alpha');
  assert.deepEqual(loaded.steps[0]?.images, img1);
  assert.deepEqual(loaded.steps[1]?.multiSelected, ['Y']);
  assert.equal(loaded.steps[1]?.otherChecked, true);
  assert.equal(loaded.steps[1]?.freeText, 'custom partial note');
  assert.deepEqual(loaded.steps[1]?.images, img2);
  assert.equal(loaded.steps[2]?.declined, true);

  // Hydrate step 1 back into AnswerState cleanly
  const hydrated1 = stepDraftToAnswerState(loaded.steps[1]);
  assert.equal(hydrated1.multiSelected.has('Y'), true);
  assert.equal(hydrated1.otherChecked, true);
  assert.equal(hydrated1.freeText, 'custom partial note');
  assert.deepEqual(hydrated1.images, img2);

  // Build wire payload preserves step 0 answer, step 1 multi+other+images, and declined step 2
  const qs = req.questions!;
  assert.deepEqual(stepDraftToWireResponse(qs[0]!, loaded.steps[0]), {
    declined: false,
    selected: ['Alpha'],
    text: null,
    images: img1,
  });
  assert.deepEqual(stepDraftToWireResponse(qs[1]!, loaded.steps[1]), {
    declined: false,
    selected: ['Y', 'custom partial note'],
    text: null,
    images: img2,
  });
  assert.deepEqual(stepDraftToWireResponse(qs[2]!, loaded.steps[2]), {
    declined: true,
    selected: [],
    text: null,
  });

  // Clearing removes persisted state
  clearUserInputDraft('sess-alpha', req);
  assert.equal(loadUserInputDraft('sess-alpha', req), null);
});

test('draft isolates across request_id and falls back to text-only storage when localStorage quota is full', () => {
  localStorageMock.clear();
  sessionStorageMock.clear();

  const req = makeBatchReq(202);
  const bigImg = [{ media_type: 'image/png', data: 'x'.repeat(2048) }];
  const s0 = answerStateToStepDraft({
    ...emptyAnswerState(),
    singleSelected: OTHER_OPTION_SENTINEL,
    freeText: 'remember this text',
    images: bigImg,
  });

  const origSet = localStorageMock.setItem;
  localStorageMock.setItem = (_k: string, v: string) => {
    if (v.includes('image/png')) {
      throw new Error('QuotaExceededError');
    }
    return origSet(_k, v);
  };

  try {
    saveUserInputDraft('sess-quota', req, 0, [s0, emptyStepDraft(), emptyStepDraft()]);
    // In-memory still retains full image while Center <-> Dock switches happen
    const loadedMem = loadUserInputDraft('sess-quota', req);
    assert.deepEqual(loadedMem?.steps[0]?.images, bigImg);
    assert.equal(loadedMem?.steps[0]?.freeText, 'remember this text');
    // Underlying localStorage safely kept compact text/options copy without failing
    const rawWeb = localStorageMock.getItem('jeikcode:user_input_draft:sess-quota');
    assert.ok(rawWeb);
    assert.equal(JSON.parse(rawWeb).steps[0].freeText, 'remember this text');
    assert.equal(JSON.parse(rawWeb).steps[0].images, undefined);
  } finally {
    localStorageMock.setItem = origSet;
    clearUserInputDraft('sess-quota', req);
  }

  // Different request_id does not collide with saved draft
  saveUserInputDraft('sess-quota', req, 0, [s0, emptyStepDraft(), emptyStepDraft()]);
  assert.equal(loadUserInputDraft('sess-quota', makeBatchReq(999)), null);
  clearUserInputDraft('sess-quota', req);
});

test('resolveMaxStepImageBytes accounts for images already attached in other steps', () => {
  const s0 = { ...emptyStepDraft(), images: [{ media_type: 'image/png', data: 'a'.repeat(1024) }] };
  const s1 = emptyStepDraft();
  const limitForS1 = resolveMaxStepImageBytes([s0, s1], 1);
  assert.ok(limitForS1 > 0);
  const massiveS0 = {
    ...emptyStepDraft(),
    images: [{ media_type: 'image/png', data: 'a'.repeat(24 * 1024 * 1024) }],
  };
  assert.equal(resolveMaxStepImageBytes([massiveS0, s1], 1), 0);
});

test('numeric option keys 1..9 handle single/multiple/other while never hijacking text inputs', () => {
  assert.equal(resolveUserInputOptionIndex({ key: '1' }, 3, true, false), 0);
  assert.equal(resolveUserInputOptionIndex({ key: '3' }, 3, true, false), 2);
  assert.equal(resolveUserInputOptionIndex({ key: '4' }, 3, true, false), 'other');
  assert.equal(resolveUserInputOptionIndex({ key: '5' }, 3, true, false), null);
  assert.equal(resolveUserInputOptionIndex({ key: '4' }, 3, false, false), null);
  assert.equal(resolveUserInputOptionIndex({ key: '1', ctrlKey: true }, 3, true, false), null);
  assert.equal(resolveUserInputOptionIndex({ key: '1', isComposing: true }, 3, true, false), null);
  assert.equal(resolveUserInputOptionIndex({ key: '1' }, 3, true, true), null);

  assert.equal(isTextEditingTarget({ tagName: 'INPUT', type: 'text' }), true);
  assert.equal(isTextEditingTarget({ tagName: 'TEXTAREA' }), true);
  assert.equal(isTextEditingTarget({ tagName: 'INPUT', type: 'radio' }), false);
  assert.equal(isTextEditingTarget({ tagName: 'INPUT', type: 'checkbox' }), false);
});

test('action shortcuts map Enter (next), Ctrl+Enter (submit on last/single), Esc (skip), and Ctrl+- / Ctrl+Quote (prev)', () => {
  // 非最后一题：Enter 进入下一题，但在 Other 文本框内保留换行且忽略 IME 229 组字确认
  assert.equal(
    resolveUserInputActionShortcut({ key: 'Enter' }, { canGoBack: false, isLastStep: false }),
    'next',
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: 'Enter' }, { canGoBack: false, isLastStep: false, inTextInput: true }),
    null,
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: 'Enter', keyCode: 229 }, { canGoBack: false, isLastStep: false }),
    null,
  );
  assert.equal(
    resolveUserInputOptionIndex({ key: '1', keyCode: 229 }, 3, true, false),
    null,
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: 'Enter', shiftKey: true }, { canGoBack: false, isLastStep: false }),
    null,
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: 'Enter', ctrlKey: true }, { canGoBack: false, isLastStep: false }),
    null,
  );

  // 最后一题或单题：Ctrl+Enter / Cmd+Enter 提交，普通 Enter 不误提交
  assert.equal(
    resolveUserInputActionShortcut({ key: 'Enter', ctrlKey: true }, { canGoBack: false, isLastStep: true }),
    'submit',
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: 'Enter', metaKey: true }, { canGoBack: true, isLastStep: true }),
    'submit',
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: 'Enter' }, { canGoBack: true, isLastStep: true }),
    null,
  );

  // Esc 始终跳过当前题目
  assert.equal(
    resolveUserInputActionShortcut({ key: 'Escape' }, { canGoBack: false, isLastStep: true }),
    'skip',
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: 'Escape' }, { canGoBack: true, isLastStep: false }),
    'skip',
  );

  // 上一题兼容主键盘 Ctrl+-、小键盘 Ctrl+Subtract 与 Ctrl+'（首题/单题仍拦截防缩放）
  assert.equal(
    resolveUserInputActionShortcut({ key: '-', code: 'Minus', ctrlKey: true }, { canGoBack: false, isLastStep: false }),
    'prev_blocked',
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: '-', code: 'Minus', ctrlKey: true }, { canGoBack: true, isLastStep: false }),
    'prev',
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: '-', code: 'NumpadSubtract', ctrlKey: true }, { canGoBack: true, isLastStep: true }),
    'prev',
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: 'Subtract', code: 'NumpadSubtract', ctrlKey: true }, { canGoBack: true, isLastStep: false }),
    'prev',
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: "'", code: 'Quote', ctrlKey: true }, { canGoBack: true, isLastStep: false }),
    'prev',
  );
  assert.equal(
    resolveUserInputActionShortcut({ key: '’', code: 'Quote', ctrlKey: true }, { canGoBack: true, isLastStep: true }),
    'prev',
  );
});

test('single-select option toggle selects on first pick and clears on repeated pick', () => {
  assert.equal(toggleSingleOptionSelection(null, 'Alpha'), 'Alpha');
  assert.equal(toggleSingleOptionSelection('Alpha', 'Alpha'), null);
  assert.equal(toggleSingleOptionSelection('Alpha', 'Beta'), 'Beta');
  assert.equal(toggleSingleOptionSelection('Alpha', OTHER_OPTION_SENTINEL), OTHER_OPTION_SENTINEL);
  assert.equal(toggleSingleOptionSelection(OTHER_OPTION_SENTINEL, OTHER_OPTION_SENTINEL), null);
});
