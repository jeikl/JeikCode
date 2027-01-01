import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { resolveEffectiveTheme, themeColorForEffectiveTheme } from './theme.ts';

test('resolveEffectiveTheme handles light, dark and system preferences accurately', () => {
  assert.equal(resolveEffectiveTheme('light'), 'light');
  assert.equal(resolveEffectiveTheme('dark'), 'dark');

  // Mock prefers-color-scheme: light
  const originalMatchMedia = (globalThis as any).window?.matchMedia;
  try {
    (globalThis as any).window = {
      matchMedia: (query: string) => ({
        matches: query.includes('prefers-color-scheme: dark') ? false : true,
        addEventListener: () => {},
        removeEventListener: () => {},
      }),
    };
    assert.equal(resolveEffectiveTheme('system'), 'light');

    // Mock prefers-color-scheme: dark
    (globalThis as any).window = {
      matchMedia: (query: string) => ({
        matches: query.includes('prefers-color-scheme: dark') ? true : false,
        addEventListener: () => {},
        removeEventListener: () => {},
      }),
    };
    assert.equal(resolveEffectiveTheme('system'), 'dark');
  } finally {
    if (originalMatchMedia) {
      (globalThis as any).window.matchMedia = originalMatchMedia;
    }
  }
});

test('app.css contains full light-theme adaptations for DiffViewer, tabs, preview eye and markdown badges', () => {
  const root = join(process.cwd(), 'src/styles/app.css');
  const css = readFileSync(root, 'utf8');

  // DiffViewer & Editor tabs
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.vscode-diff-view-stage/);
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.diff-viewer-root/);
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.diff-viewer-toolbar/);
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.diff-row-add/);
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.diff-row-del/);
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.diff-row-hunk/);
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.vscode-editor-tabs-bar/);

  // Markdown inline code & path badges
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.markdown-root\s+:not\(pre\)\s*>\s*code/);
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.markdown-root\s+:not\(pre\)\s*>\s*code\.file-path-badge/);

  // Right preview panel & eye icon
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.preview-panel-root/);
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.right-panel-tab-btn\.is-drag-over-eye/);

  // Native select & mini model dropdown options
  assert.match(css, /select\s*option\s*\{\s*background-color:/);
  assert.match(css, /\.inline-bubble-mini-model-select\s+option/);
  assert.match(css, /:root\[data-theme=['"]light['"]\]\s+\.inline-bubble-mini-model-select\s+option/);
});

test('themeColorForEffectiveTheme matches light and dark app primary backgrounds', () => {
  assert.equal(themeColorForEffectiveTheme('light'), '#ebedf0');
  assert.equal(themeColorForEffectiveTheme('dark'), '#1b1c1e');
});

test('index.html initializes data-theme with prefers-color-scheme fallback for system preference', () => {
  const root = join(process.cwd(), 'index.html');
  const html = readFileSync(root, 'utf8');
  assert.match(html, /data-theme/);
  assert.match(html, /prefers-color-scheme:\s*dark/);
  assert.match(html, /data-theme-preference/);
});

test('vi catalog preserves untranslated reasoning effort level names (Low, Medium, High, etc.)', () => {
  const viPath = join(process.cwd(), 'src/vi.ts');
  const viContent = readFileSync(viPath, 'utf8');
  assert.match(viContent, /'effort\.low':\s*'Low'/);
  assert.match(viContent, /'effort\.medium':\s*'Medium'/);
  assert.match(viContent, /'effort\.high':\s*'High'/);
  assert.match(viContent, /'effort\.xhigh':\s*'XHigh'/);
  assert.match(viContent, /'effort\.max':\s*'Max'/);
  assert.match(viContent, /'effort\.label':\s*'Mức suy luận'/);
});

test('light theme semantic tokens meet WCAG AA contrast on light app surfaces', () => {
  const themePath = join(process.cwd(), 'src/styles/theme.css');
  const themeCss = readFileSync(themePath, 'utf8');
  const lightBlockMatch = themeCss.match(/:root\[data-theme=['"]light['"]\]\s*\{([\s\S]*?)\}/);
  assert.ok(lightBlockMatch, 'expected :root[data-theme="light"] block in theme.css');
  const lightBlock = lightBlockMatch[1];

  const readToken = (name: string) => {
    const m = lightBlock.match(new RegExp(`${name}\\s*:\\s*(#[0-9a-fA-F]{6})`));
    assert.ok(m, `expected hex token ${name} in light theme`);
    return m[1];
  };
  const lum = (hex: string) => {
    const rgb = [hex.slice(1, 3), hex.slice(3, 5), hex.slice(5, 7)].map((v) => {
      const s = parseInt(v, 16) / 255;
      return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
  };
  const contrast = (fg: string, bg: string) => {
    const l1 = lum(fg);
    const l2 = lum(bg);
    return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
  };

  const surfaces = [
    '#ffffff',
    readToken('--app-card-background'),
    readToken('--app-primary-background'),
    readToken('--app-secondary-background'),
  ];
  const textTokens = [
    '--app-success-foreground',
    '--app-warning-accent',
    '--app-error-foreground',
    '--app-brand-text',
    '--app-link-color',
    '--app-diff-addition-foreground',
    '--app-diff-deletion-foreground',
    '--ansi-red',
    '--ansi-green',
    '--ansi-yellow',
    '--ansi-blue',
    '--ansi-magenta',
    '--ansi-cyan',
  ];
  for (const token of textTokens) {
    const fg = readToken(token);
    for (const bg of surfaces) {
      const ratio = contrast(fg, bg);
      assert.ok(ratio >= 4.5, `${token} (${fg}) on ${bg} contrast ${ratio.toFixed(2)} < 4.5`);
    }
  }

  const appCss = readFileSync(join(process.cwd(), 'src/styles/app.css'), 'utf8');
  assert.match(appCss, /:root\[data-theme=['"]light['"]\]\s+\.update-version-val\.latest/);
  assert.match(appCss, /:root\[data-theme=['"]light['"]\]\s+\.update-status-row\.has-update/);
  assert.match(appCss, /:root\[data-theme=['"]light['"]\]\s+\.update-channel-btn\.beta\.active/);
  assert.match(appCss, /:root\[data-theme=['"]light['"]\]\s+\.btn-danger-outline/);
  assert.match(appCss, /:root\[data-theme=['"]light['"]\]\s+\.git-channel-status-badge\.beta/);
  assert.match(appCss, /:root\[data-theme=['"]light['"]\]\s+\.schedule-ai-created-head/);
});
