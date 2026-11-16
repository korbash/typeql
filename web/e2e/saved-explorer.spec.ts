import {test,expect} from '@playwright/test';
import {native} from '../server/testing/explorer.ts';
import {objectAddress} from '../shared/address.ts';
test('saved logical declaration opens without SQL and clears on stale or unsupported navigation',async({page})=>{
 const saved={cell:'ab'.repeat(32),namespace:'sample',name:'selected'};
 const document={version:1,name:'selected',displayName:'sample.selected',kind:'metric',typeLabel:'String',types:[{name:'String'}],source:{name:'Number'},metrics:[],functions:[],commonFunctions:[],saved,description:'Chosen declaration',definition:{path:'sample.lua',line:3},cellFormula:{operation:'metric'}};
 const unexpected:string[]=[];
 await page.route('**/api/**',async route=>{
  const path=new URL(route.request().url()).pathname;
  if(path==='/api/compile'||path==='/api/execute'){unexpected.push(path);return route.fulfill({status:500,json:{error:'Unexpected physical request'}});}
  if(path==='/api/explorer/open'||path==='/api/explorer/view'){
   if(route.request().postDataJSON().selector.saved.name==='stale')return route.fulfill({status:422,json:{error:'Сохранённое имя удалено или изменено.'}});
   expect(route.request().postDataJSON().selector.saved).toEqual(saved);
   return route.fulfill({json:native('open',{document,objectUrl:objectAddress({saved}),options:route.request().postDataJSON().options})});
  }
  if(path==='/api/catalog')return route.fulfill({json:[]});
  if(path==='/api/explorer/resource')return route.fulfill({json:{version:'saved',namespaces:[]}});
  if(path==='/api/databases')return route.fulfill({json:[]});
  if(path==='/api/explorer/navigation')return route.fulfill({json:{id:'saved',version:'saved',counts:{},trees:{}}});
  return route.fulfill({json:{}});
 });
 await page.goto(objectAddress({saved})+'?inspect=1');
 await expect(page.locator('.model-description').filter({hasText:'Chosen declaration'})).toBeVisible();
 await expect(page.getByText('Логическое объявление. SQL и данные пока недоступны.')).toBeVisible();
 await expect(page.locator('.result-card')).toHaveCount(0);
 const navigate=(path:string)=>page.evaluate(path=>{history.pushState({},'',path);window.dispatchEvent(new PopStateEvent('popstate'));},path);
 for(const [path,message] of [[objectAddress({saved:{...saved,name:'stale'}}),'Сохранённое имя удалено или изменено'],['/e/7b7d','временно недоступны'],['/c/zz','Некорректная ссылка на сохранённое имя']]){
  await navigate(path);
  await expect(page.getByRole('alert')).toContainText(message);
  await expect(page.locator('model-inspection')).toHaveCount(0);
  await expect(page.getByText('Chosen declaration',{exact:true})).toHaveCount(0);
 }
 expect(unexpected).toEqual([]);
});
