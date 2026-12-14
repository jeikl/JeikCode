#!/usr/bin/env node
'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');

const {
  signS3Request,
  canonicalUriFromKey,
  contentTypeForFile,
  parseCommonPrefixes,
  parseObjectKeys,
  selectTagsToPrune,
} = require('./sync-r2');

test('selectTagsToPrune keeps separate quotas for stable and beta tags', () => {
  const tags = [
    'v7.5.2',
    'v7.5.3',
    'v7.5.4',
    'v7.5.5',
    'v7.5.6',
    'v7.5.7-beta.1',
    'v7.5.7-beta.2',
    'v7.5.7-beta.3',
    'v7.5.7-beta.4',
    'v7.5.7-beta.5',
    'v7.5.7-beta.6',
    'v7.5.7-beta.7',
  ];
  const prune = selectTagsToPrune(tags, { keepStable: 4, keepBeta: 6 }, 'v7.5.7-beta.7');
  assert.deepEqual(prune, ['v7.5.7-beta.1', 'v7.5.2']);
});

test('selectTagsToPrune never prunes current tag even if older', () => {
  const tags = ['v7.5.1', 'v7.5.2', 'v7.5.3', 'v7.5.4'];
  const prune = selectTagsToPrune(tags, { keepStable: 2, keepBeta: 0 }, 'v7.5.1');
  assert.equal(prune.includes('v7.5.1'), false);
  assert.deepEqual(prune, ['v7.5.2']);
});

test('parseCommonPrefixes and parseObjectKeys extract S3 XML entries', () => {
  const xml = `
    <ListBucketResult>
      <IsTruncated>true</IsTruncated>
      <NextContinuationToken>tok123</NextContinuationToken>
      <CommonPrefixes><Prefix>download/v7.5.6/</Prefix></CommonPrefixes>
      <CommonPrefixes><Prefix>download/v7.5.5/</Prefix></CommonPrefixes>
      <Contents><Key>download/v7.5.5/latest.json</Key></Contents>
      <Contents><Key>download/v7.5.5/jeikcode-v7.5.5-linux-x64</Key></Contents>
    </ListBucketResult>
  `;
  assert.deepEqual(parseCommonPrefixes(xml), ['download/v7.5.6/', 'download/v7.5.5/']);
  assert.deepEqual(parseObjectKeys(xml), {
    keys: ['download/v7.5.5/latest.json', 'download/v7.5.5/jeikcode-v7.5.5-linux-x64'],
    truncated: true,
    nextToken: 'tok123',
  });
});

test('signS3Request produces AWS4-HMAC-SHA256 authorization header', () => {
  const signed = signS3Request({
    method: 'PUT',
    host: 'acct.r2.cloudflarestorage.com',
    canonicalUri: canonicalUriFromKey('jeikcode-releases', 'download/v7.5.6/latest.json'),
    body: Buffer.from('{"ok":true}'),
    contentType: contentTypeForFile('latest.json'),
    accessKeyId: 'AKIDEXAMPLE',
    secretAccessKey: 'SECRETEXAMPLE',
    now: new Date('2026-12-14T02:00:00Z'),
  });
  assert.match(signed.headers.Authorization, /^AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE\/20261214\/auto\/s3\/aws4_request/);
  assert.equal(signed.headers['x-amz-date'], '20261214T020000Z');
  assert.equal(signed.url, 'https://acct.r2.cloudflarestorage.com/jeikcode-releases/download/v7.5.6/latest.json');
});
