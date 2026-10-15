// Compatibility oracle for development tests only; Explorer runs in Rust.
import { createHash, createPrivateKey, createPublicKey, sign } from 'node:crypto';
import { ApiError } from './query.ts';
import { readSecret } from './secrets.ts';

export interface SnowflakeCredentials {
  account: string; user: string; privateKey: string; privateKeyPassphrase?: string;
}

// Key and JWT stay server-side; neither is written into preview snapshots.
export function snowflakeToken(config: SnowflakeCredentials, resolveSecret = readSecret, now = () => Date.now()) {
  let signer: Promise<{ key: ReturnType<typeof createPrivateKey>; fingerprint: string }> | undefined;
  let cached: { value: string; expires: number } | undefined;
  const loadKey = async () => {
    const pem = (await resolveSecret(config.privateKey)).replaceAll('\\n', '\n').trim();
    const passphrase = config.privateKeyPassphrase ? await resolveSecret(config.privateKeyPassphrase) : undefined;
    try {
      const key = createPrivateKey({ key: pem, format: 'pem', passphrase });
      if (key.asymmetricKeyType !== 'rsa' || (key.asymmetricKeyDetails?.modulusLength ?? 0) < 2048) throw new Error('RSA required');
      const publicKey = createPublicKey(key).export({ type: 'spki', format: 'der' });
      return { key, fingerprint: 'SHA256:' + createHash('sha256').update(publicKey).digest('base64') };
    } catch {
      throw new ApiError(503, 'Некорректный RSA PEM-ключ Snowflake или пароль ключа. Проверьте SNOWFLAKE_PRIVATE_KEY и SNOWFLAKE_PRIVATE_KEY_PASSPHRASE.');
    }
  };
  return async (): Promise<string> => {
    if (!config.account || !config.user || !config.privateKey.trim()) {
      throw new ApiError(503, 'Укажите SNOWFLAKE_ACCOUNT, SNOWFLAKE_USER и SNOWFLAKE_PRIVATE_KEY в web/.env.local.');
    }
    if (cached && cached.expires > now() / 1000 + 60) return cached.value;
    signer ??= loadKey().catch(error => { signer = undefined; throw error; });
    const { key, fingerprint } = await signer;
    // Region/cloud suffixes belong in the hostname, not in the JWT account locator.
    const account = config.account.split('.')[0].toUpperCase();
    const subject = account + '.' + config.user.toUpperCase();
    const issued = Math.floor(now() / 1000);
    const expires = issued + 55 * 60;
    const encode = (value: unknown) => Buffer.from(JSON.stringify(value)).toString('base64url');
    const unsigned = encode({ alg: 'RS256', typ: 'JWT' }) + '.'
      + encode({ iss: subject + '.' + fingerprint, sub: subject, iat: issued, exp: expires });
    const value = unsigned + '.' + sign('RSA-SHA256', Buffer.from(unsigned), key).toString('base64url');
    cached = { value, expires };
    return value;
  };
}
