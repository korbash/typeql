import {test, expect} from '@playwright/test';

for(const blocked of ['read','write']){
  test('data table and chart work when storage blocks '+blocked, async({page})=>{
    await page.addInitScript(mode=>{
      const fail=()=>{throw new DOMException('blocked','SecurityError')};
      if(mode==='read')Object.defineProperty(window,'localStorage',{get:fail});
      else Object.defineProperty(Storage.prototype,'setItem',{value:fail});
    },blocked);
    let executes=0;
    await page.route('**/api/**',route=>{
      const request=route.request(),path=new URL(request.url()).pathname;
      if(path==='/api/session')return route.fulfill({json:{maxRows:1000, token:'a'.repeat(64)}});
      if(path==='/api/compile')return route.fulfill({json:{selector:{path:'report.lua'},title:'report',generation:'1',sql:'SELECT 1',parameters:[]}});
      if(path==='/api/execute'){
        executes++;
        const limit=request.postDataJSON().limit;
        return route.fulfill({json:{
          database:'sqlite',elapsedMs:12,rowCount:2,truncated:!limit,executedSql:'SELECT 1',
          columns:[{displayName:'ID',type:'type/Integer'},{displayName:'Сумма',type:'type/Number'}],
          rows:[['9007199254740993',15],['9007199254740992',20]]
        }});
      }
      return route.fulfill({json:[]});
    });
    await page.goto('/m/report.lua#typeql-token='+'a'.repeat(64));
    await expect(page.getByText('Результат неполный',{exact:false})).toBeVisible();
    await page.getByRole('button',{name:'Свернуть панель'}).click();
    await page.getByRole('columnheader',{name:/ID/}).click();
    const ids=page.locator('.ag-cell[col-id=c0]');
    await expect(page.locator('.ag-row[row-index="0"] .ag-cell[col-id=c0]')).toHaveText('9007199254740992');
    const search=page.getByRole('searchbox',{name:'Поиск в результате'});
    await search.fill('9007199254740993');
    await expect(ids).toHaveText('9007199254740993');
    await search.fill('missing');
    await expect(page.getByText('Среди загруженных строк совпадений нет')).toBeVisible();
    await search.clear();
    await page.locator('.columns-menu summary').click();
    await page.getByRole('checkbox',{name:'ID'}).uncheck();
    await expect(ids).toHaveCount(0);
    await page.locator('.columns-menu summary').click();
    await page.getByRole('button',{name:'График',exact:false}).click();
    await page.getByLabel('Тип графика').selectOption('area');
    await expect(page.locator('query-chart canvas')).toBeVisible();
    await expect(page.getByLabel('Значение графика').locator('option')).toHaveText(['Сумма']);
    expect(executes).toBe(1);
    await page.getByRole('button',{name:/Таблица/}).click();
    await page.getByLabel('Количество строк').fill('900');
    await page.getByRole('button',{name:'Запросить до 900 строк'}).click();
    await expect(page.getByText('Результат неполный',{exact:false})).toHaveCount(0);
    await expect(page.getByRole('grid')).toBeVisible();
    await expect(page.getByLabel('Количество строк')).toHaveValue('900');
    await expect(page.locator('.ag-cell[col-id=c0]')).toHaveCount(0);
    expect(executes).toBe(2);
  });
}
