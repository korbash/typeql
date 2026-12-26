import type { SavedAddress, Result } from './wire.generated.ts';
import { objectAddress } from './address.ts';

export interface Entry { saved: SavedAddress; receiver: string | null; file: string | null }
export function metricPath(saved: SavedAddress, receiver?: string | null): string {
  const segments = [saved.namespace, saved.name];
  if (receiver) segments.push(receiver);
  if (segments.some(s => s === '.' || s === '..')) return objectAddress({saved});
  return '/metric/' + segments.map(encodeURIComponent).join('/');
}

export function projectLinks(entries: Entry[]) {
  const counts = new Map<string, number>();
  for (const {saved} of entries) if (saved.domain) {
    const path = metricPath(saved);
    counts.set(path, (counts.get(path) || 0) + 1);
  }
  return entries.map(({saved, receiver, file}) => {
    const name = saved.namespace + '.' + saved.name;
    const url = saved.domain
      ? metricPath(saved, counts.get(metricPath(saved))! > 1 ? receiver || '~' + saved.domain : null)
      : saved.name.includes('.') || saved.name === 'lua' ? objectAddress({saved}) : objectAddress({path:name});
    return {name, url, saved, receiver, file};
  });
}

export function resolveMetric(path: string, entries: Entry[]) {
  const parts = path.split('/').slice(2).map(decodeURIComponent);
  const [namespace, name, receiver] = parts;
  if (parts.length > 3 || parts.some(s => !s)) throw new Error('Некорректная ссылка на метрику');
  return entries.filter(item => item.saved.namespace === namespace && item.saved.name === name
    && item.saved.domain && (!receiver || receiver === item.receiver || receiver === '~' + item.saved.domain));
}

export function preference(key: string) {
  try { return localStorage.getItem('typeql.'+key); } catch { return null; }
}
export function remember(key: string, value: string) {
  try { localStorage.setItem('typeql.'+key,value); } catch { /* Tab state remains usable. */ }
}

export function cellText(value: unknown): string {
  return value == null ? 'NULL' : typeof value === 'object' ? JSON.stringify(value) : String(value);
}

export function resultWindow(result: Result, search: string, end: 'first'|'last', count: number) {
  const terms = search.trim().toLocaleUpperCase().split(/\s+/).filter(Boolean);
  const matches = !terms.length ? result.rows : result.rows.filter(row => {
    const text = row.map(cellText).join('\n').toLocaleUpperCase();
    return terms.every(term => text.includes(term));
  });
  const rows = end === 'last' ? matches.slice(-count) : matches.slice(0, count);
  return {...result, rows, rowCount:rows.length, matched:matches.length};
}

// Compare significant digits at the same decimal order. The exponent never
// determines an allocation (in particular, 1e-500 doesn't turn into zero).
interface Decimal {sign: number; order: bigint; digits: string}

function decimal(text: string): Decimal | undefined {
  const match = /^([+-]?)(\d*)(?:\.(\d*))?(?:[eE]([+-]?\d+))?$/.exec(text);
  if (!match || (!match[2] && !match[3])) return;
  const fraction = match[3] || '';
  const digits = (match[2] + fraction).replace(/^0+/, '');
  if (!digits) return {sign: 0, order: 0n, digits: ''};
  const order = BigInt(match[4] || 0) + BigInt(digits.length - fraction.length);
  let end = digits.length;
  while (digits[end - 1] === '0') end--;
  return {sign: match[1] === '-' ? -1 : 1, order, digits: digits.slice(0, end)};
}

function compareDecimals(x: Decimal, y: Decimal) {
  if (x.sign !== y.sign) return x.sign - y.sign;
  if (x.order !== y.order) return x.order < y.order ? -x.sign : x.sign;
  return x.digits === y.digits ? 0 : x.digits < y.digits ? -x.sign : x.sign;
}

export function compareNumbers(left: unknown, right: unknown): number {
  if (left == null || right == null) return Number(left != null) - Number(right != null);
  const a = String(left), b = String(right);
  const x = decimal(a), y = decimal(b);
  if (x && y) return compareDecimals(x, y);
  // Keep malformed cells after numbers, with a deterministic order of their own.
  return x ? -1 : y ? 1 : a === b ? 0 : a < b ? -1 : 1;
}

export function chartable(value: unknown) {
  if (value === null) return true;
  if (typeof value !== 'number' && typeof value !== 'string') return false;
  const n = Number(value);
  if (!Number.isFinite(n) || (Number.isInteger(n) && !Number.isSafeInteger(n))) return false;
  return typeof value === 'number' || compareNumbers(value, n) === 0;
}
