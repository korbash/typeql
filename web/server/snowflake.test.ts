import test from 'node:test';
import assert from 'node:assert/strict';
import { Snowflake, retryAfterMs } from './testing/legacy/snowflake.ts';
import type { Preview } from './testing/legacy/query.ts';

const connection = { account: 'org-account', database: 'DB', schema: 'DEFAULT', warehouse: 'READER_WH', role: 'READER' };
const preview = (sql = 'SELECT 1'): Preview => ({ version: 1, title: 'Test', dialect: 'snowflake', sql, parameters: [] });
const handle = '12345678-1234-1234-1234-123456789012';
const json = (body: unknown, status = 200, headers = {}) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json', ...headers } });
const table = (data: unknown[][] = [['1']]) => ({ statementHandle: handle, code: '090001', resultSetMetaData: {
  numRows: data.length, rowType: [{ name: 'value', type: 'fixed', scale: 0 }], partitionInfo: [{ rowCount: data.length }],
}, data });

test('direct SQL uses reader context, deduplicates resubmission, polls and combines result partitions', async () => {
  const calls: { url: URL; init: RequestInit; body: any }[] = [];
  const client = new Snowflake(connection, async () => 'server-jwt', { delayMs: 1, pollMs: 1, transport: async (input, init) => {
    const url = new URL(String(input)); calls.push({ url, init: init!, body: init?.body ? JSON.parse(String(init.body)) : undefined });
    switch (calls.length) {
      case 1: throw new TypeError('fetch failed', { cause: { code: 'ECONNRESET' } });
      case 2: case 3: return json({ statementHandle: handle }, 202);
      case 4: return json({ statementHandle: handle, resultSetMetaData: {
        numRows: 3, rowType: [{ name: 'id', type: 'fixed', scale: 0 }, { name: 'ok', type: 'boolean' }],
        partitionInfo: [{ rowCount: 1 }, { rowCount: 2 }],
      }, data: [['9007199254740993', 'true']] });
      case 5: return json({ data: [['2', 'false'], ['3', null]] });
      default: throw new Error('unexpected call');
    }
  } });
  assert.deepEqual(await client.databases(), [{ id: 'DB', name: 'DB', engine: 'snowflake' }]);
  const p = { ...preview('WITH input AS (SELECT :value AS value) SELECT value FROM input'), parameters: [{ name: 'value', value_type: 'Number', role: 'value' }] };
  const result = await client.execute('DB', p, { value: 7 }, 2);
  assert.equal(calls.length, 5);
  const first = calls[0];
  assert.equal(first.url.origin, 'https://org-account.snowflakecomputing.com');
  assert.equal(first.url.searchParams.get('async'), 'true');
  assert.match(first.url.searchParams.get('requestId')!, /^[a-f0-9-]{36}$/);
  assert.equal(calls[1].url.searchParams.get('requestId'), first.url.searchParams.get('requestId'));
  assert.equal(first.url.searchParams.has('retry'), false);
  assert.equal(calls[1].url.searchParams.get('retry'), 'true');
  assert.deepEqual(calls[1].body, first.body);
  assert.match(first.body.statement, /WITH input AS \(SELECT 7 AS value\) SELECT value FROM input\n\) AS "__typeql_preview" LIMIT 3$/);
  assert.equal(first.body.database, 'DB'); assert.equal(first.body.schema, 'DEFAULT');
  assert.equal(first.body.warehouse, 'READER_WH'); assert.equal(first.body.role, 'READER');
  assert.equal(first.body.timeout, 120); assert.equal(first.body.parameters.multi_statement_count, '1');
  assert.equal(new Headers(first.init.headers).get('Authorization'), 'Bearer server-jwt');
  assert.equal(new Headers(first.init.headers).get('X-Snowflake-Authorization-Token-Type'), 'KEYPAIR_JWT');
  assert.equal(calls[2].url.pathname, '/api/v2/statements/' + handle);
  assert.equal(calls[4].url.searchParams.get('partition'), '1');
  assert.deepEqual(result.rows, [['9007199254740993', true], [2, false]]);
  assert.equal(result.rowCount, 2); assert.equal(result.truncated, true);
  assert.ok(!JSON.stringify(result).includes('server-jwt'));
});

test('decodes Snowflake values, preserves precision, empty results and omitted partition zero', async () => {
  const types = ['fixed', 'real', 'boolean', 'date', 'timestamp_tz', 'variant', 'fixed'];
  let count = 0;
  const metadata = { numRows: 1, rowType: types.map((type, i) => ({ name: 'c' + i, type, scale: i === 6 ? 10 : 0 })), partitionInfo: [{ rowCount: 1 }] };
  const data = [['42', '12.5', null, '2026-09-07', '2026-09-07T12:00:00.123456789+00:00', '{"x":1}', '12345678901234567890.1234567890']];
  const client = new Snowflake(connection, async () => 'jwt', { transport: async input => {
    if (++count === 1) return json({ statementHandle: handle, code: '391908', resultSetMetaData: metadata, data: [] });
    assert.equal(new URL(String(input)).searchParams.get('partition'), '0');
    return json({ data });
  } });
  assert.deepEqual((await client.execute('DB', preview(), {}, 10)).rows, [[42, 12.5, null, ...data[0].slice(3)]]);
  const empty = new Snowflake(connection, async () => 'jwt', { transport: async () => json(table([])) });
  const result = await empty.execute('DB', preview(), {}, 10);
  assert.deepEqual(result.rows, []); assert.equal(result.rowCount, 0); assert.equal(result.columns.length, 1);
});

test('retries transient HTTP and timeouts with backoff but stops after three attempts', async () => {
  const retries: any[] = []; let count = 0;
  const client = new Snowflake(connection, async () => 'jwt', { delayMs: 2, onRetry: e => retries.push(e), transport: async () => {
    count++; return json({}, 503);
  } });
  await assert.rejects(client.execute('DB', preview(), {}, 10), /после 3 попыток/);
  assert.equal(count, 3); assert.equal(retries.length, 2); assert.ok(retries[1].delayMs > retries[0].delayMs);
  count = 0;
  const timeout = new Snowflake(connection, async () => 'jwt', { delayMs: 1, transport: async () => {
    if (++count === 1) throw new DOMException('timed out', 'TimeoutError');
    return json(table());
  } });
  assert.equal((await timeout.execute('DB', preview(), {}, 10)).rowCount, 1); assert.equal(count, 2);
});

test('does not retry SQL, permission or certificate failures and never exposes authentication tokens', async () => {
  for (const status of [400, 401, 403, 422]) {
    let count = 0;
    const client = new Snowflake(connection, async () => 'sensitive-jwt', { transport: async () => {
      count++; return json({ message: 'SQL failed: sensitive-jwt' }, status);
    } });
    await assert.rejects(client.execute('DB', preview(), {}, 10), (error: any) => {
      assert.ok(!error.message.includes('sensitive-jwt')); return [403, 422].includes(error.status);
    });
    assert.equal(count, 1);
  }
  let count = 0;
  const client = new Snowflake(connection, async () => 'jwt', { transport: async () => {
    count++; throw new TypeError('fetch failed', { cause: { code: 'DEPTH_ZERO_SELF_SIGNED_CERT' } });
  } });
  await assert.rejects(client.execute('DB', preview(), {}, 10), { status: 502 }); assert.equal(count, 1);
});

test('honors Retry-After and cancellation during backoff without resubmission', async () => {
  assert.equal(retryAfterMs('2'), 2000);
  assert.equal(retryAfterMs('Mon, 07 Sep 2026 12:00:10 GMT', Date.parse('2026-09-07T12:00:00Z')), 10000);
  assert.equal(retryAfterMs('invalid'), 0);
  const controller = new AbortController(); let count = 0;
  const client = new Snowflake(connection, async () => 'jwt', { transport: async () => { count++; return json({}, 429, { 'Retry-After': '10' }); },
    onRetry: e => { assert.equal(e.delayMs, 10000); controller.abort(); },
  });
  await assert.rejects(client.execute('DB', preview(), {}, 10, controller.signal), { status: 499 });
  assert.equal(count, 1);
  await assert.rejects(client.execute('DB', preview(), {}, 10, controller.signal), { status: 499 });
  assert.equal(count, 1);
});

test('cancels the known Snowflake statement on caller abort and on the overall deadline', async () => {
  for (const mode of ['caller', 'deadline']) {
    const controller = new AbortController(); const paths: string[] = [];
    const client = new Snowflake(connection, async () => 'jwt', { pollMs: 1, queryTimeoutMs: mode === 'deadline' ? 40 : 1000, transport: async (input, init) => {
      const path = new URL(String(input)).pathname; paths.push(path);
      if (path.endsWith('/cancel')) {
        assert.equal(init?.method, 'POST'); assert.equal(init?.signal?.aborted, false);
        return json({ code: '000604', sqlState: '57014' });
      }
      if (paths.length === 2 && mode === 'caller') controller.abort();
      return json({ statementHandle: handle }, 202);
    } });
    await assert.rejects(client.execute('DB', preview(), {}, 10, controller.signal), { status: mode === 'caller' ? 499 : 504 });
    assert.equal(paths.at(-1), '/api/v2/statements/' + handle + '/cancel');
    assert.equal(paths.filter(path => path === '/api/v2/statements').length, 1);
  }
});

test('rejects an unconfigured database, invalid SQL and incomplete results', async () => {
  let count = 0;
  const client = new Snowflake(connection, async () => 'jwt', { transport: async () => { count++; return json({ ...table(), data: [] }); } });
  await assert.rejects(client.execute('OTHER', preview(), {}, 10), { status: 400 });
  await assert.rejects(client.execute('DB', preview('DROP TABLE t'), {}, 10), { status: 400 });
  await assert.rejects(client.execute('DB', preview(), {}, 2001), { status: 400 });
  assert.equal(count, 0);
  await assert.rejects(client.execute('DB', preview(), {}, 10), /неполный результат/);
});
