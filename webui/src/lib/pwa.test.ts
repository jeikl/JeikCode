import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';

function readPngSize(buf: Buffer): { width: number; height: number } {
  assert.equal(buf.subarray(0, 8).toString('hex'), '89504e470d0a1a0a', 'expected valid PNG header');
  return {
    width: buf.readUInt32BE(16),
    height: buf.readUInt32BE(20),
  };
}

test('manifest.webmanifest exposes valid standalone PWA metadata without embedding tokens', () => {
  const pubDir = join(process.cwd(), 'public');
  const raw = readFileSync(join(pubDir, 'manifest.webmanifest'), 'utf8');
  const manifest = JSON.parse(raw);

  assert.equal(manifest.name, 'JeikCode');
  assert.equal(manifest.short_name, 'JeikCode');
  assert.equal(manifest.display, 'standalone');
  assert.ok(!String(manifest.start_url).includes('token'), 'start_url must not carry a raw token');
  assert.ok(Array.isArray(manifest.icons) && manifest.icons.length >= 4);

  const purposes = new Set(manifest.icons.map((i: any) => `${i.sizes}:${i.purpose}`));
  for (const required of ['192x192:any', '512x512:any', '192x192:maskable', '512x512:maskable']) {
    assert.ok(purposes.has(required), `missing required icon ${required}`);
  }

  for (const icon of manifest.icons) {
    const filePath = join(pubDir, String(icon.src).replace(/^\.\//, ''));
    const { width, height } = readPngSize(readFileSync(filePath));
    assert.equal(`${width}x${height}`, icon.sizes, `${icon.src} dimensions must match manifest sizes`);
  }

  const touchIcon = readPngSize(readFileSync(join(pubDir, 'apple-touch-icon.png')));
  assert.deepEqual(touchIcon, { width: 180, height: 180 });
});

test('index.html, sw.js, and main.tsx wire up safe PWA installation without caching API or auth', () => {
  const html = readFileSync(join(process.cwd(), 'index.html'), 'utf8');
  assert.match(html, /rel=["']manifest["']\s+href=["']\.\/manifest\.webmanifest["']/);
  assert.match(html, /rel=["']apple-touch-icon["'][^>]*href=["']\.\/apple-touch-icon\.png["']/);
  assert.match(html, /name=["']apple-mobile-web-app-capable["']\s+content=["']yes["']/);
  assert.match(html, /name=["']mobile-web-app-capable["']\s+content=["']yes["']/);
  assert.match(html, /name=["']theme-color["']/);
  assert.equal(
    (html.match(/<meta\s+name=["']theme-color["']/g) || []).length,
    1,
    'keep a single theme-color meta tag so manual theme overrides always win',
  );
  assert.ok(
    html.indexOf('name="theme-color"') < html.indexOf("querySelector('meta[name=\"theme-color\"]')"),
    'theme-color meta tag must exist before the inline head sync script runs',
  );

  const css = readFileSync(join(process.cwd(), 'src/styles/app.css'), 'utf8');
  assert.match(css, /padding-top:\s*env\(safe-area-inset-top,\s*0px\);\s*padding-right:\s*env\(safe-area-inset-right,\s*0px\);\s*padding-left:\s*env\(safe-area-inset-left,\s*0px\);/);
  assert.match(css, /padding-top:\s*env\(safe-area-inset-top,\s*0px\);\s*padding-bottom:\s*env\(safe-area-inset-bottom,\s*0px\);\s*padding-left:\s*env\(safe-area-inset-left,\s*0px\);/);

  const settings = readFileSync(join(process.cwd(), 'src/settings.tsx'), 'utf8');
  assert.match(settings, /syncDocumentThemeColor\(eff\)/);

  const sw = readFileSync(join(process.cwd(), 'public/sw.js'), 'utf8');
  assert.match(sw, /addEventListener\(['"]fetch['"]/);
  assert.ok(!sw.includes('caches.open') && !sw.includes('respondWith('), 'sw.js must stay passthrough');

  const main = readFileSync(join(process.cwd(), 'src/main.tsx'), 'utf8');
  assert.match(main, /import\.meta\.env\.PROD/);
  assert.match(main, /isSecureContext/);
  assert.match(main, /__TAURI__/);
  assert.match(main, /serviceWorker\.register\(['"]\.\/sw\.js['"]/);
});
