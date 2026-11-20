import {readFile} from 'node:fs/promises';
import {fileURLToPath} from 'node:url';
import {join} from 'node:path';
import {test,expect} from '@playwright/test';
import {selectorFromUrl,objectAddress} from '../shared/address.ts';
test('independent SDK exposes its own model and Angular application',async({page,request})=>{
 const root=process.env.TYPEQL_TEST_PROJECT || fileURLToPath(new URL('../../',import.meta.url));
 const {token}=JSON.parse(await readFile(join(root,'.typeql/browser-test-'+(process.env.TYPEQL_E2E_PORT || '4311')+'.json'),'utf8'));
 const headers={'X-TypeQL-Token':token};
 const response=await request.post('/api/code/lsp',{headers,data:{operation:'hover',path:'project.lua',position:{line:4,character:9}}});
 expect(response.ok()).toBeTruthy();
 const hover=await response.json();
 const link=hover.contents.value.match(/\[Исследовать объявление в вебе ↗\]\(([^)]+)\)/)?.[1];
 expect(link).toBeTruthy();
 const selector=selectorFromUrl(link);
 expect(selector.saved?.name).toBe('Item');
 await page.goto(objectAddress(selector)+'?inspect=1#typeql-token='+token);
 await expect(page.getByRole('heading',{name:'Item',exact:true})).toBeVisible();
 const files=await (await request.get('/api/code/files',{headers})).json();
 // typeql.json selects examples as the independent project root.
 expect(files).toContain('project.lua');
});
