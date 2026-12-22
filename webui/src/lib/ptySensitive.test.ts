import { test } from 'node:test';
import assert from 'node:assert/strict';
import { looksSensitivePtyInput } from './ptySensitive.ts';

test('detects SSH, PEM, gateway, and multilingual sensitive prompts', () => {
  assert.equal(looksSensitivePtyInput('', 'Password:'), true);
  assert.equal(looksSensitivePtyInput('', 'Enter sudo password for user:'), true);
  assert.equal(
    looksSensitivePtyInput('', "Enter passphrase for key '/c/Users/admin/.ssh/id_ed25519':"),
    true,
  );
  assert.equal(looksSensitivePtyInput('', 'Enter PEM pass phrase:'), true);
  assert.equal(looksSensitivePtyInput('', 'Paste your API key:'), true);
  assert.equal(looksSensitivePtyInput('', '请输入你的中转站密钥：'), true);
  assert.equal(looksSensitivePtyInput('', '请输入私钥口令:'), true);
  assert.equal(looksSensitivePtyInput('', '請輸入金鑰：'), true);
  assert.equal(looksSensitivePtyInput('', 'パスワードを入力:'), true);
  assert.equal(looksSensitivePtyInput('', '비밀번호 입력:'), true);
});

test('detects provider keys, inline relay keys, private keys, and URL credentials', () => {
  assert.equal(looksSensitivePtyInput('sk-1234567890abcdef', '$ '), true);
  assert.equal(looksSensitivePtyInput('export GW=sk-or-v1-1234567890', '$ '), true);
  assert.equal(looksSensitivePtyInput('AIzaSyFakeKeyExample123', '$ '), true);
  assert.equal(looksSensitivePtyInput('gsk_1234567890abcdef', '$ '), true);
  assert.equal(looksSensitivePtyInput('xai-1234567890abcdef', '$ '), true);
  assert.equal(looksSensitivePtyInput('ghp_abcdef1234567890', '$ '), true);
  assert.equal(looksSensitivePtyInput('glpat-1234567890abcdef', '$ '), true);
  assert.equal(looksSensitivePtyInput('LTAI5t1234567890abcdef', '$ '), true);
  assert.equal(looksSensitivePtyInput('AKID1234567890abcdef', '$ '), true);
  assert.equal(looksSensitivePtyInput('Bearer abc.def.ghi', '$ '), true);
  assert.equal(looksSensitivePtyInput('API_KEY=demo', '$ '), true);
  assert.equal(looksSensitivePtyInput('-----BEGIN OPENSSH PRIVATE KEY-----', '$ '), true);
  assert.equal(looksSensitivePtyInput('postgres://admin:hunter2@127.0.0.1:5432/app', '$ '), true);
  assert.equal(looksSensitivePtyInput('aB3dE6gH9jK2mN5pQ8rS1tU4', '$ '), true);
});

test('leaves ordinary commands, SSH host prompts, and menu choices unmasked', () => {
  assert.equal(looksSensitivePtyInput('1+1', 'Select option [0-4] >'), false);
  assert.equal(looksSensitivePtyInput('ls -la', '$ '), false);
  assert.equal(looksSensitivePtyInput('echo hello world', '$ '), false);
  assert.equal(looksSensitivePtyInput('fc-list', '$ '), false);
  assert.equal(looksSensitivePtyInput('git@github.com:org/repo.git', '$ '), false);
  assert.equal(
    looksSensitivePtyInput('/home/user/.ssh/id_ed25519', 'Enter file in which to save the key:'),
    false,
  );
  assert.equal(
    looksSensitivePtyInput(
      'yes',
      'Are you sure you want to continue connecting (yes/no/[fingerprint])?',
    ),
    false,
  );
  assert.equal(looksSensitivePtyInput('', 'Choose calculator mode:'), false);
});
