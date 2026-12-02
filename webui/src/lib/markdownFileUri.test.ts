import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { fileUriToPath, preserveFileLinks } from './markdownFileUri.ts';

test('local file URIs decode Windows and POSIX paths', () => {
  assert.equal(fileUriToPath('file:///C:/My%20Files/%E4%B8%AD.txt'), 'C:/My Files/中.txt');
  assert.equal(fileUriToPath('file:///tmp/a%23b/'), '/tmp/a#b/');
  assert.equal(fileUriToPath('file://LOCALHOST/home/user'), '/home/user');
  assert.equal(fileUriToPath('file://localhost/C:/dir'), 'C:/dir');
});

test('reject remote, malformed and ambiguous URIs', () => {
  for (const uri of ['file://server/share', 'file://localhost.evil/a', 'file://user@localhost/a', 'file:///tmp/%zz', 'file:///tmp/%00', 'file:///tmp/a?x', 'javascript:alert(1)', 'file://C:/x']) {
    assert.equal(fileUriToPath(uri), null, uri);
  }
});

test('preserveFileLinks skips DOMParser when html has no file scheme', () => {
  const prev = (globalThis as any).DOMParser;
  let calls = 0;
  (globalThis as any).DOMParser = class {
    parseFromString() {
      calls += 1;
      throw new Error('should not parse');
    }
  };
  try {
    const html = '<p><a href="https://example.com">link</a></p>';
    assert.equal(preserveFileLinks(html), html);
    assert.equal(calls, 0);
  } finally {
    (globalThis as any).DOMParser = prev;
  }
});

test('preserveFileLinks strips target and rel on rewritten local file links', () => {
  const prev = (globalThis as any).DOMParser;
  const attrs = new Map<string, string>([
    ['href', 'file:///C:/code/app.ts'],
    ['target', '_blank'],
    ['rel', 'noopener noreferrer'],
  ]);
  const anchor = {
    getAttribute: (k: string) => attrs.get(k) ?? null,
    setAttribute: (k: string, v: string) => { attrs.set(k, v); },
    removeAttribute: (k: string) => { attrs.delete(k); },
  };
  (globalThis as any).DOMParser = class {
    parseFromString() {
      return {
        querySelectorAll: () => [anchor],
        body: { innerHTML: 'serialized' },
      };
    }
  };
  try {
    assert.equal(preserveFileLinks('<a href="file:///C:/code/app.ts">app</a>'), 'serialized');
    assert.equal(attrs.get('href'), '#');
    assert.equal(attrs.get('data-file-uri'), 'file:///C:/code/app.ts');
    assert.equal(attrs.has('target'), false);
    assert.equal(attrs.has('rel'), false);
  } finally {
    (globalThis as any).DOMParser = prev;
  }
});
