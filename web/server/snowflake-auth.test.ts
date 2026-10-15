import test from 'node:test';
import assert from 'node:assert/strict';
import { generateKeyPairSync, verify, createHash } from 'node:crypto';
import { mkdtemp, mkdir, writeFile, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { snowflakeToken } from './testing/legacy/snowflake-auth.ts';
import { readSecret } from './testing/legacy/secrets.ts';
import { settings } from './testing/legacy/settings.ts';

test('signs a verifiable Snowflake JWT, caches the key and refreshes expiring tokens', async () => {
  const { privateKey, publicKey } = generateKeyPairSync('rsa', { modulusLength: 2048 });
  let now = Date.parse('2026-09-07T12:00:00Z'), reads = 0;
  const token = snowflakeToken({ account: 'org-account', user: 'reader', privateKey: 'op://vault/item/credential' }, async value => {
    assert.equal(value, 'op://vault/item/credential'); reads++;
    return privateKey.export({ type: 'pkcs8', format: 'pem' }).toString();
  }, () => now);
  const first = await token(); assert.equal(await token(), first); assert.equal(reads, 1);
  const [header, body, signature] = first.split('.');
  assert.equal(JSON.parse(Buffer.from(header, 'base64url').toString()).alg, 'RS256');
  const payload = JSON.parse(Buffer.from(body, 'base64url').toString());
  const fingerprint = createHash('sha256').update(publicKey.export({ type: 'spki', format: 'der' })).digest('base64');
  assert.equal(payload.sub, 'ORG-ACCOUNT.READER'); assert.equal(payload.iss, 'ORG-ACCOUNT.READER.SHA256:' + fingerprint);
  assert.equal(payload.exp - payload.iat, 3300);
  assert.equal(verify('RSA-SHA256', Buffer.from(header + '.' + body), publicKey, Buffer.from(signature, 'base64url')), true);
  now += 55 * 60 * 1000;
  assert.notEqual(await token(), first); assert.equal(reads, 1);
});

test('accepts literal multiline or escaped PEM keys and encrypted PEM without 1Password', async () => {
  const { privateKey } = generateKeyPairSync('rsa', { modulusLength: 2048 });
  const plain = privateKey.export({ type: 'pkcs8', format: 'pem' }).toString();
  const encrypted = privateKey.export({ type: 'pkcs8', format: 'pem', cipher: 'aes-256-cbc', passphrase: 'test-passphrase' }).toString();
  for (const key of [plain, plain.replaceAll('\n', '\\n'), encrypted]) {
    const token = snowflakeToken({ account: 'xy12345.us-east-1', user: 'reader', privateKey: key,
      privateKeyPassphrase: key === encrypted ? 'test-passphrase' : undefined });
    const payload = JSON.parse(Buffer.from((await token()).split('.')[1], 'base64url').toString());
    assert.equal(payload.sub, 'XY12345.READER');
  }
});

test('resolves only the selected 1Password field; literals need no CLI and secret failures are sanitized', async () => {
  const unexpected = async () => { throw new Error('CLI must not run'); };
  assert.equal(await readSecret('literal secret', unexpected), 'literal secret');
  const item = async (vault: string, name: string) => {
    assert.equal(vault, 'Example'); assert.equal(name, 'Database Reader');
    return { fields: [{ id: 'credential', value: 'selected key' }, { id: 'other', value: 'unrelated key' }] };
  };
  assert.equal(await readSecret('op://Example/Database Reader/credential', item), 'selected key');
  assert.equal(await readSecret('op://Example/Database%20Reader/credential', item), 'selected key');
  await assert.rejects(readSecret('op://v/i/credential', async () => { throw new Error('stderr includes PRIVATE SECRET'); }), (error: any) => {
    assert.equal(error.status, 503); assert.ok(!error.message.includes('PRIVATE SECRET')); return true;
  });
  const token = snowflakeToken({ account: 'org-account', user: 'reader', privateKey: 'PRIVATE SECRET' });
  await assert.rejects(token(), (error: any) => { assert.ok(!error.message.includes('PRIVATE SECRET')); return error.status === 503; });
});

test('loads .env then .env.local with environment overrides, preserving multiline keys', async t => {
  const root = await mkdtemp(join(tmpdir(), 'typeql-snowflake-env-'));
  t.after(() => rm(root, { recursive: true, force: true })); await mkdir(join(root, 'web'));
  await writeFile(join(root, 'web/.env'), 'SNOWFLAKE_ACCOUNT=org-account\nSNOWFLAKE_DATABASE=DB\nSNOWFLAKE_USER=reader\nSNOWFLAKE_PRIVATE_KEY="op://v/i/credential"\n');
  await writeFile(join(root, 'web/.env.local'), 'SNOWFLAKE_PRIVATE_KEY="-----BEGIN PRIVATE KEY-----\nexample-body\n-----END PRIVATE KEY-----"\n');
  const config = settings(root, { SNOWFLAKE_USER: 'override-reader' });
  assert.equal(config.snowflake.user, 'override-reader'); assert.equal(config.databaseId, 'DB');
  assert.match(config.snowflake.privateKey, /\nexample-body\n/);
  assert.throws(() => settings(root, { SNOWFLAKE_ACCOUNT: 'https://untrusted.test' }), /SNOWFLAKE_ACCOUNT/);
});
