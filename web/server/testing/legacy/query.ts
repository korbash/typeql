import type { Inspection, Configuration, Grouping } from '../../../shared/inspection.ts';
export interface Parameter {
  name: string; value_type: string; role: string; description?: string; encoding?: string;
}
export interface Preview {
  generation?: string; version: number; title: string; dialect: string; sql: string; parameters: Parameter[]; inspection?: Inspection; grouping?: Grouping; configuration?: Configuration; documentationOnly?: boolean;
}
export interface Database { id: string; name: string; engine: string }

export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) { super(message); this.status = status; }
}

export interface QueryResult {
  columns: { name: string; displayName: string; type: string }[];
  rows: unknown[][]; truncated: boolean; rowCount: number; elapsedMs: number;
  database: string; executedSql: string;
}
export interface QueryBackend {
  databases(signal?: AbortSignal): Promise<Database[]>;
  execute(database: string, preview: Preview, parameters: Record<string, unknown>, limit: number, signal?: AbortSignal): Promise<QueryResult>;
}

// Replace placeholders only in SQL code, never inside strings, identifiers or
// comments. Parameters remain server-side typed literals, not string fragments.
export function bindSql(preview: Preview, values: Record<string, unknown>): string {
  const parameters = new Map(preview.parameters.map(p => [p.name, p]));
  const used = new Set<string>();
  const quote = (v: string) => "'" + v.replaceAll('\\', '\\\\').replaceAll("'", "''") + "'";
  const literal = (parameter: Parameter, value: unknown): string => {
    if (value === undefined || value === null || value === '') throw new ApiError(400, `Заполните параметр ${parameter.name}`);
    if (parameter.encoding === 'json_array') {
      let array: unknown;
      try { array = typeof value === 'string' ? JSON.parse(value) : value; } catch { /* validated below */ }
      if (!Array.isArray(array) || array.some(v => !['string', 'number', 'boolean'].includes(typeof v) && v !== null)) {
        throw new ApiError(400, `${parameter.name}: ожидается JSON-массив значений`);
      }
      return quote(JSON.stringify(array));
    }
    if (parameter.value_type === 'Number') {
      if (!['number', 'string'].includes(typeof value) || !/^[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?$/i.test(String(value)) || !Number.isFinite(Number(value))) {
        throw new ApiError(400, `${parameter.name}: ожидается конечное число`);
      }
      return String(Number(value));
    }
    if (parameter.value_type === 'Boolean') {
      if (value === true || value === 'true') return 'TRUE';
      if (value === false || value === 'false') return 'FALSE';
      throw new ApiError(400, `${parameter.name}: ожидается true или false`);
    }
    if (typeof value !== 'string') throw new ApiError(400, `${parameter.name}: ожидается строка`);
    if (parameter.value_type === 'Date' || parameter.value_type === 'DateTime') {
      if (!/^\d{4}-\d{2}-\d{2}(?:T[\d:.]+(?:Z|[+-]\d{2}:\d{2})?)?$/.test(value) || !Number.isFinite(Date.parse(value))) {
        throw new ApiError(400, `${parameter.name}: ожидается ISO-дата`);
      }
      return `CAST(${quote(value)} AS ${parameter.value_type === 'Date' ? 'DATE' : 'TIMESTAMP_TZ'})`;
    }
    return quote(value);
  };
  const sql = preview.sql;
  let result = '', i = 0;
  while (i < sql.length) {
    const start = i;
    if (sql[i] === "'" || sql[i] === '"') {
      const delimiter = sql[i++];
      while (i < sql.length) {
        if (sql[i] === '\\' && delimiter === "'") { i += 2; continue; }
        if (sql[i++] === delimiter) {
          if (sql[i] === delimiter) { i++; continue; }
          break;
        }
      }
    } else if (sql.startsWith('--', i)) {
      i = sql.indexOf('\n', i); if (i < 0) i = sql.length;
    } else if (sql.startsWith('/*', i)) {
      const end = sql.indexOf('*/', i + 2); i = end < 0 ? sql.length : end + 2;
    } else if (sql.startsWith('$$', i)) {
      const end = sql.indexOf('$$', i + 2); i = end < 0 ? sql.length : end + 2;
    } else if (sql[i] === ':' && sql[i - 1] !== ':') {
      const match = sql.slice(i + 1).match(/^[A-Za-z_][A-Za-z0-9_]*/);
      if (match) {
        const parameter = parameters.get(match[0]);
        if (!parameter) throw new ApiError(400, `Неизвестный параметр ${match[0]}`);
        result += literal(parameter, values[match[0]]);
        used.add(match[0]); i += match[0].length + 1; continue;
      }
      i++;
    } else i++;
    result += sql.slice(start, i);
  }
  for (const name of parameters.keys()) if (!used.has(name)) throw new ApiError(400, `Параметр ${name} отсутствует в SQL`);
  return result;
}
