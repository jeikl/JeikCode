import test from 'node:test';
import assert from 'node:assert/strict';
import { isInternalHistoryUserMessage, sessionMessagesToMarkdownLines, stripInjectedRemindersForDisplay, stripSteerEnvelopeForDisplay } from './historyMessages.ts';
import type { SessionMessage } from '../api.ts';

test('stripInjectedRemindersForDisplay keeps only the user question', () => {
  const raw = '帮我看下端口\n\n<strong-reminder>\n还有，请使用 code_explore\n</strong-reminder>\n\n<system-reminder>\nCurrent date: 2026-09-01 (Tue)\n</system-reminder>';
  assert.equal(stripInjectedRemindersForDisplay(raw), '帮我看下端口');
  assert.equal(stripInjectedRemindersForDisplay('plain'), 'plain');
});

test('stripSteerEnvelopeForDisplay keeps the user instruction and drops the note', () => {
  const raw = '改用 sqlite\n\n[jeikcode-steer]\nOn your next step, adjust direction.';
  assert.equal(stripSteerEnvelopeForDisplay(raw), '改用 sqlite');
  assert.equal(stripSteerEnvelopeForDisplay('plain'), 'plain');
  const xmlRaw = '<user-query>\nuse sqlite instead of json\n</user-query>\n\n[jeikcode-steer]\nYou are currently in the middle of executing a task...';
  assert.equal(stripSteerEnvelopeForDisplay(xmlRaw), 'use sqlite instead of json');
  const unclosed = '<user-query> 跨平台都只需要声音通知就可以\n\n[jeikcode-steer]\nnotes';
  assert.equal(stripSteerEnvelopeForDisplay(unclosed), '跨平台都只需要声音通知就可以');
  const imageOnlyRaw = '<user-query>\n(The user attached image(s))\n</user-query>\n\n[jeikcode-steer]\n...';
  assert.equal(stripSteerEnvelopeForDisplay(imageOnlyRaw), '');
});

test('isInternalHistoryUserMessage hides synthetic and legacy internal users', () => {
  assert.equal(isInternalHistoryUserMessage('real prompt'), false);
  assert.equal(isInternalHistoryUserMessage('real prompt', true), true);
  assert.equal(
    isInternalHistoryUserMessage('You made code edits but have not verified them. Run cargo check.'),
    true,
  );
  assert.equal(
    isInternalHistoryUserMessage('Output limit hit when running pytest; how do I debug it?'),
    false,
  );
});

test('sessionMessagesToMarkdownLines skips internal user messages', () => {
  const messages: SessionMessage[] = [
    { role: 'user', content: 'real prompt' },
    { role: 'user', content: 'You made code edits but have not verified them.', synthetic: true },
    { role: 'user', content: '[Auto-read from error: src/main.rs]\nfn main() {}' },
    { role: 'assistant', content: 'reply' },
  ];

  const markdown = sessionMessagesToMarkdownLines(messages, 'Session').join('\n');

  assert.match(markdown, /## User\n\nreal prompt/);
  assert.match(markdown, /## Assistant\n\nreply/);
  assert.doesNotMatch(markdown, /not verified/);
  assert.doesNotMatch(markdown, /Auto-read/);
});

test('sessionMessagesToMarkdownLines skips verify cadence assistant messages', () => {
  const messages: SessionMessage[] = [
    { role: 'user', content: 'create f.txt' },
    { role: 'assistant', content: 'No verification is needed.', internal_origin: 'verify_cadence' },
    { role: 'assistant', content: 'I am JeikCode.' },
  ];

  const markdown = sessionMessagesToMarkdownLines(messages, 'Session').join('\n');

  assert.doesNotMatch(markdown, /No verification is needed/);
  assert.match(markdown, /I am JeikCode/);
});

test('sessionMessagesToMarkdownLines skips camel case verify cadence assistant messages', () => {
  const messages: SessionMessage[] = [
    { role: 'assistant', content: 'No verification is needed.', internalOrigin: 'verify_cadence' },
    { role: 'assistant', content: 'I am JeikCode.' },
  ];

  const markdown = sessionMessagesToMarkdownLines(messages, 'Session').join('\n');

  assert.doesNotMatch(markdown, /No verification is needed/);
  assert.match(markdown, /I am JeikCode/);
});

test('sessionMessagesToMarkdownLines keeps verify cadence assistants with tool calls', () => {
  const messages: SessionMessage[] = [
    {
      role: 'assistant',
      content: 'Running verification',
      internal_origin: 'verify_cadence',
      tool_calls: [{ id: 'b1', name: 'bash', arguments: '{"command":"true"}' }],
    },
  ];

  const markdown = sessionMessagesToMarkdownLines(messages, 'Session').join('\n');

  assert.match(markdown, /Running verification/);
  assert.match(markdown, /### Tool: bash/);
});

test('sessionMessagesToMarkdownLines prefers display_text and honors internal flag', () => {
  const messages: SessionMessage[] = [
    {
      role: 'user',
      content: '<user-wrap><user-query>wrapped payload</user-query></user-wrap>\n<system-reminder>date</system-reminder>',
      display_text: 'clean user text',
      internal: false,
    },
    {
      role: 'user',
      content: 'visible looking text',
      display_text: 'should stay hidden',
      internal: true,
    },
    { role: 'assistant', content: 'done' },
  ];

  const markdown = sessionMessagesToMarkdownLines(messages, 'Session').join('\n');

  assert.match(markdown, /## User\n\nclean user text/);
  assert.doesNotMatch(markdown, /wrapped payload/);
  assert.doesNotMatch(markdown, /should stay hidden/);
  assert.doesNotMatch(markdown, /visible looking text/);
  assert.match(markdown, /## Assistant\n\ndone/);
});
