import { test } from 'node:test';
import assert from 'node:assert';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const root = process.cwd();

test('structured input modal ignores backdrop clicks and offers an explicit close action', () => {
  const card = readFileSync(join(root, 'src/components/UserInputCard.tsx'), 'utf8');

  assert.match(card, /class="modal-overlay"[\s\S]*?onPointerDown=\{\(event\) => \{[\s\S]*?event\.stopPropagation\(\);/);
  assert.match(card, /onClick=\{\(event\) => event\.stopPropagation\(\)\}/);
  assert.match(card, /aria-label=\{t\('userInput\.close'\)\}/);
  assert.match(card, /onClose=\{\(\) => void skip\(\)\}/);
  assert.match(card, /onClose=\{\(\) => void skipAll\(\)\}/);
});

test('structured input modal closes only after the daemon accepts the response', () => {
  const card = readFileSync(join(root, 'src/components/UserInputCard.tsx'), 'utf8');
  const acceptedGuards = card.match(/if \(!result\.accepted\) throw new Error/g) ?? [];

  // Single submit/skip and batch submit/skip must all retain the modal on rejection.
  assert.equal(acceptedGuards.length, 4);
  assert.doesNotMatch(card, /await submitAnswer\([^;]+\);\s*onDone\(\);/s);
});

test('batch input modal separates skipping the current question from skipping all', () => {
  const card = readFileSync(join(root, 'src/components/UserInputCard.tsx'), 'utf8');
  assert.match(card, /t\('userInput\.skipQuestion'\)/);
  assert.match(card, /t\('userInput\.skipAll'\)/);
  assert.match(card, /function skipCurrent\(/);
});

test('user input modal persists multi-step drafts and displays option number + action shortcut badges', () => {
  const card = readFileSync(join(root, 'src/components/UserInputCard.tsx'), 'utf8');
  const dock = readFileSync(join(root, 'src/components/NotificationDock.tsx'), 'utf8');

  assert.match(card, /loadUserInputDraft/);
  assert.match(card, /saveUserInputDraft/);
  assert.match(card, /clearUserInputDraft/);
  assert.match(card, /class="user-input-opt-key/);
  assert.match(card, /isLastStep/);
  assert.match(card, /Ctrl \+ Enter/);
  assert.match(card, /'Enter'/);
  assert.match(card, /Esc/);
  assert.match(card, /Ctrl \+ - \/ '/);
  assert.match(card, /Ctrl\+V/);
  assert.match(card, /toggleSingleOptionSelection/);
  assert.match(card, /action === 'prev_blocked'/);
  assert.match(dock, /<UserInputCard[\s\S]*?key=\{entry\.card\.key\}[\s\S]*?sessionId=\{entry\.card\.sessionId\}/);
});

test('expired user-input cards retire cleanly without stranding on send-now or stop', () => {
  const card = readFileSync(join(root, 'src/components/UserInputCard.tsx'), 'utf8');
  const dock = readFileSync(join(root, 'src/components/NotificationDock.tsx'), 'utf8');
  const chat = readFileSync(join(root, 'src/components/Chat.tsx'), 'utf8');

  // Card retires via onDone() + clearUserInputDraft() when server marks request expired.
  assert.match(card, /if \(result\.expired\) throw new UserInputRetiredError\(\)/);
  assert.match(card, /err instanceof UserInputRetiredError/);
  assert.match(card, /clearUserInputDraft\(opts\.sessionId, opts\.req\)/);

  // NotificationDock propagates UserInputRetiredError instead of masking it with /live,
  // and reconciles foreground liveUserInput against GET /chat/pending.
  assert.match(dock, /if \(err instanceof UserInputRetiredError\) throw err/);
  assert.match(dock, /stillPendingUserInput\(targetPrompt\.userInput, currentLiveUserInput\.request_id\)/);

  // Send-now clears userInputReq right after stopRunningTurn (keeping continuous turn timer intact).
  assert.match(
    chat,
    /await stopRunningTurn\(currentSid, requestIdRef\.current\);[\s\S]*?finalizePendingToolsOnCanvas\(\);[\s\S]*?setUserInputReq\(null\);/,
  );
  // Manual stop also clears userInputReq alongside onPermissionResolved.
  assert.match(chat, /onPermissionResolved\?\.\(null\);\s*setUserInputReq\(null\);/);
});

test('both center-stage and dock interactive cards render the session pill badge', () => {
  const dock = readFileSync(join(root, 'src/components/NotificationDock.tsx'), 'utf8');
  const userCard = readFileSync(join(root, 'src/components/UserInputCard.tsx'), 'utf8');
  const permCard = readFileSync(join(root, 'src/components/PermissionCard.tsx'), 'utf8');

  assert.match(dock, /sessionBadge=\{isCenter \? sessionPill : undefined\}/);
  assert.match(dock, /headerEl\.closest\('\.center-stage-stack'\)/);
  assert.match(userCard, /class="center-stage-stack"[\s\S]*?\{sessionBadge\}[\s\S]*?\{card\}/);
  assert.match(permCard, /class="center-stage-stack"[\s\S]*?\{sessionBadge\}[\s\S]*?\{card\}/);
});
