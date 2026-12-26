import {mkdtemp,readFile,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {fileURLToPath} from 'node:url';
import {join} from 'node:path';
import {test,expect} from '@playwright/test';
import {selectorFromUrl,objectAddress} from '../shared/address.ts';
import {startQueryServer} from './query-server.ts';
import {startServer} from '../server/testing/server.ts';
test('independent SDK exposes its own model and Angular application',async({page,request})=>{
 const root=process.env.TYPEQL_TEST_PROJECT || fileURLToPath(new URL('../../',import.meta.url));
 const {token}=JSON.parse(await readFile(join(root,'.typeql/browser-test-'+(process.env.TYPEQL_E2E_PORT || '4311')+'.json'),'utf8'));
 const headers={'X-TypeQL-Token':token};
 const {sourceHash}=await (await request.get('/api/code/file?path=project.lua',{headers})).json();
 const response=await request.post('/api/code/lsp',{headers,data:{sourceHash,operation:'hover',path:'project.lua',position:{line:4,character:9}}});
 expect(response.ok()).toBeTruthy();
 const hover=await response.json();
 const link=hover.contents.value.match(/\[Исследовать объявление в вебе ↗\]\(([^)]+)\)/)?.[1];
 expect(link).toBeTruthy();
 const selector=selectorFromUrl(link);
 expect(selector.saved?.name).toBe('Item');
 await page.goto(objectAddress(selector)+'?inspect=1#typeql-token='+token);
 await expect(page.getByRole('heading',{name:'Item',exact:true})).toBeVisible();
 await page.locator('.metric-name').filter({hasText:'adjusted'}).click();
 const formula=page.getByRole('region',{name:'Вычисление данных'});
 await expect(formula.locator('pre')).toContainText('amount');
 expect(selectorFromUrl(page.url()).saved?.name).toBe('adjusted');
 await formula.getByRole('button',{name:'Исходный код'}).click();
 await expect(formula.locator('pre')).toContainText('Item.adjusted = doubled + 1');
 await expect(formula.locator('.snippet-toolbar')).toContainText('project.lua:13');
 const files=await (await request.get('/api/code/files',{headers})).json();
 // typeql.json selects examples as the independent project root.
 expect(files).toContain('project.lua');
 await page.getByRole('button',{name:'TypeQL — главная'}).click();
 await page.getByRole('searchbox',{name:'Поиск по проекту'}).fill('example.Item');
 const item=page.locator('.catalog-row').filter({has:page.getByRole('link',{name:'example.Item',exact:true})});
 await expect(item.locator('.entry-file')).toHaveText('project.lua');
 await item.getByRole('link',{name:'example.Item',exact:true}).click();
 await page.locator('.metric-name').filter({hasText:'adjusted'}).click();
 await expect(page).toHaveURL(url=>url.pathname==='/metric/example/adjusted');
 await page.reload();
 await expect(page.getByRole('heading',{name:'adjusted',exact:true})).toBeVisible();
 await expect(page.locator('.inspection-heading-actions .open-data')).toBeVisible();
});

test('a published name opens graph and type views with tab storage blocked',async({page})=>{
 const root=process.env.TYPEQL_TEST_PROJECT || fileURLToPath(new URL('../../',import.meta.url));
 const {token}=JSON.parse(await readFile(join(root,'.typeql/browser-test-'+(process.env.TYPEQL_E2E_PORT || '4311')+'.json'),'utf8'));
 await page.addInitScript(()=>{
  Object.defineProperty(window,'sessionStorage',{get(){throw new DOMException('blocked','SecurityError');}});
 });
 const path=objectAddress({path:'example.Item'});
 await page.goto(path);
 await expect(page.getByRole('alert')).toContainText('Нет ключа доступа');
 await page.goto(path+'?inspect=1#typeql-token='+token);
 await expect(page.getByRole('heading',{name:'Item',exact:true})).toBeVisible();
 expect(new URL(page.url()).hash).toBe('');
 for(const name of ['Граф связей','Типы и подтипы']){
  const tab=page.getByRole('tab',{name});
  await tab.click();
  await expect(tab).toHaveAttribute('aria-selected','true');
  await expect(page.locator('relationship-graph')).toBeVisible();
  await expect(page.getByRole('alert')).toHaveCount(0);
 }
});

test('a saved union shows its formula, metric graph and subset graph without a database',async({page})=>{
 const root=await mkdtemp(join(tmpdir(),'typeql-browser-union-'));
 const library=fileURLToPath(new URL('../../',import.meta.url));
 let app:Awaited<ReturnType<typeof startServer>>|undefined;
 try {
  await writeFile(join(root,'typeql.json'),JSON.stringify({library}));
  // Keep the publication check around one_of by using no default metric namespace.
  await writeFile(join(root,'stock.lua'),[
   "local stock = tq.use('stock')",
   'stock.First = tq.dimension{key=tq.Integer}',
   'stock.Second = tq.dimension{key=tq.Integer}',
   'local variants = {stock.First, stock.Second}',
   'stock.All = tq.one_of(variants)',
   'local All = stock.All:with_namespace(stock)',
   'All.price = 42',
  ].join('\n'));
  app=await startServer(root);
  const queries:string[]=[];
  page.on('request',req=>{
   const path=new URL(req.url()).pathname;
   if(path==='/api/compile'||path==='/api/execute')queries.push(path);
  });
  await page.goto(app.url+'/m/stock.All#typeql-token='+app.token);
  const formula=page.getByRole('region',{name:'Вычисление данных'});
  const body=formula.locator('.formula-source');
  for(const name of ['Краткая','Раскрытая']){
   const mode=formula.getByRole('button',{name,exact:true});
   if(name==='Раскрытая')await mode.click();
   await expect(mode).toHaveAttribute('aria-pressed','true');
   await expect(body).toContainText('tq.one_of');
   await expect(body).toContainText('First');
   await expect(body).toContainText('Second');
  }
  await formula.getByRole('button',{name:'Исходный код'}).click();
  await expect(formula.locator('pre')).toContainText('stock.All = tq.one_of(variants)');
  await page.getByRole('tab',{name:'Граф связей'}).click();
  await expect(page.locator('.rg-metric-row').filter({hasText:'price'})).toBeVisible();
  await page.getByRole('tab',{name:'Типы и подтипы'}).click();
  const graph=page.getByRole('region',{name:'Граф типов и подтипов'});
  await expect(graph.locator('[data-edge]')).toHaveCount(2);
  await expect(graph.locator('.rg-node')).toHaveCount(3);
  await expect(graph.locator('.rg-focused')).toContainText('All');
  await expect(graph.getByRole('button',{name:/Фокус: .*Second$/})).toBeVisible();
  await graph.getByRole('button',{name:/Фокус: .*First$/}).click();
  await expect(graph.locator('.rg-focused')).toContainText('First');
  expect(selectorFromUrl(page.url()).saved?.name).toBe('First');
  await page.getByRole('tab',{name:'Описание'}).click();
  await expect(page.getByRole('heading',{name:'First',exact:true})).toBeVisible();
  await page.goto(app.url+'/m/stock.All?view=types');
  await expect(graph.locator('[data-edge]')).toHaveCount(2);
  await page.getByRole('tab',{name:'Описание'}).click();
  const branches=page.locator('.related-model type-reference a');
  await expect(branches).toHaveCount(2);
  await branches.filter({hasText:'Second'}).click();
  await expect(page.getByRole('heading',{name:'Second',exact:true})).toBeVisible();
  expect(selectorFromUrl(page.url()).saved?.name).toBe('Second');
  await expect(page.getByRole('alert')).toHaveCount(0);
  expect(queries).toEqual([]);
 } finally {
  try {await app?.close();}
  finally {await rm(root,{recursive:true,force:true});}
 }
});

test('runs a saved file query and displays the returned rows',async({page})=>{
 // A first Playwright run may also compile the Rust test server.
 test.setTimeout(300_000);
 const root=await mkdtemp(join(tmpdir(),'typeql-browser-query-'));
 const library=fileURLToPath(new URL('../../',import.meta.url));
 let app:Awaited<ReturnType<typeof startQueryServer>>|undefined;
 try {
  await writeFile(join(root,'typeql.json'),JSON.stringify({library}));
  await writeFile(join(root,'report.lua'),[
   "",
   "local rows=tq.Unit:with_namespace(tq.namespace('report'))",
   'rows.total=20',
   'return rows',
  ].join('\n'));
  app=await startQueryServer(library,root);
  const selector={path:'report.lua'};
  const compile=page.waitForResponse(reply=>new URL(reply.url()).pathname==='/api/compile');
  const execute=page.waitForResponse(reply=>new URL(reply.url()).pathname==='/api/execute');
  await page.goto(app.url+objectAddress(selector)+'#typeql-token='+app.token);
  const reply=await compile;
  const preview=await reply.json();
  expect(reply.ok(),JSON.stringify(preview)).toBeTruthy();
  expect(preview.sql).toContain('20');
  const executed=await execute;
  const resultBody=await executed.json();
  expect(executed.ok(),JSON.stringify(resultBody)).toBeTruthy();
  expect(executed.request().postDataJSON()).toMatchObject({selector,generation:preview.generation});
  expect(resultBody.executedSql).toBe(preview.sql);
  expect(resultBody.rows).toEqual([[20]]);
  const result=page.locator('.result-card');
  await expect(result.getByRole('gridcell',{name:'20',exact:true})).toBeVisible();
  await page.getByRole('button',{name:'TypeQL — главная'}).click();
  await page.getByRole('searchbox',{name:'Поиск по проекту'}).fill('report.total');
  await page.getByRole('link',{name:/^report.total/}).click();
  await expect(page).toHaveURL(url=>url.pathname==='/metric/report/total');
  await expect(page.locator('model-inspection')).toBeVisible();
  await page.getByRole('tab',{name:'Данные'}).click();
  await expect(result.getByRole('gridcell',{name:'20',exact:true})).toBeVisible();
  await page.getByRole('button',{name:/График/}).click();
  await expect(page.locator('query-chart canvas')).toBeVisible();
  await page.goBack();
  await expect(page.locator('model-inspection')).toBeVisible();
  const report=join(root,'report.lua');
  await writeFile(report,(await readFile(report,'utf8')).replace('total=20','total=21'));
  const stale=await page.request.post(app.url+'/api/execute',{
   headers:{'X-TypeQL-Token':app.token},data:{selector,generation:preview.generation,parameters:{}}
  });
  expect(stale.status()).toBe(409);
 } finally {
  try {await app?.close();}
  finally {await rm(root,{recursive:true,force:true});}
 }
});

test('the code browser retries editor.main after a failed load', async ({page}) => {
 const root=process.env.TYPEQL_TEST_PROJECT || fileURLToPath(new URL('../../',import.meta.url));
 const {token}=JSON.parse(await readFile(join(root,'.typeql/browser-test-'+(process.env.TYPEQL_E2E_PORT || '4311')+'.json'),'utf8'));
 let attempts=0;
 await page.route('**/monaco/vs/editor/editor.main.js', route => ++attempts === 1 ? route.abort() : route.continue());
 await page.goto('/code?path=project.lua#typeql-token='+token);
 const panel=page.getByRole('region',{name:'Редактор Lua'});
 await expect(panel.getByRole('alert')).toBeVisible();
 await page.getByRole('button',{name:'project.lua',exact:true}).click();
 await expect(panel.locator('.monaco-editor')).toBeVisible();
 expect(attempts).toBe(2);
});
