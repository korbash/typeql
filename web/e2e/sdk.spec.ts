import {test,expect} from '@playwright/test';
test('independent SDK exposes its own model and Angular application',async({page,request})=>{
 const response=await request.get('/api/catalog');expect(response.ok()).toBeTruthy();
 const catalog=await response.json();expect(catalog.some((item:{name:string})=>item.name==='base.Item')).toBeTruthy();
 await page.goto('/');await expect(page.locator('body')).not.toBeEmpty();
 const files=await (await request.get('/api/code/files')).json();
 expect(files).toContain('examples/project.lua');
});
