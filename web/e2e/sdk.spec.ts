import {readFile} from 'node:fs/promises';
import {fileURLToPath} from 'node:url';
import {join} from 'node:path';
import {test,expect} from '@playwright/test';
test('independent SDK exposes its own model and Angular application',async({page,request})=>{
 const root=process.env.TYPEQL_TEST_PROJECT || fileURLToPath(new URL('../../',import.meta.url));
 const {token}=JSON.parse(await readFile(join(root,'.typeql/browser-test-'+(process.env.TYPEQL_E2E_PORT || '4311')+'.json'),'utf8'));
 const headers={'X-TypeQL-Token':token};
 const response=await request.get('/api/catalog',{headers});expect(response.ok()).toBeTruthy();
 const catalog=await response.json();expect(catalog.some((item:{name:string})=>item.name==='base.Item')).toBeTruthy();
 let catalogReads=0;
 await page.route('**/api/catalog',async route=>{
   if(catalogReads++===0) return route.fulfill({status:202,json:{freshness:{state:'preparing'}}});
   return route.continue();
 });
 await page.goto('/#typeql-token='+token);
 const query=catalog.find((item:{name:string})=>item.name==='queries.items');
 const starter=page.locator('.starter-queries').getByRole('button',{name:query.title});
 await expect(starter).toBeVisible();
 expect(catalogReads).toBeGreaterThan(1);
 await starter.click();
 await expect(page).toHaveURL(/\/m\/queries\.items\?defaults=1/);
 await expect(page.locator('.result-card')).toBeVisible();
 const files=await (await request.get('/api/code/files',{headers})).json();
 // typeql.json selects examples as the independent project root.
 expect(files).toContain('project.lua');
});
