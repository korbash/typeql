// Compatibility oracle for development tests only; Explorer runs in Rust.
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { ApiError } from './query.ts';

const exec = promisify(execFile);
type ItemReader = (vault: string, item: string) => Promise<any>;
const readItem: ItemReader = async (vault, item) => {
  // Capture output in memory. Child-process errors can contain secret values.
  const { stdout } = await exec('op', ['item', 'get', item, '--vault', vault, '--format=json'], {
    timeout: 30_000, maxBuffer: 256 * 1024,
  });
  return JSON.parse(stdout);
};

/** The same setting accepts a literal secret or an op://vault/item/[section/]field reference. */
export async function readSecret(value: string, itemReader: ItemReader = readItem): Promise<string> {
  if (!value.trim().startsWith('op://')) return value;
  try {
    const parts = value.trim().slice(5).split('/').map(decodeURIComponent);
    if (![3, 4].includes(parts.length) || parts.some(part => !part)) throw new Error('reference');
    const [vault, item] = parts;
    const section = parts.length === 4 ? parts[2] : undefined;
    const fieldName = parts.at(-1);
    const record = await itemReader(vault, item);
    const fields = record.fields?.filter((field: any) =>
      (field.id === fieldName || field.label === fieldName)
      && (!section || field.section?.id === section || field.section?.label === section));
    if (fields?.length !== 1 || typeof fields[0].value !== 'string' || !fields[0].value.trim()) throw new Error('field');
    return fields[0].value;
  } catch {
    throw new ApiError(503, 'Не удалось получить ключ Snowflake из 1Password. Проверьте доступ op CLI или укажите PEM-ключ в SNOWFLAKE_PRIVATE_KEY.');
  }
}
