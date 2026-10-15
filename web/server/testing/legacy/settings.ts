import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { parseEnv } from 'node:util';
import { createHash } from 'node:crypto';

export function workspaceIdentity(root: string): string {
  return createHash('sha256').update(JSON.stringify([resolve(root)])).digest('hex');
}

export function settings(root: string, environment: NodeJS.ProcessEnv = process.env) {
  let local = {};
  for (const file of ['.env', '.env.local']) {
    try { local = { ...local, ...parseEnv(readFileSync(resolve(root, 'web', file), 'utf8')) }; }
    catch (error: any) { if (error.code !== 'ENOENT') throw error; }
  }
  const env = { ...local, ...environment } as NodeJS.ProcessEnv;
  const port = Number(env.PORT || 4310);
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('Некорректный PORT');
  const account = (env.SNOWFLAKE_ACCOUNT || '').trim();
  if (account && !/^[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*$/.test(account)) throw new Error('Некорректный SNOWFLAKE_ACCOUNT: ожидается идентификатор аккаунта без URL');
  return {
    root: resolve(root), port, databaseId: env.SNOWFLAKE_DATABASE || undefined,
    staticDir: resolve(root, 'web/dist/explorer/browser'),
    snowflake: {
      account, user: env.SNOWFLAKE_USER || '',
      database: env.SNOWFLAKE_DATABASE || '', schema: env.SNOWFLAKE_SCHEMA || '',
      warehouse: env.SNOWFLAKE_WAREHOUSE || '', role: env.SNOWFLAKE_ROLE || '',
      privateKey: env.SNOWFLAKE_PRIVATE_KEY || '',
      privateKeyPassphrase: env.SNOWFLAKE_PRIVATE_KEY_PASSPHRASE || '',
    },
  };
}
