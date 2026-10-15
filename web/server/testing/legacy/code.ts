import { readFile, realpath } from 'node:fs/promises';
import { resolve, relative, sep } from 'node:path';
import { pathToFileURL, fileURLToPath } from 'node:url';
import { spawn, execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { ApiError } from './query.ts';
import { InFlight } from './in-flight.ts';
import type { Locator } from '../../../shared/address.ts';

const exec = promisify(execFile);
// One warm native LSP, with serialized requests and current editor buffers.
export class CodeWorkspace {
  private child?: ReturnType<typeof spawn>;
  private bytes = Buffer.alloc(0);
  private sequence = 0;
  private pending = new Map<number, { resolve: (value: any) => void; reject: (error: Error) => void; timer: ReturnType<typeof setTimeout> }>();
  private documents = new Map<string, string>();
  private queue: Promise<unknown> = Promise.resolve();
  private queued = 0;
  private closed = false;
  private workspaceRequests = new InFlight<unknown>('queued');
  private codeRequests = new InFlight<unknown>('queued');
  baseUrl?:string;
  private root: string;
  private locator?:Locator;
  constructor(root: string) { this.root=root; }
  async buffers(locator?:Locator):Promise<Record<string,string>> {
    if(!locator?.provider)return {};
    if(!/^http:\/\/127\.0\.0\.1:[1-9]\d{0,4}\/[a-f0-9]{64}$/.test(locator.provider))throw new ApiError(400,'Некорректный контекст редактора');
    let data:any;
    try {
      const response=await fetch(locator.provider,{signal:AbortSignal.timeout(3000),redirect:'error'});
      if(!response.ok)throw Error('Editor unavailable');
      const text=await response.text();if(Buffer.byteLength(text)>8*1024*1024)throw Error('Too many editor buffers');
      data=JSON.parse(text);
    } catch {throw new ApiError(409,'Контекст редактора закрыт или недоступен. Создайте ссылку заново из редактора.');}
    if(resolve(data.root)!==resolve(this.root) || !Array.isArray(data.buffers) || data.buffers.length>64)throw new ApiError(403,'Контекст принадлежит другому проекту');
    const result:Record<string,string>={};
    for(const buffer of data.buffers) {
      if(typeof buffer.source!=='string' || Buffer.byteLength(buffer.source)>1024*1024)throw new ApiError(413,'Слишком большой буфер редактора');
      result[await this.path(buffer.uri)]=buffer.source;
    }
    return result;
  }
  private async path(value: unknown) {
    if (typeof value !== 'string' || !value.endsWith('.lua') || value.includes('\0')) throw new ApiError(400, 'Выберите Lua-файл проекта');
    const candidate = resolve(this.root, value.startsWith('file://')?fileURLToPath(value):value);
    const inside = (path: string) => path.startsWith(resolve(this.root) + sep);
    if (!inside(candidate) || candidate.includes(sep + 'node_modules' + sep)) throw new ApiError(403, 'Файл находится вне проекта');
    let canonical: string;
    try { canonical = await realpath(candidate); } catch { throw new ApiError(404, 'Файл не найден'); }
    if (!inside(canonical)) throw new ApiError(403, 'Файл находится вне проекта');
    return canonical;
  }
  async list() {
    const { stdout } = await exec('rg', ['--files', '-g', '*.lua', '-g', '!node_modules/**', '-g', '!web/node_modules/**'], { cwd: this.root, maxBuffer: 1024 * 1024 });
    return stdout.split('\n').filter(Boolean).sort();
  }
  async file(value: unknown, locator?:Locator) {
    const path=await this.path(value),buffers=await this.buffers(locator);
    const source=buffers[path] ?? await readFile(path,'utf8');
    if(Buffer.byteLength(source)>1024*1024)throw new ApiError(413,'Файл слишком велик для просмотра');
    return {path:relative(this.root,path),source,saved:false};
  }
  private send(method: string, params: unknown, id?: number) {
    const bytes = Buffer.from(JSON.stringify({ jsonrpc: '2.0', method, params, ...(id ? { id } : {}) }));
    this.child!.stdin!.write(`Content-Length: ${bytes.length}\r\n\r\n`); this.child!.stdin!.write(bytes);
  }
  private rpc(method:string,params:unknown,signal?:AbortSignal,timeoutMs=60000) {
    return new Promise<any>((resolve,reject)=>{
      if(signal?.aborted){reject(new ApiError(499,'Запрос отменён'));return;}
      const id=++this.sequence;
      // Subscribers detach through InFlight; internal work stays serialized.
      const timer=setTimeout(()=>this.stop(new ApiError(504,'LSP не успел ответить. Повторите запрос.')),timeoutMs);
      this.pending.set(id,{resolve:value=>{clearTimeout(timer);resolve(value);},reject:error=>{clearTimeout(timer);reject(error);},timer});
      this.send(method,params,id);
    });
  }
  private async start(signal?: AbortSignal) {
    if(this.closed || signal?.aborted) throw new ApiError(499, 'Запрос отменён');
    if (this.child) return;
    const child = spawn(process.env.TYPEQL_LSP_BIN || resolve(this.root, JSON.parse(await readFile(resolve(this.root, 'typeql.json'), 'utf8')).library || '.', 'lsp/target/release/typeql-lsp'), ['--stdio'], {
      detached: process.platform !== 'win32', cwd: this.root, env: { ...process.env, PWD: resolve(this.root), TYPEQL_ROOT: this.root, TYPEQL_EXPLORER_AUTOSTART: '0', TYPEQL_EDITOR_BRIDGE:'1', TYPEQL_EXPLORER_URL:this.baseUrl || process.env.TYPEQL_EXPLORER_URL || 'http://localhost:4310' }, stdio: ['pipe', 'pipe', 'pipe'],
    });
    this.child = child; this.bytes = Buffer.alloc(0);
    child.stderr!.on('data', () => {});
    child.stdin!.on('error', () => { if (this.child === child) this.stop(new ApiError(503, 'Соединение с LSP закрыто')); });
    child.once('error', () => { if(this.child===child) this.stop(new ApiError(503, 'TypeQL LSP не запущен. Выполните make zed-check.')); });
    child.once('exit', () => { if (this.child === child) this.stop(new ApiError(503, 'TypeQL LSP завершился')); });
    child.stdout!.on('data', (bytes: Buffer) => {
      if(this.child!==child) return;
      this.bytes = Buffer.concat([this.bytes, bytes]);
      while (true) {
        const end = this.bytes.indexOf('\r\n\r\n'); if (end < 0) break;
        const length = Number(this.bytes.subarray(0, end).toString().match(/Content-Length: (\d+)/i)?.[1]);
        if (!Number.isSafeInteger(length) || length > 32 * 1024 * 1024) { this.stop(new ApiError(502, 'Некорректный ответ LSP')); return; }
        if (this.bytes.length < end + 4 + length) break;
        const body = this.bytes.subarray(end + 4, end + 4 + length); this.bytes = this.bytes.subarray(end + 4 + length);
        try {
          const message = JSON.parse(body.toString()), pending = this.pending.get(message.id);
          if (pending) { clearTimeout(pending.timer); this.pending.delete(message.id); message.error ? pending.reject(new ApiError(422, message.error.message)) : pending.resolve(message.result); }
        } catch { this.stop(new ApiError(502, 'Некорректный JSON LSP')); return; }
      }
    });
    await this.rpc('initialize', { rootUri: pathToFileURL(this.root).href, capabilities: {} }, signal);
    this.send('initialized', {});
  }
  stop(error = new ApiError(503, 'LSP остановлен')) {
    const child = this.child; this.child = undefined;
    if(child?.pid) {
      try { if(process.platform !== 'win32') process.kill(-child.pid, 'SIGTERM'); else child.kill(); }
      catch { child.kill(); }
    }
    for (const p of this.pending.values()) { clearTimeout(p.timer); p.reject(error); }
    this.pending.clear(); this.documents.clear();
  }
  close() { this.closed=true; this.stop(); }
  private enqueue<T>(signal: AbortSignal, action: () => Promise<T>, start: () => void): Promise<T> {
    if(this.closed || signal.aborted) return Promise.reject(new ApiError(499, 'Запрос отменён'));
    if(this.queued >= 64) return Promise.reject(new ApiError(429, 'LSP занят. Повторите запрос.'));
    this.queued++;
    let counted=true;
    const release=()=>{if(counted){counted=false;this.queued--;}};
    signal.addEventListener('abort',release,{once:true});
    const result=this.queue.then(async()=>{
      if(this.closed || signal.aborted) throw new ApiError(499, 'Запрос отменён');
      start();
      return action();
    });
    this.queue=result.catch(()=>{});
    return result.finally(()=>{signal.removeEventListener('abort',release);release();});
  }
  // Only simultaneous requests share work. No completed response is retained.
  explore(args: string[], signal: AbortSignal, locator?:Locator|null): Promise<any> {
    return this.workspaceRequests.run(JSON.stringify([args,locator]), signal, (shared,start) => this.enqueue(shared, async()=>{
      if(locator!==undefined)this.locator=locator || undefined;
      const buffers=await this.buffers(this.locator);
      await this.start(shared);
      const provider=this.locator?.provider;
      const result=await this.rpc('typeql/explorer', {args,buffers:Object.entries(buffers).map(([path,source])=>({uri:pathToFileURL(path).href,source}))}, shared,args[0]==='--warmup'?120000:60000);
      if(result && typeof result==='object')Object.defineProperty(result,'_editorProvider',{value:provider});
      return result;
    },start));
  }
  async request(input: any, signal: AbortSignal) {
    if (!['hover', 'completion', 'definition'].includes(input.operation)) throw new ApiError(400, 'Неизвестная операция LSP');
    const file = await this.file(input.path, input.locator);
    const source = input.source ?? file.source;
    if (typeof source !== 'string' || source.length > 1024 * 1024) throw new ApiError(400, 'Некорректный буфер Lua');
    const position = input.position;
    const lines = source.split('\n');
    if (!Number.isInteger(position?.line) || !Number.isInteger(position?.character) || position.line < 0 || position.line >= lines.length || position.character < 0 || position.character > lines[position.line].length) throw new ApiError(400, 'Некорректная позиция в файле');
    if (input.snippet) {
      const { code, line } = input.snippet;
      if (typeof code !== 'string' || !Number.isInteger(line) || line < 1 || lines.slice(line - 1, line - 1 + code.split('\n').length).join('\n') !== code) throw new ApiError(409, 'Фрагмент отличается от файла. Откройте полный файл для актуальных подсказок.');
    }
    const overlays = new Map<string, string>();
    for(const [path,text] of Object.entries(await this.buffers(input.locator)))overlays.set(path,text);
    if (input.buffers !== undefined) {
      if (!input.buffers || typeof input.buffers !== 'object' || Array.isArray(input.buffers) || Object.keys(input.buffers).length > 64) throw new ApiError(400, 'Некорректные буферы редактора');
      for (const [name, text] of Object.entries(input.buffers)) {
        if (typeof text !== 'string' || text.length > 1024 * 1024) throw new ApiError(400, 'Некорректный буфер Lua');
        overlays.set(await this.path(name), text);
      }
    }
    overlays.set(resolve(this.root, file.path), source);
    return this.codeRequests.run(JSON.stringify([input.operation,file.path,[...overlays],position]),signal,(shared,start)=>this.enqueue(shared, async () => {
      // Disk dependencies are checked by the native server on every request.
      await this.start(shared);
      for (const uri of this.documents.keys()) if (![...overlays.keys()].some(path => pathToFileURL(path).href === uri)) { this.send('textDocument/didClose', { textDocument: { uri } }); this.documents.delete(uri); }
      for (const [path, text] of overlays) {
        const uri = pathToFileURL(path).href;
        if (this.documents.get(uri) === text) continue;
        if (this.documents.has(uri)) this.send('textDocument/didClose', { textDocument: { uri } });
        this.send('textDocument/didOpen', { textDocument: { uri, text, version: ++this.sequence, languageId: 'lua' } }); this.documents.set(uri, text);
      }
      return this.rpc('textDocument/' + input.operation, { textDocument: { uri: pathToFileURL(resolve(this.root, file.path)).href }, position, editorProvider:source===file.source?input.locator?.provider:undefined }, shared);
    },start));
  }
}
