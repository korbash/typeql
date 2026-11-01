import {captureAccess} from './access';
import { Injectable } from '@angular/core';

export type {Parameter, Preview, Database, CatalogItem, Column, Result} from '../../shared/wire.generated';

@Injectable({ providedIn: 'root' })
export class Api {
  private token = captureAccess();
  async request<T>(path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
    for (;;) {
      const response = await fetch('/api' + path, {
        method: body === undefined ? 'GET' : 'POST', signal,
        headers: { ...(body === undefined ? {} : {'Content-Type':'application/json'}), 'X-TypeQL-Token':this.token },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
      const data = await response.json();
      if (!response.ok) throw new Error(data.error || `Ошибка ${response.status}`);
      if (response.status !== 202 || data?.freshness?.state !== 'preparing') return data;
      // Keep the current loading state until the requested publication exists.
      await new Promise<void>((resolve, reject) => {
        const abort = () => { clearTimeout(timer); signal?.removeEventListener('abort', abort); reject(new DOMException('Запрос отменён', 'AbortError')); };
        const timer = setTimeout(() => { signal?.removeEventListener('abort', abort); resolve(); }, 200);
        signal?.addEventListener('abort', abort, {once:true});
        if (signal?.aborted) abort();
      });
    }
  }
  async session() {
    const session = await this.request<{ token: string; defaultDatabaseId: string | null }>('/session');
    this.token = session.token;
    return session;
  }
}
