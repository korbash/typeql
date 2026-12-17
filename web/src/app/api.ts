import {apiRequest,setAccess} from './access';
import { Injectable } from '@angular/core';
import type {ApiSession} from '../../shared/wire.generated';
export type {Parameter, Preview, Database, Column, Result} from '../../shared/wire.generated';
@Injectable({ providedIn: 'root' })
export class Api {
  request<T>(path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
    return apiRequest<T>(path, body, signal);
  }
  async session() {
    const session = await this.request<ApiSession>('/session');
    setAccess(session.token);
    return session;
  }
}
