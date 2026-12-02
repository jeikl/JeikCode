import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { fileUriToPath } from './markdownFileUri.ts';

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
