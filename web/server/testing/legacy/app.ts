import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { randomBytes } from 'node:crypto';
import { resolve, extname, sep } from 'node:path';
import { ApiError } from './query.ts';
import type { QueryBackend, Preview, Database } from './query.ts';
import { selectorFromUrl, objectAddress } from '../../../shared/address.ts';
import type { Selector } from '../../../shared/address.ts';
import { CodeWorkspace } from './code.ts';
import { workspaceIdentity } from './settings.ts';
import { serviceRevision } from './freshness.ts';

export interface AppOptions {
  root: string; staticDir: string;
  backend: QueryBackend;
  databaseId?: string;
  onStop?: () => void;
}

export function createApp(options: AppOptions) {
  const revision = serviceRevision(options.root);
  const workspace = workspaceIdentity(options.root);
  const token = randomBytes(32).toString('hex');
  let databaseCache: Database[] | undefined;
  let active = 0;
  const databases = async (signal?: AbortSignal) => databaseCache ??= await options.backend.databases(signal);
  const validPath = (name: unknown): name is string => typeof name === 'string' && name.length <= 1000
    && /^(queries|dimensions|metrics|base|tables|types|namespaces)\.[A-Za-z_][\w]*(\.[A-Za-z_][\w]*)*$/.test(name);
  const code = new CodeWorkspace(options.root);
  const validateSelector=(selector:Selector):Selector=>{
    if(!selector || typeof selector!=='object' || (!selector.path && !selector.locator))throw new ApiError(400,'Выберите объект Explorer');
    if(selector.path && (!validPath(selector.path) || selector.locator))throw new ApiError(400,'Некорректный путь модели или метрики');
    if(selector.arguments!==undefined && (!selector.arguments || typeof selector.arguments!=='object' || Array.isArray(selector.arguments)))throw new ApiError(400,'Аргументы вызова должны быть объектом');
    const l=selector.locator;
    if(l && (typeof l.uri!=='string' || l.uri.length>4000 || !l.uri.startsWith('file://') || !/^[a-f0-9]{16}$/.test(l.anchor) || !Number.isInteger(l.position?.line) || !Number.isInteger(l.position?.character) || l.position.line<0 || l.position.character<0))throw new ApiError(400,'Некорректная ссылка на выражение');
    if(selector.dimension && !['result','domain'].includes(selector.dimension))throw new ApiError(400,'Некорректная размерность');
    if(selector.component && !/^[1-9]\d*(\.[1-9]\d*)*$/.test(selector.component))throw new ApiError(400,'Некорректный компонент множества');
    if(selector.reference && !/^dimension\d+$/.test(selector.reference))throw new ApiError(400,'Некорректная ссылка на тип');
    if(selector.member && !/^[A-Za-z_][\w]*$/.test(selector.member))throw new ApiError(400,'Некорректная метрика');
    return selector;
  };
  const server = createServer(async (req, res) => {
    const controller = new AbortController();
    const decorate=(value:any):any=>{
      const provider=value._editorProvider;
      if(value.document && typeof value.version==='string')value.document.generation=value.version;
      const visit=(node:any)=>{
        if(!node || typeof node!=='object')return;
        for(const [key,item] of Object.entries(node)) {
          if(key==='url' && typeof item==='string' && /^\/(m|e)\//.test(item)) {
            const address=new URL(item,'http://localhost');if(provider && item.startsWith('/m/'))address.searchParams.set('editor',provider);
            if(typeof value.version==='string' && ['ref','component','dimension'].some(key=>address.searchParams.has(key)))address.searchParams.set('generation',value.version);node[key]=address.pathname+address.search;
          }else if(item && typeof item==='object')visit(item);
        }
      };visit(value);return value;
    };
    const lua=async(...args:string[])=>decorate(await code.explore(args,controller.signal));
    res.on('close', () => { if (!res.writableEnded) controller.abort(); });
    const reply = (status: number, value: unknown) => {
      if (res.destroyed) return;
      res.writeHead(status, { 'Content-Type': 'application/json; charset=utf-8' });
      res.end(JSON.stringify(value));
    };
    res.setHeader('Cache-Control', 'no-store');
    res.setHeader('X-Content-Type-Options', 'nosniff');
    res.setHeader('Referrer-Policy', 'no-referrer');
    res.setHeader('X-Frame-Options', 'DENY');
    try {
      const host = req.headers.host || '';
      if (!/^(localhost|127\.0\.0\.1)(:\d+)?$/.test(host)) throw new ApiError(403, 'Локальный интерфейс доступен только через localhost');
      const url = new URL(req.url || '/', 'http://' + host);
      if (req.method === 'GET' && url.pathname === '/api/health') {
        reply(200, { service: 'typeql-explorer', workspace, revision, pid: process.pid }); return;
      }
      if (req.method === 'POST') {
        const origin = req.headers.origin;
        if (origin && ![ 'http://' + host, 'http://localhost:4200', 'http://127.0.0.1:4200' ].includes(origin)) {
          throw new ApiError(403, 'Недопустимый источник запроса');
        }
        if (req.headers['x-typeql-token'] !== token) throw new ApiError(403, 'Обновите страницу перед выполнением запроса');
        if (!req.headers['content-type']?.startsWith('application/json')) throw new ApiError(415, 'Ожидается JSON');
      }
      const body = async () => {
        let data = '';
        for await (const chunk of req) {
          data += chunk;
          if (data.length > (url.pathname === "/api/code/lsp" ? 1200000 : 65536)) throw new ApiError(413, 'Слишком большой запрос');
        }
        try {
          const value = JSON.parse(data);
          if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('object required');
          return value;
        } catch { throw new ApiError(400, 'Ожидается JSON object'); }
      };
      if (req.method === 'POST' && url.pathname === '/api/service/stop' && options.onStop) {
        const input = await body();
        if (input.workspace !== workspace || input.revision !== revision || input.pid !== process.pid) throw new ApiError(409, 'Версия веб-сервера уже изменилась');
        res.once('finish', () => setImmediate(options.onStop!));
        reply(202, { stopping: true }); return;
      }
      if (req.method === 'GET' && url.pathname === '/api/session') {
        reply(200, { token, defaultDatabaseId: options.databaseId ?? null }); return;
      }
      if (req.method === 'GET' && url.pathname === '/api/code/files') { reply(200, await code.list()); return; }
      if (req.method === 'GET' && url.pathname === '/api/code/file') { reply(200, await code.file(url.searchParams.get('path'), url.searchParams.get('context') ? selectorFromUrl('/e/'+url.searchParams.get('context')).locator : undefined)); return; }
      if (req.method === 'POST' && url.pathname === '/api/code/lsp') { reply(200, await code.request(await body(), controller.signal)); return; }
      if (req.method === 'GET' && url.pathname === '/api/databases') { reply(200, await databases(controller.signal)); return; }
      if (req.method === 'GET' && url.pathname === '/api/catalog') {
        // The schema may change while the explorer server stays running.
        reply(200, await lua('--catalog')); return;
      }
      if (req.method === 'GET' && url.pathname === '/api/namespaces') {
        reply(200, await lua('--namespaces')); return;
      }
      if (req.method === 'GET' && url.pathname === '/api/explorer/resource') {
        reply(200, await lua('--explorer', JSON.stringify({method:'resource', knownVersion:url.searchParams.get('version'),knownNavigation:url.searchParams.get('navigation'),order:url.searchParams.get('order')?JSON.parse(url.searchParams.get('order')!):undefined}))); return;
      }
      if(req.method==='POST' && url.pathname==='/api/explorer/navigation') {
        const input=await body();reply(200,await lua('--explorer',JSON.stringify({method:'navigation',order:input.order || []})));return;
      }
      if (req.method === 'POST' && url.pathname === '/api/explorer/open') {
        const input=await body();
        const selector=validateSelector(input.selector);
        reply(200,decorate(await code.explore(['--explorer',JSON.stringify({method:'open',selector,objectUrl:selector.locator || selector.arguments!==undefined?objectAddress({...selector,provider:undefined,reference:undefined,member:undefined,dimension:undefined,component:undefined}):'',documentUrl:input.documentUrl,options:input.options,knownVersion:input.knownVersion,knownNavigation:input.knownNavigation,compact:input.compact,reference:selector.dimension || selector.component ? undefined : selector.reference})],controller.signal,selector.locator || (selector.provider?{provider:selector.provider} as any:null)))); return;
      }
      if (req.method === 'POST' && url.pathname === '/api/explorer/view') {
        const input=await body();
        reply(200,await lua('--explorer',JSON.stringify({method:'view',session:input.session,version:input.version,knownScope:input.knownScope,dictionaryId:input.dictionaryId,knownRows:input.knownRows,knownNavigation:input.knownNavigation,compact:input.compact,options:input.options}))); return;
      }
      if (req.method === 'GET' && url.pathname === '/api/graph') {
        reply(200, await lua('--graph')); return;
      }
      if (req.method === 'GET' && url.pathname === '/api/inspect') {
        const path = url.searchParams.get('path');
        if (!validPath(path)) throw new ApiError(400, 'Некорректный путь модели или метрики');
        const dimension = url.searchParams.get('dimension');
        if (dimension && dimension !== 'result' && dimension !== 'domain') throw new ApiError(400, 'Некорректная размерность');
        const component = url.searchParams.get('component');
        if (component && (component.length > 128 || !/^[1-9]\d*(\.[1-9]\d*)*$/.test(component))) throw new ApiError(400, 'Некорректный компонент множества');
        reply(200, await lua(path, '--inspect', dimension || '', component || '')); return;
      }
      if(url.pathname.startsWith('/api/previews/'))throw new ApiError(410,'Сохранённые ссылки больше не поддерживаются. Откройте актуальную модель из каталога или создайте ссылку в редакторе.');
      if(req.method==='POST' && ['/api/compile','/api/execute'].includes(url.pathname)) {
        const input=await body();
        if('filters' in input)throw new ApiError(400,'Поддерживаются только аргументы функции');
        const selector=validateSelector(input.selector || {path:input.name});
        const preview:Preview=await code.explore(['--compile',JSON.stringify({selector,arguments:input.arguments})],controller.signal,selector.locator || (selector.provider?{provider:selector.provider} as any:null));
        if(url.pathname==='/api/compile') {const args=preview.configuration?.signature?.kind==='function'?preview.configuration.arguments:input.arguments || selector.arguments;reply(200,{...preview,selector:{...selector,arguments:args},url:objectAddress({...selector,arguments:args})});return;}
        if(input.generation!==preview.generation)throw new ApiError(409,'Модель изменилась. Скомпилируйте запрос заново перед выполнением.');
        const available=await databases(controller.signal);
        if(controller.signal.aborted)throw new ApiError(499,'Запрос отменён');
        const database=input.database ?? options.databaseId ?? (available.length===1?available[0].id:undefined);
        if(!available.some(d=>d.id===database))throw new ApiError(400,'Выберите доступную Snowflake-базу');
        const limit=input.limit ?? 500;
        if(!Number.isInteger(limit)||limit<1||limit>2000)throw new ApiError(400,'Лимит должен быть от 1 до 2000 строк');
        if(!input.parameters || typeof input.parameters!=='object' || Array.isArray(input.parameters))throw new ApiError(400,'Ожидаются значения параметров');
        if(active>=3)throw new ApiError(429,'Уже выполняются три запроса. Дождитесь результата.');
        active++;
        try {reply(200,await options.backend.execute(database,preview,input.parameters,limit,controller.signal));}finally{active--;}
        return;
      }
      if (url.pathname.startsWith('/api/')) throw new ApiError(404, 'API route не найден');
      if (url.pathname === '/favicon.ico' && req.method === 'GET') { res.writeHead(204); res.end(); return; }
      if (req.method !== 'GET') throw new ApiError(405, 'Метод не поддерживается');
      const path = url.pathname === '/' || url.pathname === '/code' || (/^\/q\/[a-f0-9]{64}$/.test(url.pathname) || /^\/(?:m|e)\/[^/]+$/.test(url.pathname)) ? '/index.html' : decodeURIComponent(url.pathname);
      const file = resolve(options.staticDir, '.' + path);
      if (!file.startsWith(resolve(options.staticDir) + sep)) throw new ApiError(403, 'Недопустимый путь');
      let content: Buffer;
      try { content = await readFile(file); } catch { throw new ApiError(404, 'Интерфейс не собран. Выполните npm run build в web/.'); }
      const mime: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.woff2': 'font/woff2' };
      res.writeHead(200, { 'Content-Type': (mime[extname(file)] || 'application/octet-stream') + '; charset=utf-8' }); res.end(content);
    } catch (error) {
      reply(error instanceof ApiError ? error.status : 500, { error: error instanceof ApiError ? error.message : 'Не удалось обработать запрос' });
    }
  });
  server.once('listening', () => { code.baseUrl='http://localhost:'+ (server.address() as {port:number}).port; void code.explore(['--warmup'], new AbortController().signal).catch(() => {}); });
  server.on('close', () => code.close());
  return server;
}
