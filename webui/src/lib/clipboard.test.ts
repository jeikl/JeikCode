import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  buildCopyHtml,
  collectClipboardFiles,
  copyTextToClipboard,
  dataUrlToFile,
  extractDataUrlImagesFromHtml,
  imageToDataUrl,
} from './clipboard.ts';

const PNG_1X1 =
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';

test('imageToDataUrl prefixes media type and base64', () => {
  assert.equal(
    imageToDataUrl({ media_type: 'image/png', data: PNG_1X1 }),
    `data:image/png;base64,${PNG_1X1}`,
  );
});

test('buildCopyHtml embeds data URL image and escapes text', () => {
  const html = buildCopyHtml(`data:image/png;base64,${PNG_1X1}`, '这是<a>\n第二行');
  assert.match(html, new RegExp(`src="data:image/png;base64,${PNG_1X1}"`));
  assert.match(html, /这是&lt;a&gt;<br>第二行/);
  assert.doesNotMatch(html, /<a>/);
});

test('dataUrlToFile round-trips a tiny png', () => {
  const file = dataUrlToFile(`data:image/png;base64,${PNG_1X1}`, 'shot');
  assert.ok(file);
  assert.equal(file.type, 'image/png');
  assert.equal(file.name, 'shot.png');
  assert.ok(file.size > 0);
});

test('extractDataUrlImagesFromHtml recovers img src data URLs', () => {
  const html = buildCopyHtml(`data:image/png;base64,${PNG_1X1}`, 'hello');
  const files = extractDataUrlImagesFromHtml(html);
  assert.equal(files.length, 1);
  assert.equal(files[0].type, 'image/png');
});

test('extractDataUrlImagesFromHtml ignores non-image and http srcs', () => {
  const html =
    '<img src="https://example.com/a.png"><img src="data:text/plain;base64,YQ==">';
  assert.deepEqual(extractDataUrlImagesFromHtml(html), []);
});

test('collectClipboardFiles prefers a single native file over the same html image', () => {
  const native = new File([new Uint8Array([1, 2, 3])], 'a.png', { type: 'image/png' });
  const dt = {
    items: [
      {
        kind: 'file',
        getAsFile: () => native,
      },
    ],
    getData: () => buildCopyHtml(`data:image/png;base64,${PNG_1X1}`, 'x'),
  } as unknown as DataTransfer;
  const files = collectClipboardFiles(dt);
  assert.equal(files.length, 1);
  assert.equal(files[0], native);
});

test('collectClipboardFiles keeps every html image when the binary slot has only the first', () => {
  const native = new File([new Uint8Array([1, 2, 3])], 'a.png', { type: 'image/png' });
  const second = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=';
  const html = buildCopyHtml(
    [`data:image/png;base64,${PNG_1X1}`, `data:image/png;base64,${second}`],
    '这是两张图',
  );
  const dt = {
    items: [{ kind: 'file', getAsFile: () => native }],
    getData: (type: string) => (type === 'text/html' ? html : ''),
  } as unknown as DataTransfer;
  const files = collectClipboardFiles(dt);
  assert.equal(files.length, 2);
  assert.equal(files[0].type, 'image/png');
  assert.equal(files[1].type, 'image/png');
  assert.notEqual(files[0], native);
});

test('collectClipboardFiles falls back to html data URLs', () => {
  const dt = {
    items: [],
    getData: (type: string) =>
      type === 'text/html' ? buildCopyHtml(`data:image/png;base64,${PNG_1X1}`, '这是') : '',
  } as unknown as DataTransfer;
  const files = collectClipboardFiles(dt);
  assert.equal(files.length, 1);
  assert.equal(files[0].type, 'image/png');
});

test('copyTextToClipboard uses synchronous execCommand fallback on insecure HTTP context', async () => {
  const prevWindow = (globalThis as any).window;
  const prevDoc = (globalThis as any).document;
  const prevNavDesc = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  let execCount = 0;
  let navWriteCalled = false;
  let capturedValue = '';

  try {
    (globalThis as any).window = { isSecureContext: false };
    Object.defineProperty(globalThis, 'navigator', {
      configurable: true,
      value: {
        clipboard: {
          writeText: async () => {
            navWriteCalled = true;
          },
        },
      },
    });
    const bodyChildren: any[] = [];
    (globalThis as any).document = {
      activeElement: null,
      body: {
        appendChild: (node: any) => {
          bodyChildren.push(node);
          capturedValue = node.value ?? '';
        },
        removeChild: () => {},
      },
      createElement: () => ({
        value: '',
        style: {},
        setAttribute: () => {},
        focus: () => {},
        select: () => {},
        setSelectionRange: () => {},
      }),
      execCommand: (cmd: string) => {
        if (cmd === 'copy') execCount += 1;
        return cmd === 'copy';
      },
    };

    const ok = await copyTextToClipboard('src/components/FileExplorer.tsx');
    assert.equal(ok, true);
    assert.equal(navWriteCalled, false);
    assert.equal(execCount, 1);
    assert.equal(capturedValue, 'src/components/FileExplorer.tsx');
  } finally {
    (globalThis as any).window = prevWindow;
    (globalThis as any).document = prevDoc;
    if (prevNavDesc) Object.defineProperty(globalThis, 'navigator', prevNavDesc);
  }
});
