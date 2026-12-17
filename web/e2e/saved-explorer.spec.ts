import {test,expect,type Route} from '@playwright/test';
import {objectAddress} from '../shared/address.ts';
import type {ExplorerOpened,Inspection} from '../shared/wire.generated.ts';

// These isolated navigation tests mock the entire API. Start in an
// already opened tab so the client can reach the mocked session endpoint.
test.beforeEach(async({page})=>{
 await page.addInitScript(()=>sessionStorage.setItem('typeql-access','ab'.repeat(32)));
});

function opened(document:Inspection, version='1'):ExplorerOpened {
 const root=document.name;
 return {document,root,version,resource:{version,namespaces:[]},view:{
  root,version,focus:root,context:root,scopeId:'scope',
  scope:{id:'scope',document,resolutions:{},declarations:{},identities:{}},
  nodes:[],layoutIds:[],groups:[],edges:[],choices:[],maxNodes:100,omitted:0,
  incoming:0,outgoing:0,connections:[],counts:{},containers:[],files:['shop.lua'],
  graphFiles:[],blockedFiles:[],blockedMetrics:0,namespaceTreeCounts:{},namespaceMetrics:{},
 }};
}

test('saved logical declaration opens without SQL and clears on stale or malformed navigation',async({page})=>{
 const saved={cell:'ab'.repeat(32),namespace:'sample',name:'selected'};
 const document:Inspection={version:1,name:'selected',displayName:'sample.selected',kind:'metric',typeLabel:'String',types:[{name:'String'}],source:{name:'Number'},metrics:[],functions:[],commonFunctions:[],saved,description:'Chosen declaration',definition:{path:'sample.lua',line:3},cellFormula:{operation:'metric'}};
 const unexpected:string[]=[];
 await page.route('**/api/**',async route=>{
  const path=new URL(route.request().url()).pathname;
  if(path==='/api/compile'||path==='/api/execute'){unexpected.push(path);return route.fulfill({status:500,json:{error:'Unexpected physical request'}});}
  if(path==='/api/explorer/open'||path==='/api/explorer/view'){
   if(route.request().postDataJSON().selector.saved.name==='stale')return route.fulfill({status:422,json:{error:'Сохранённое имя удалено или изменено.'}});
   expect(route.request().postDataJSON().selector.saved).toEqual(saved);
   return route.fulfill({json:opened(document)});
  }
  return route.fulfill({json:{}});
 });
 await page.goto(objectAddress({saved})+'?inspect=1');
 await expect(page.locator('.model-description').filter({hasText:'Chosen declaration'})).toBeVisible();
 await expect(page.getByText('Логическое объявление. SQL и данные пока недоступны.')).toBeVisible();
 await expect(page.getByText('Формула недоступна.')).toBeVisible();
 await expect(page.locator('.result-card')).toHaveCount(0);
 const navigate=(path:string)=>page.evaluate(path=>{history.pushState({},'',path);window.dispatchEvent(new PopStateEvent('popstate'));},path);
 for(const [path,message] of [['/c/zz','Некорректная ссылка на сохранённое имя'],[objectAddress({saved:{...saved,name:'stale'}}),'Сохранённое имя удалено или изменено']]){
  await navigate(path);
  await expect(page.getByRole('alert')).toContainText(message);
  await expect(page.locator('model-inspection')).toHaveCount(0);
  await expect(page.getByText('Chosen declaration',{exact:true})).toHaveCount(0);
  await page.goBack();
  await expect(page.getByText('Chosen declaration',{exact:true})).toBeVisible();
 }
 expect(unexpected).toEqual([]);
});

test('saved formula views are explicit and use exact declaration links',async({page})=>{
 const margin={cell:'ab'.repeat(32),namespace:'shop',name:'margin',domain:'Deal'};
 const profit={...margin,cell:'cd'.repeat(32),name:'profit'};
 const compact='Deal.profit / Deal.revenue';
 const expanded=compact+'\nDeal.profit = Deal.revenue - Deal.cost';
 const sourceCode={path:'shop.lua',line:9,focusLine:9,code:'  Deal.margin = income / Deal.revenue'};
 const requests:string[]=[];
 await page.route('**/api/**',async route=>{
  const path=new URL(route.request().url()).pathname;
  if(path==='/api/session')return route.fulfill({json:{}});
  expect(['/api/explorer/open','/api/explorer/view']).toContain(path);
  const {selector,options}=route.request().postDataJSON();
  const view=options.formulaView ?? 'compact';
  const isMargin=selector.saved.name==='margin';
  expect(selector).toEqual({saved:isMargin?margin:profit});
  if(path==='/api/explorer/open')requests.push(selector.saved.name+'/'+view);
  const formula=isMargin
   ? {code:view==='expanded'?expanded:compact,language:'TypeQL',truncated:view==='expanded',
      dependencies:[{name:'Deal.profit',saved:profit},{name:'Deal.revenue'}]}
   : {code:'Deal.revenue - Deal.cost',language:'TypeQL',dependencies:[]};
  const document:Inspection={version:1,name:selector.saved.name,kind:'metric',typeLabel:'Number',types:[{name:'Number'}],
   source:{name:'Deal'},metrics:[],functions:[],commonFunctions:[],saved:selector.saved,formula,
   sourceCode:isMargin && view==='source'?sourceCode:undefined,
   usageCode:!isMargin?sourceCode:undefined};
  await route.fulfill({json:opened(document)});
 });
 await page.goto(objectAddress({saved:margin})+'?inspect=1');
 const panel=page.getByRole('region',{name:'Вычисление данных'});
 const mode=(name:string)=>panel.getByRole('button',{name,exact:true});
 await expect(panel.locator('pre')).toHaveText(compact);
 await expect(mode('Краткая')).toHaveAttribute('aria-pressed','true');
 await expect(panel.getByRole('link',{name:'Deal.revenue'})).toHaveCount(0);
 expect(requests).toEqual(['margin/compact']);
 await mode('Раскрытая').click();
 await expect(panel.locator('pre')).toHaveText(expanded);
 await expect(panel.getByRole('status')).toContainText('частично');
 await mode('Исходный код').click();
 await expect(panel.locator('pre')).toHaveJSProperty('textContent',sourceCode.code);
 await expect(panel.getByText('shop.lua:9',{exact:true})).toBeVisible();
 await expect(panel.getByText(compact)).toHaveCount(0);
 await page.goBack();
 await expect(panel.locator('pre')).toHaveText(expanded);
 await expect(mode('Раскрытая')).toHaveAttribute('aria-pressed','true');
 await panel.getByRole('link',{name:'Deal.profit'}).click();
 await expect(panel.locator('pre')).toHaveText('Deal.revenue - Deal.cost');
 await expect(mode('Краткая')).toHaveAttribute('aria-pressed','true');
 await mode('Исходный код').click();
 await expect(panel.getByRole('status')).toContainText('Исходный код недоступен');
 await expect(panel.locator('pre')).toHaveCount(0);
 await mode('Краткая').click();
 await expect(panel.locator('pre')).toHaveText('Deal.revenue - Deal.cost');
 expect(requests).toEqual(['margin/compact','margin/expanded','margin/source','margin/expanded','profit/compact','profit/source','profit/compact']);
});

const saved={cell:'12'.repeat(32),namespace:'shop',name:'margin',domain:'Deal'};
const sourceUrl=objectAddress({saved})+'?inspect=1&formulaView=source';
function withSource(line:number):Inspection {
 return {
  version:1,name:saved.name,kind:'metric',typeLabel:'Number',types:[{name:'Number'}],
  metrics:[],functions:[],commonFunctions:[],saved,definition:{path:'shop.lua',line},
  formula:{code:'Deal.profit / Deal.revenue',language:'TypeQL',dependencies:[]},
  sourceCode:{path:'shop.lua',line,focusLine:line,code:'  Deal.margin = (\r\n    income / Deal.revenue) -- ratio'},
  usageCode:{path:'usage.lua',line:2,focusLine:2,code:'local ratio = Deal.margin'},
 };
}

test('all source actions use the declaration returned by the latest view',async({page})=>{
 await page.route('**/monaco/**',route=>route.abort());
 await page.route('**/api/**',async route=>{
  const path=new URL(route.request().url()).pathname;
  if(path==='/api/explorer/open')return route.fulfill({json:opened(withSource(8))});
  if(path==='/api/explorer/view'){
   const {options}=route.request().postDataJSON();
   expect(options.formulaView).toBe('source');
   return options.disabled.length
    ? route.fulfill({json:opened(withSource(27),'2')})
    : route.fulfill({status:422,json:{error:'Сохранённое имя удалено или изменено.'}});
  }
  return route.fulfill({json:path==='/api/code/files'?[]:{}});
 });
 await page.goto(sourceUrl);
 await expect(page.locator('.snippet-toolbar')).toContainText('shop.lua:8');
 await page.getByRole('button',{name:'Убрать все'}).click();
 await expect(page.locator('.snippet-toolbar')).toContainText('shop.lua:27');
 for(const name of ['Файл объявления: shop.lua:27','Open File…','Open File ↗']){
  await page.getByRole('button',{name,exact:true}).click();
  await expect(page).toHaveURL(url=>url.searchParams.get('file')==='shop.lua' && url.searchParams.get('line')==='27');
  await page.goBack();
  await expect(page.locator('.snippet-toolbar')).toContainText('shop.lua:27');
 }
 await page.getByRole('button',{name:'Включить все'}).click();
 await expect(page.getByRole('alert')).toContainText('Сохранённое имя удалено или изменено.');
 await expect(page.locator('model-inspection')).toHaveCount(0);
 await expect(page.getByRole('navigation',{name:'Файлы объявления'})).toHaveCount(0);
});

test('the graph opens the selected metric at its refreshed source line',async({page})=>{
 await page.route('**/monaco/**',route=>route.abort());
 await page.route('**/api/**',async route=>{
  const path=new URL(route.request().url()).pathname;
  const refresh=path==='/api/explorer/view';
  if(!refresh && path!=='/api/explorer/open')return route.fulfill({json:path==='/api/code/files'?[]:{}});
  const result=opened(withSource(refresh?27:8),refresh?'2':'1');
  const nodes=[{id:'Deal',name:'Deal'},{id:'Number',name:'Number'}];
  const edge={id:'margin',name:'margin',source:'Deal',target:'Number',file:'shop.lua',
   url:objectAddress({saved})+'?inspect=1',definition:result.document.definition};
  result.root='Deal';
  result.view={...result.view!,root:'Deal',focus:'Deal',context:'Number',nodes,choices:nodes,
   layoutIds:['Deal','Number'],edges:[edge],connections:[edge],
   groups:[{id:'Deal-Number',source:'Deal',target:'Number',metrics:[edge]}]};
  return route.fulfill({json:result});
 });
 await page.goto(objectAddress({saved})+'?inspect=1&view=graph');
 await expect(page.getByRole('button',{name:'Файл объявления: shop.lua:27'})).toBeVisible();
 await page.getByRole('tab',{name:'Код',exact:true}).click();
 await expect(page).toHaveURL(url=>url.searchParams.get('file')==='shop.lua' && url.searchParams.get('line')==='27');
});

test('an old Lua definition request cannot navigate away from a new card',async({page})=>{
 let hold!:(route:Route)=>void;
 const delayed=new Promise<Route>(resolve=>{hold=resolve;});
 let first=true;
 const target={uri:'file:///current.lua',range:{start:{line:22,character:0}}};
 await page.route('**/monaco/**',route=>route.abort());
 await page.route('**/api/**',async route=>{
  const path=new URL(route.request().url()).pathname;
  if(path==='/api/explorer/open')return route.fulfill({json:opened(withSource(8))});
  if(path==='/api/code/lsp'){
   const {operation,snippet,position}=route.request().postDataJSON();
   expect(snippet).toEqual(withSource(8).sourceCode);
   expect(position).toEqual({line:8,character:4});
   if(operation==='hover')return route.fulfill({json:{contents:{value:'Number'}}});
   if(first){first=false;hold(route);return;}
   return route.fulfill({json:target});
  }
  return route.fulfill({json:path==='/api/code/files'?[]:{}});
 });
 await page.goto(sourceUrl);
 const jump=async()=>{
  await page.locator('.code-symbol').filter({hasText:'income'}).click();
  await page.getByRole('button',{name:'К объявлению · F12'}).click();
 };
 await jump();
 const pending=await delayed;
 const aborted=page.waitForEvent('requestfailed',request=>request===pending.request());
 await page.getByRole('button',{name:'Краткая'}).click();
 await expect(page.locator('.formula-source')).toHaveText('Deal.profit / Deal.revenue');
 await pending.fulfill({json:{...target,uri:'file:///old.lua'}});
 await aborted;
 await expect(page).toHaveURL(objectAddress({saved})+'?inspect=1');
 await page.getByRole('button',{name:'Исходный код'}).click();
 await jump();
 await expect(page).toHaveURL(url=>url.searchParams.get('file')==='/current.lua' && url.searchParams.get('line')==='23');
});
