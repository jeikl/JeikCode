const PROMPT_HINTS = [
  'password',
  'passwd',
  'passphrase',
  'pass phrase',
  'pass code',
  'passphrase for',
  'enter passphrase for key',
  'pem pass phrase',
  'ssh passphrase',
  'gpg passphrase',
  'ssh key',
  'ssh-key',
  'private key',
  'unlock keychain',
  'unlock keyring',
  'keychain password',
  'secret',
  'token',
  'api key',
  'api_key',
  'api-key',
  'x-api-key',
  'apikey',
  'access key',
  'access_key',
  'secret key',
  'secret_key',
  'client secret',
  'client_secret',
  'access token',
  'refresh token',
  'bearer token',
  'auth token',
  'auth_token',
  'auth-token',
  'personal access token',
  'pat:',
  'session token',
  'signing key',
  'encryption key',
  'master key',
  'vault token',
  'license key',
  'service key',
  'bot token',
  'webhook secret',
  'private token',
  'app secret',
  'app_secret',
  'authorization:',
  'enter your key',
  'paste your key',
  'paste key',
  'paste token',
  'enter token',
  'enter secret',
  'enter api key',
  'enter license',
  'credential',
  'enter pin',
  'pin:',
  'verification code',
  'one-time code',
  'one time code',
  'pairing code',
  'recovery code',
  'backup code',
  'totp',
  '2fa',
  'mfa',
  'otp',
  'auth code',
  'sudo password',
  '密码',
  '口令',
  '验证码',
  '令牌',
  '私钥',
  '密钥',
  '秘钥',
  '访问密钥',
  '认证码',
  '动态码',
  '安全码',
  '授权码',
  '二次验证',
  '解锁密码',
  '登录密码',
  '管理密码',
  '通行短语',
  '输入key',
  '粘贴key',
  '粘贴密钥',
  '密碼',
  '金鑰',
  '私鑰',
  '密鑰',
  '驗證碼',
  '權杖',
  'パスワード',
  '暗証番号',
  'トークン',
  '秘密鍵',
  '認証コード',
  'パスフレーズ',
  'アクセスキー',
  'シークレット',
  '二段階認証',
  '비밀번호',
  '토큰',
  '개인 키',
  '인증 코드',
  '패스프레이즈',
  '액세스 키',
  '시크릿',
  '보안 코드',
] as const;

const SENSITIVE_KEYS = [
  'password',
  'passwd',
  'passphrase',
  'token',
  'secret',
  'api_key',
  'api-key',
  'x-api-key',
  'apikey',
  'access_key',
  'secret_key',
  'auth_token',
  'access_token',
  'refresh_token',
  'bearer_token',
  'id_token',
  'session_token',
  'bot_token',
  'private_token',
  'vault_token',
  'webhook_secret',
  'app_secret',
  'signing_secret',
  'encryption_key',
  'master_key',
  'ssh_key',
  'private-key',
  'db_password',
  'pgpassword',
  'mysql_pwd',
  'redis_password',
  'authorization',
  'bearer ',
  'client_secret',
  'private_key',
] as const;

const SECRET_PREFIXES = [
  'ghp_',
  'gho_',
  'ghu_',
  'ghs_',
  'ghr_',
  'github_pat_',
  'glpat-',
  'glptt-',
  'gldt-',
  'glrt-',
  'glsoat-',
  'ATBB',
  'npm_',
  'pypi-',
  'hf_',
  'dckr_pat_',
  'snyk_',
  'sk-',
  'sk_live_',
  'sk_test_',
  'rk_live_',
  'rk_test_',
  'whsec_',
  'gsk_',
  'AIza',
  'ya29.',
  'xai-',
  'pplx-',
  'r8_',
  'tvly-',
  'cfut_',
  'vcp_',
  'sbp_',
  'sb_secret_',
  'dop_v1_',
  'doo_v1_',
  'dor_v1_',
  'ntn_',
  'lin_api_',
  'figd_',
  'shpat_',
  'shpca_',
  'shppa_',
  'SG.',
  'xkeysib-',
  'LTAI',
  'AKID',
  'AKIA',
  'ASIA',
  'xox',
  'xapp-',
  'hvs.',
  'hvb.',
  'tskey-',
  'FlyV1',
  'age-secret-key-',
  'eyJ',
] as const;

const LONG_TOKEN_PATTERN = /^[A-Za-z0-9+/=_\-.]+$/;

function hasInlineSecretPrefix(text: string): boolean {
  for (let idx = 0; idx < text.length; idx += 1) {
    if (idx > 0) {
      const prev = text[idx - 1];
      if (
        prev !== ' ' &&
        prev !== '\t' &&
        prev !== '\r' &&
        prev !== '\n' &&
        prev !== '=' &&
        prev !== ':' &&
        prev !== '"' &&
        prev !== "'" &&
        prev !== ','
      ) {
        continue;
      }
    }
    const rest = text.slice(idx);
    if (SECRET_PREFIXES.some((prefix) => rest.startsWith(prefix))) {
      return true;
    }
  }
  return false;
}

function hasUrlCredentials(text: string): boolean {
  let rest = text;
  while (true) {
    const pos = rest.indexOf('://');
    if (pos === -1) return false;
    const after = rest.slice(pos + 3);
    const match = after.search(/[/?#\s]/);
    const authority = match === -1 ? after : after.slice(0, match);
    const at = authority.lastIndexOf('@');
    if (at !== -1) {
      const userinfo = authority.slice(0, at);
      const colon = userinfo.indexOf(':');
      if (colon !== -1 && colon + 1 < userinfo.length) {
        return true;
      }
    }
    rest = after;
  }
}

/** Mirror of `crates/jeikcode-capabilities/src/tools/bash_pty.rs::looks_sensitive_input`. */
export function looksSensitivePtyInput(input: string, outputTail: string): boolean {
  const outLower = outputTail.toLowerCase();
  if (PROMPT_HINTS.some((hint) => outLower.includes(hint))) {
    return true;
  }
  const trimmed = input.trim();
  if (!trimmed) {
    return false;
  }
  const lower = trimmed.toLowerCase();
  if (SENSITIVE_KEYS.some((key) => lower.includes(key))) {
    return true;
  }
  if (
    (lower.includes('-----begin ') &&
      (lower.includes('private key') || lower.includes('pgp private'))) ||
    lower.includes('putty-user-key-file') ||
    lower.includes('age-secret-key-')
  ) {
    return true;
  }
  if (
    lower.startsWith('bearer ') ||
    hasInlineSecretPrefix(trimmed) ||
    hasUrlCredentials(trimmed)
  ) {
    return true;
  }
  const looksLikePath =
    trimmed.startsWith('/') ||
    trimmed.startsWith('./') ||
    trimmed.startsWith('../') ||
    trimmed.startsWith('~/');
  if (
    !looksLikePath &&
    !/\s/.test(trimmed) &&
    trimmed.length >= 24 &&
    LONG_TOKEN_PATTERN.test(trimmed)
  ) {
    return true;
  }
  return false;
}
