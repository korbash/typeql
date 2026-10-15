import test from 'node:test';
import assert from 'node:assert/strict';
import { bindSql } from './testing/legacy/query.ts';
import type { Preview } from './testing/legacy/query.ts';

const preview = (sql: string, parameters: Preview['parameters'] = []): Preview => ({ version: 1, title: 'Test', dialect: 'snowflake', sql, parameters });

test('binds only SQL placeholders, preserving quoted SQL, comments and casts', () => {
  const input = preview(`SELECT :name, ':name', "a:name", $$:name$$, 1::NUMBER -- :name\n/* :name */`, [{ name: 'name', value_type: 'String', role: 'value' }]);
  assert.equal(bindSql(input, { name: "O'Reilly\\value' OR 1=1 --" }), `SELECT 'O''Reilly\\\\value'' OR 1=1 --', ':name', "a:name", $$:name$$, 1::NUMBER -- :name\n/* :name */`);
});
test('validates numeric, boolean, date and set parameters before sending to Snowflake', () => {
  const input = preview('SELECT :amount, :enabled, :day, :users', [
    { name: 'amount', value_type: 'Number', role: 'value' },
    { name: 'enabled', value_type: 'Boolean', role: 'value' },
    { name: 'day', value_type: 'DateTime', role: 'range_start' },
    { name: 'users', value_type: 'User', role: 'set', encoding: 'json_array' },
  ]);
  const values = { amount: '1.25', enabled: false, day: '2026-09-01', users: '["u1",null]' };
  assert.equal(bindSql(input, values), `SELECT 1.25, FALSE, CAST('2026-09-01' AS TIMESTAMP_TZ), '["u1",null]'`);
  for (const amount of ['NaN', 'Infinity', '0); DROP TABLE x', '', '   ', {}, true]) assert.throws(() => bindSql(input, { ...values, amount }));
  assert.throws(() => bindSql(input, { ...values, users: '{}' }));
  assert.throws(() => bindSql(input, { ...values, day: 'not-a-date' }));
  assert.throws(() => bindSql(input, { ...values, enabled: 'yes' }));
  assert.throws(() => bindSql(preview('SELECT :missing'), {}));
});

