import type { Inspection, Configuration, Grouping, NamespaceExport } from '../../shared/inspection';
import { Injectable } from '@angular/core';

export interface Parameter { name: string; value_type: string; role: string; description?: string; encoding?: string }
export interface Preview { generation: string; selector:import('../../shared/address').Selector; title: string; dialect: string; sql: string; parameters: Parameter[]; inspection?: Inspection; grouping?: Grouping; configuration?: Configuration; documentationOnly?: boolean }
export interface Database { id: string; name: string; engine: string }
export interface CatalogItem { exports?: NamespaceExport[]; name: string; title: string; group: string; sourcePath: string; callable?: boolean }
export interface Column { name: string; displayName: string; type: string }
export interface Result { columns: Column[]; rows: unknown[][]; rowCount: number; truncated: boolean; elapsedMs: number | null; database: string; executedSql: string }

@Injectable({ providedIn: 'root' })
export class Api {
  private token = '';
  async request<T>(path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
    const response = await fetch('/api' + path, {
      method: body === undefined ? 'GET' : 'POST', signal,
      headers: body === undefined ? {} : { 'Content-Type': 'application/json', 'X-TypeQL-Token': this.token },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const data = await response.json();
    if (!response.ok) throw new Error(data.error || `Ошибка ${response.status}`);
    return data;
  }
  async session() {
    const session = await this.request<{ token: string; defaultDatabaseId: string | null }>('/session');
    this.token = session.token;
    return session;
  }
}
