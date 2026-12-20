import assert from 'node:assert/strict';
import { test } from 'node:test';
import { tokenizeLogLine } from './logLinks.ts';

function links(line: string) {
  return tokenizeLogLine(line).filter((s): s is Extract<typeof s, { kind: 'link' }> => s.kind === 'link');
}

test('logLinks recognizes explicit http(s) URLs with or without path and trailing slash', () => {
  const cases = [
    ['http://localhost:5173/api', 'http://localhost:5173/api'],
    ['https://example.com:8443/', 'https://example.com:8443/'],
    ['http://127.0.0.1:8080', 'http://127.0.0.1:8080'],
    ['https://example.com:8443/v1/items?x=1#top', 'https://example.com:8443/v1/items?x=1#top'],
  ] as const;
  for (const [input, expected] of cases) {
    const found = links(input);
    assert.equal(found.length, 1, input);
    assert.equal(found[0].text, input);
    assert.equal(found[0].url, expected);
  }
});

test('logLinks recognizes bare host:port and defaults to http', () => {
  const cases = [
    ['localhost:5173', 'http://localhost:5173'],
    ['127.0.0.1:3000', 'http://127.0.0.1:3000'],
    ['example.com:8080/api', 'http://example.com:8080/api'],
    ['[::1]:8080', 'http://[::1]:8080'],
  ] as const;
  for (const [input, expected] of cases) {
    const found = links(input);
    assert.equal(found.length, 1, input);
    assert.equal(found[0].text, input);
    assert.equal(found[0].url, expected);
  }
});

test('logLinks trims trailing punctuation and keeps original text segments', () => {
  const line = 'Server ready at http://localhost:3000. Open localhost:5173/now!';
  const segs = tokenizeLogLine(line);
  assert.deepEqual(
    segs.map((s) => (s.kind === 'link' ? `[${s.text}|${s.url}]` : s.text)),
    ['Server ready at ', '[http://localhost:3000|http://localhost:3000]', '. Open ', '[localhost:5173/now|http://localhost:5173/now]', '!'],
  );
});

test('logLinks handles multiple links on one line without overlap', () => {
  const line = 'http://localhost:3000 and localhost:5173/a and https://example.com:8443/';
  assert.deepEqual(
    links(line).map((s) => s.url),
    ['http://localhost:3000', 'http://localhost:5173/a', 'https://example.com:8443/'],
  );
});

test('logLinks ignores times, invalid ports, and malformed URLs', () => {
  assert.deepEqual(links('12:34 00:00:01 2026-01-01T12:00:00Z'), []);
  assert.deepEqual(links('localhost:99999 http://localhost:70000 http://'), []);
  assert.deepEqual(links('foo:bar localhost:'), []);
});
