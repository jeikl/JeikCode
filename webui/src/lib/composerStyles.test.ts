import { test } from 'node:test';
import assert from 'node:assert';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const root = process.cwd();

test('landing composer starts at single-line text row and keeps shared auto-growth behavior', () => {
  const chat = readFileSync(join(root, 'src/components/Chat.tsx'), 'utf8');
  const css = readFileSync(join(root, 'src/styles/app.css'), 'utf8');

  assert.match(chat, /class="message-input[^"]*"(?:\s+[a-z-]+=(?:"[^"]*"|\{[^}]*\}))*\s+rows=\{1\}/);
  assert.match(css, /\.message-input\s*\{[^}]*min-height:\s*2\.3em;/s);
  assert.doesNotMatch(css, /\.landing-inner \.message-input\s*\{[^}]*min-height:/s);
  // 高度测量必须走视口冻结的 helper：裸的 height:auto → scrollHeight 会瞬时
  // 扩大消息视口、夹走 scrollTop，并让跟随逻辑丢失底部。
  assert.match(chat, /resizeComposer\(ta\);/);
  assert.doesNotMatch(chat, /ta\.style\.height = Math\.min\(ta\.scrollHeight, 160\) \+ 'px';/);
});

test('release notes scroll inside the dialog and the inline editor scrolls inside itself', () => {
  const css = readFileSync(join(root, 'src/styles/app.css'), 'utf8');

  // 公告在弹窗内部滚动：有明确的视口上限，正文区域负责滚动。
  assert.match(css, /\.release-notes-card\s*\{[^}]*max-height:\s*min\(78vh, 760px\);/s);
  assert.match(css, /\.release-notes-body\s*\{[^}]*overflow:\s*auto;/s);
  assert.match(css, /\.release-notes-body\s*\{[^}]*overscroll-behavior:\s*contain;/s);
  // 回溯框内部滚动不得串联到主画板，且高度在输入过程中保持恒定。
  assert.match(css, /\.inline-bubble-textarea\s*\{[^}]*overscroll-behavior:\s*contain;/s);
  assert.match(css, /\.inline-bubble-textarea\s*\{[^}]*height:\s*clamp\(120px, 30vh, 300px\);/s);
  assert.match(css, /\.inline-bubble-textarea\s*\{[^}]*min-height:\s*clamp\(120px, 30vh, 300px\);/s);
});

test('landing review shortcut uses the supported review command', () => {
  const chat = readFileSync(join(root, 'src/components/Chat.tsx'), 'utf8');
  const i18n = readFileSync(join(root, 'src/i18n.ts'), 'utf8');

  assert.match(chat, /insert: '\/review '/);
  assert.doesNotMatch(chat, /insert: '\/code-review '/);
  assert.match(i18n, /'chat\.chipReview': '\/review /);
  assert.doesNotMatch(i18n, /'chat\.chipReview': '\/code-review /);
});

test('mobile composer integrates media upload and action controls into a single streamlined row', () => {
  const chat = readFileSync(join(root, 'src/components/Chat.tsx'), 'utf8');
  const css = readFileSync(join(root, 'src/styles/app.css'), 'utf8');

  assert.match(chat, /class="[^"]*input-footer-primary[^"]*"/);
  assert.match(chat, /class="[^"]*input-footer-actions[^"]*"/);
  assert.match(chat, /class="input-turn-controls"/);
  assert.match(css, /@media \(max-width: 768px\)[\s\S]*?\.input-footer\s*\{[^}]*flex-direction:\s*row\s*!important;/);
  assert.match(css, /padding:\s*6px 8px max\(8px, env\(safe-area-inset-bottom\)\);/);
});

test('mobile keyboard keeps the composer against the IME without a dead gap', () => {
  const html = readFileSync(join(root, 'index.html'), 'utf8');
  const css = readFileSync(join(root, 'src/styles/app.css'), 'utf8');

  // Android Chromium：让浏览器把布局视口直接缩到键盘上方，避免
  // visualViewport 与底部地址栏各扣一次键盘高度。
  assert.match(html, /interactive-widget=resizes-content/);
  // 可视区被浏览器平移时用相对定位补偿，输入台始终贴住键盘。
  assert.match(css, /#app\s*\{[^}]*position:\s*relative;[^}]*top:\s*calc\(var\(--app-vv-top, 0px\)/s);
  assert.match(css, /html\s*\{[^}]*var\(--app-vvh, 100vh\) \+ var\(--app-vv-top, 0px\)/s);
  // 键盘弹起时底部安全区必须归零，防止导航条高度把输入台再抬高一条。
  assert.match(css, /html\[data-keyboard-open\] \.input-container,[\s\S]*?\.chat-landing\s*\{[^}]*padding-bottom:\s*8px;/);
  // 落地页键盘弹起时输入台沉底、建议胶囊隐藏。
  assert.match(css, /html\[data-keyboard-open\] \.landing-input\s*\{[^}]*margin-top:\s*auto;/s);
  assert.match(css, /html\[data-keyboard-open\] \.landing-chips\s*\{[^}]*display:\s*none;/s);
});

test('mobile send collapses the soft keyboard once instead of bouncing focus back', () => {
  const chat = readFileSync(join(root, 'src/components/Chat.tsx'), 'utf8');

  assert.match(chat, /function focusComposerSoon\(\)\s*\{\s*if \(isMobileComposer\(\)\) return;/);
  assert.match(
    chat,
    /function settleComposerFocusAfterSend\(keepFocusOnDesktop:\s*boolean\)\s*\{[\s\S]*?if \(isMobileComposer\(\)\)\s*\{[\s\S]*?setComposerFocused\(false\);[\s\S]*?ta\.blur\(\);/,
  );
});

test('mobile composer collapses to a compact single-row pill when idle without rebuilding DOM', () => {
  const chat = readFileSync(join(root, 'src/components/Chat.tsx'), 'utf8');
  const css = readFileSync(join(root, 'src/styles/app.css'), 'utf8');

  assert.match(chat, /subscribeSoftKeyboardOpen\(/);
  assert.match(
    chat,
    /const isMobileComposerCompact = shouldMobileComposerBeCompact\(\{[\s\S]*?usesSoftKeyboard:\s*isTouchSoftKeyboardDevice\(\),[\s\S]*?softKeyboardOpen,[\s\S]*?composerFocused,[\s\S]*?draftExceedsSingleLine,[\s\S]*?hasAttachments:\s*pendingAttach\.length > 0,[\s\S]*?uploading,[\s\S]*?dragOver,[\s\S]*?hasAttachError:\s*Boolean\(attachError\),[\s\S]*?hasInlineMenuOpen:\s*slashOpen \|\| atOpen \|\| hashOpen \|\| modeMenuOpen,[\s\S]*?\}\);/,
  );
  assert.match(chat, /onOpenChange=\{setModeMenuOpen\}/);
  assert.match(chat, /isMobileComposerCompact \? ' is-mobile-compact' : ''/);
  assert.match(chat, /target\.closest\('\.btn-native-upload, \.btn-stop, \.btn-send, \.composer-compact-tokens'\)/);
  assert.match(chat, /class=\{'composer-tokens-anchor' \+ \(hasData \? '' : ' is-empty'\)\}/);
  assert.match(css, /@media \(max-width: 768px\)[\s\S]*?\.input-box\.is-mobile-compact\s*\{[^}]*flex-direction:\s*row;[^}]*border-radius:\s*9999px;/s);
  assert.match(css, /\.input-box\.is-mobile-compact \.composer-meta-group\s*\{[^}]*display:\s*contents\s*!important;/s);
  assert.match(css, /\.input-box\.is-mobile-compact \.composer-tokens-anchor\.is-empty\s*\{[^}]*display:\s*none\s*!important;/s);
  assert.match(css, /\.input-box\.is-mobile-compact \.composer-compact-tokens \.token-pill\.token-total\s*\{[^}]*display:\s*none\s*!important;/s);
  assert.match(css, /\.input-box\.is-mobile-compact \.input-footer-primary \.composer-model-controls,\s*\.input-box\.is-mobile-compact \.input-footer-actions > \.mode-selector\s*\{[^}]*display:\s*none\s*!important;/s);
});
