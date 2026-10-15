// Compatibility oracle for development tests only; Explorer runs in Rust.
import { ApiError } from './query.ts';

interface Work<T> {
  controller: AbortController;
  promise: Promise<T>;
  users: number;
  started: boolean;
}

/** Share concurrent work, not results. A cancelled subscriber cannot cancel others. */
export class InFlight<T> {
  private cancelUnused:boolean|'queued';
  // Queued work may be discarded until its owner explicitly starts execution.
  constructor(cancelUnused:boolean|'queued'=true) {this.cancelUnused=cancelUnused;}
  private active = new Map<string, Work<T>>();
  run(key: string, signal: AbortSignal, execute: (signal: AbortSignal, start: () => void) => Promise<T>): Promise<T> {
    const cancelled = () => new ApiError(499, 'Запрос отменён');
    if (signal.aborted) return Promise.reject(cancelled());
    let work = this.active.get(key);
    if (!work) {
      const controller = new AbortController();
      work = { controller, users: 0, started: false, promise: Promise.resolve().then(() => {
        if(controller.signal.aborted) throw cancelled();
        return execute(controller.signal, () => {
          if(controller.signal.aborted) throw cancelled();
          current.started=true;
        });
      }) };
      this.active.set(key, work);
      const current = work;
      const clear = () => { if (this.active.get(key) === current) this.active.delete(key); };
      void work.promise.then(clear, clear);
    }
    const current = work;
    current.users++;
    return new Promise<T>((resolve, reject) => {
      let settled = false;
      const finish = (result: () => void) => {
        if (settled) return;
        settled = true;
        signal.removeEventListener('abort', abort);
        current.users--;
        result();
      };
      const abort = () => finish(() => {
        reject(cancelled());
        if (!current.users && (this.cancelUnused===true || (this.cancelUnused==='queued' && !current.started))) {
          if (this.active.get(key) === current) this.active.delete(key);
          current.controller.abort();
        }
      });
      signal.addEventListener('abort', abort, { once: true });
      void current.promise.then(value => finish(() => resolve(value)), error => finish(() => reject(error)));
    });
  }
}
