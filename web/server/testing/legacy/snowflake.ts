// Compatibility oracle for development tests only; Explorer runs in Rust.
import { randomUUID } from 'node:crypto';
import { setTimeout as sleep } from 'node:timers/promises';
import { ApiError, bindSql } from './query.ts';
import type { Database, Preview, QueryBackend, QueryResult } from './query.ts';

export interface SnowflakeConnection {
  account: string; database: string; schema?: string; warehouse?: string; role?: string;
}
interface RetryEvent { path: string; nextAttempt: number; delayMs: number; reason: string }
interface Options {
  attempts?: number; delayMs?: number; requestTimeoutMs?: number; queryTimeoutMs?: number; pollMs?: number;
  transport?: typeof fetch; onRetry?: (event: RetryEvent) => void;
}
interface Column { name: string; type: string; scale?: number }
interface ResultSet {
  statementHandle?: string;
  code?: string; message?: string;
  data?: (string | null)[][];
  resultSetMetaData?: { numRows: number; rowType: Column[]; partitionInfo?: { rowCount: number }[] };
}
const transientStatuses = new Set([408, 429, 500, 502, 503, 504]);
const networkErrors = new Set([
  'ECONNRESET', 'ECONNREFUSED', 'ETIMEDOUT', 'EPIPE', 'ENETUNREACH', 'EHOSTUNREACH', 'ENOTFOUND', 'EAI_AGAIN',
  'UND_ERR_CONNECT_TIMEOUT', 'UND_ERR_HEADERS_TIMEOUT', 'UND_ERR_BODY_TIMEOUT', 'UND_ERR_SOCKET', 'UND_ERR_RES_CONTENT_LENGTH_MISMATCH',
]);
class TemporaryFailure extends Error {
  retryAfterMs: number;
  constructor(reason: string, retryAfterMs = 0) { super(reason); this.retryAfterMs = retryAfterMs; }
}
export function retryAfterMs(value: string | null, now = Date.now()): number {
  if (!value) return 0;
  if (/^\d+$/.test(value)) return Number(value) * 1000;
  const date = Date.parse(value);
  return Number.isFinite(date) ? Math.max(0, date - now) : 0;
}
function checkAbort(signal: AbortSignal) {
  if (signal.aborted) throw new ApiError(signal.reason?.name === 'TimeoutError' ? 504 : 499,
    signal.reason?.name === 'TimeoutError' ? 'Истекло время ожидания Snowflake' : 'Запрос отменён');
}
async function pause(ms: number, signal: AbortSignal) {
  checkAbort(signal);
  try { await sleep(ms, undefined, { signal }); }
  catch { checkAbort(signal); throw new ApiError(499, 'Запрос отменён'); }
}
function statementPath(handle: string | undefined): string {
  if (!handle || !/^[a-f0-9-]{36}$/i.test(handle)) throw new ApiError(502, 'Snowflake вернул некорректный идентификатор запроса');
  return '/api/v2/statements/' + handle;
}
function columnType(column: Column): string {
  switch (column.type.toLowerCase()) {
    case 'fixed': return column.scale ? 'type/Decimal' : 'type/Integer';
    case 'real': return 'type/Float';
    case 'boolean': return 'type/Boolean';
    case 'date': return 'type/Date';
    case 'time': return 'type/Time';
    case 'timestamp_ntz': case 'timestamp_ltz': case 'timestamp_tz': return 'type/DateTime';
    default: return 'type/Text';
  }
}
function decode(value: string | null, column: Column): unknown {
  if (value === null) return null;
  const type = column.type.toLowerCase();
  if (type === 'boolean') return value === 'true' || value === '1';
  if (type === 'real') { const n = Number(value); return Number.isFinite(n) ? n : value; }
  if (type === 'fixed') {
    const n = Number(value);
    // Keep large integers and high-precision decimals exact in the table.
    if (!column.scale) return Number.isSafeInteger(n) ? n : value;
    const digits = value.replace(/^[+-]?0*/, '').replace('.', '').length;
    return Number.isFinite(n) && digits <= 15 ? n : value;
  }
  // Explicit SQL API output formats preserve timestamp precision and offsets.
  return value;
}

export class Snowflake implements QueryBackend {
  private connection: SnowflakeConnection;
  private token: () => Promise<string>;
  private options: Required<Options>;
  constructor(connection: SnowflakeConnection, token: () => Promise<string>, options: Options = {}) {
    if (connection.account && !/^[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*$/.test(connection.account)) throw new Error('Invalid Snowflake account');
    this.connection = connection; this.token = token;
    this.options = { attempts: 3, delayMs: 500, requestTimeoutMs: 10_000, queryTimeoutMs: 180_000,
      pollMs: 500, transport: fetch, onRetry: () => {}, ...options };
    if (!Number.isInteger(this.options.attempts) || this.options.attempts < 1 || this.options.attempts > 5
      || !Number.isFinite(this.options.delayMs) || this.options.delayMs < 0
      || !Number.isInteger(this.options.requestTimeoutMs) || this.options.requestTimeoutMs <= 0
      || !Number.isInteger(this.options.queryTimeoutMs) || this.options.queryTimeoutMs <= 0
      || !Number.isFinite(this.options.pollMs) || this.options.pollMs < 0) throw new Error('Invalid Snowflake retry settings');
  }
  async databases(signal?: AbortSignal): Promise<Database[]> {
    if (signal) checkAbort(signal);
    if (!this.connection.account || !this.connection.database) throw new ApiError(503, 'Укажите SNOWFLAKE_ACCOUNT и SNOWFLAKE_DATABASE в web/.env.local.');
    // Expose the configured reader connection; database names replace Metabase's numeric IDs.
    return [{ id: this.connection.database, name: this.connection.database, engine: 'snowflake' }];
  }
  private async request(path: string, body: unknown | undefined, signal: AbortSignal, attempts = this.options.attempts) {
    checkAbort(signal);
    const token = await this.token();
    const url = new URL(path, `https://${this.connection.account}.snowflakecomputing.com`);
    const serialized = body === undefined ? undefined : JSON.stringify(body);
    for (let attempt = 1; attempt <= attempts; attempt++) {
      checkAbort(signal);
      // Preserve the original UUID on resubmission, so Snowflake can deduplicate execution.
      if (attempt > 1 && body !== undefined && url.pathname === '/api/v2/statements') url.searchParams.set('retry', 'true');
      try {
        const response = await this.options.transport(url, {
          method: body === undefined ? 'GET' : 'POST', redirect: 'error',
          headers: { Authorization: 'Bearer ' + token, 'X-Snowflake-Authorization-Token-Type': 'KEYPAIR_JWT',
            Accept: 'application/json', 'Content-Type': 'application/json', 'User-Agent': 'TypeQL-Explorer/0.1' },
          body: serialized, signal: AbortSignal.any([signal, AbortSignal.timeout(this.options.requestTimeoutMs)]),
        });
        if (transientStatuses.has(response.status)) {
          await response.body?.cancel();
          throw new TemporaryFailure(`HTTP ${response.status}`, retryAfterMs(response.headers.get('retry-after')));
        }
        if (!response.ok) {
          if (response.status === 401 || response.status === 403) {
            await response.body?.cancel();
            throw new ApiError(403, `Snowflake вернул HTTP ${response.status}. Проверьте ключ, пользователя и роль.`);
          }
          if (response.status === 422 || response.status === 400) {
            const failure = await response.json() as ResultSet;
            throw new ApiError(422, String(failure.message || 'Snowflake отклонил SQL').replaceAll(token, '[redacted]').slice(0, 2000));
          }
          await response.body?.cancel();
          throw new ApiError(502, `Snowflake вернул HTTP ${response.status}`);
        }
        return { status: response.status, data: await response.json() as ResultSet };
      } catch (error: any) {
        checkAbort(signal);
        if (error instanceof ApiError) throw error;
        const code = error?.cause?.code || error?.code;
        const reason = error instanceof TemporaryFailure ? error.message
          : error?.name === 'TimeoutError' ? 'timeout' : networkErrors.has(code) ? code : undefined;
        if (!reason) throw new ApiError(502, 'Не удалось получить корректный ответ Snowflake');
        const serverDelay = error instanceof TemporaryFailure ? error.retryAfterMs : 0;
        if (attempt === attempts || serverDelay > 30_000) throw new ApiError(502, `Snowflake не ответил после ${attempt} попыток (${reason}). Попробуйте выполнить запрос ещё раз.`);
        const delayMs = Math.max(serverDelay, Math.round(this.options.delayMs * (2 ** (attempt - 1) + Math.random() * 0.5)));
        this.options.onRetry({ path: url.pathname, nextAttempt: attempt + 1, delayMs, reason });
        await pause(delayMs, signal);
      }
    }
    throw new ApiError(502, 'Snowflake не ответил');
  }
  private async cancel(handle: string) {
    // Best effort with its own bounded deadline: the original request is already aborted.
    try { await this.request(statementPath(handle) + '/cancel', {}, AbortSignal.timeout(5000), 1); }
    catch { /* The server-side statement timeout remains in effect if cancellation cannot reach Snowflake. */ }
  }
  async execute(database: string, preview: Preview, parameters: Record<string, unknown>, limit: number, signal?: AbortSignal): Promise<QueryResult> {
    if (signal) checkAbort(signal);
    if (!database || database !== this.connection.database) throw new ApiError(400, 'Выберите настроенную Snowflake-базу');
    if (!Number.isInteger(limit) || limit < 1 || limit > 2000) throw new ApiError(400, 'Лимит должен быть от 1 до 2000 строк');
    if (preview.dialect !== 'snowflake' || !/^(?:SELECT|WITH)\b/i.test(preview.sql.trim())) throw new ApiError(400, 'Ожидается скомпилированный SELECT');
    const query = `SELECT * FROM (\n${bindSql(preview, parameters)}\n) AS "__typeql_preview" LIMIT ${limit + 1}`;
    const deadline = AbortSignal.timeout(this.options.queryTimeoutMs);
    const operation = signal ? AbortSignal.any([signal, deadline]) : deadline;
    const started = Date.now();
    let handle: string | undefined;
    let finished = false;
    try {
      let response = await this.request('/api/v2/statements?async=true&requestId=' + randomUUID(), {
        statement: query, timeout: 120, database,
        ...(this.connection.schema ? { schema: this.connection.schema } : {}),
        ...(this.connection.warehouse ? { warehouse: this.connection.warehouse } : {}),
        ...(this.connection.role ? { role: this.connection.role } : {}),
        parameters: { multi_statement_count: '1', query_tag: 'typeql-explorer', timezone: 'UTC',
          date_output_format: 'YYYY-MM-DD', time_output_format: 'HH24:MI:SS.FF9',
          timestamp_ntz_output_format: 'YYYY-MM-DD"T"HH24:MI:SS.FF9',
          timestamp_ltz_output_format: 'YYYY-MM-DD"T"HH24:MI:SS.FF9TZH:TZM',
          timestamp_tz_output_format: 'YYYY-MM-DD"T"HH24:MI:SS.FF9TZH:TZM' },
      }, operation);
      handle = response.data.statementHandle;
      while (response.status === 202) {
        const path = statementPath(handle);
        await pause(this.options.pollMs, operation);
        response = await this.request(path, undefined, operation);
      }
      finished = true;
      const metadata = response.data.resultSetMetaData;
      if (!metadata || !Array.isArray(metadata.rowType) || !Number.isSafeInteger(metadata.numRows) || metadata.numRows < 0) {
        throw new ApiError(502, 'Snowflake вернул ответ без описания таблицы');
      }
      const rows: (string | null)[][] = [];
      const append = (data: ResultSet) => {
        if (!Array.isArray(data.data) || data.data.some(row => !Array.isArray(row) || row.length !== metadata.rowType.length)) {
          throw new ApiError(502, 'Snowflake вернул некорректные строки результата');
        }
        rows.push(...data.data.slice(0, limit + 1 - rows.length));
      };
      // Very large cells can cause Snowflake to omit partition 0 from the initial response.
      if (response.data.code === '391908') {
        response = await this.request(statementPath(handle) + '?partition=0', undefined, operation);
      }
      append(response.data);
      for (let partition = 1; rows.length < Math.min(metadata.numRows, limit + 1)
        && partition < (metadata.partitionInfo?.length || 1); partition++) {
        const next = await this.request(statementPath(handle) + '?partition=' + partition, undefined, operation);
        append(next.data);
      }
      checkAbort(operation);
      if (rows.length < Math.min(metadata.numRows, limit + 1)) throw new ApiError(502, 'Snowflake вернул неполный результат');
      return {
        columns: metadata.rowType.map(column => ({ name: column.name, displayName: column.name, type: columnType(column) })),
        rows: rows.slice(0, limit).map(row => row.map((value, index) => decode(value, metadata.rowType[index]))),
        truncated: metadata.numRows > limit, rowCount: Math.min(rows.length, limit),
        elapsedMs: Date.now() - started, database, executedSql: query,
      };
    } finally {
      if (handle && !finished) await this.cancel(handle);
    }
  }
}
