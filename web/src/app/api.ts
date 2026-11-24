import {captureAccess} from './access';
import { Injectable } from '@angular/core';
import type {ApiSession} from '../../shared/wire.generated';
export type {Parameter, Preview, Database, Column, Result} from '../../shared/wire.generated';
@Injectable({ providedIn: 'root' })
export class Api {
  private token = captureAccess();
  async request<T>(path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
    const response = await fetch('/api' + path, {
      method: body === undefined ? 'GET' : 'POST', signal,
      headers: { ...(body === undefined ? {} : {'Content-Type':'application/json'}), 'X-TypeQL-Token':this.token },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const data = await response.json();
    if (!response.ok) throw new Error(data.error || 'Ошибка '+response.status);
    return data;
  }
  async session() {
    const session = await this.request<ApiSession>('/session');
    this.token = session.token;
    return session;
  }
}
