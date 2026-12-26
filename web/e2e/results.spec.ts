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

test('Decimal cells sort exactly and only lossless values can be plotted',async({page})=>{
  const ordered = [
    '-2e-500','-1e-500','1e-500','2e-500',
    '0.0000001000000000000000001','0.0000001000000000000000002',
    '1.00000000000000001e-1','1.00000000000000002e-1',
    '9007199254740992','9007199254740993',
  ];
  // Check each pair in its own column. An unsafe integer must not mask
  // a regression in the fractional or scientific-notation cases.
  const columns=['Точно','Формат','Цена','Малые','Дробные','С экспонентой','Целые'];
  const rows=ordered.map((value,i)=>[
    value, i===0 ? '0x10' : '0', [null,0,0.1][i%3],
    i<4 ? value : null, i===4||i===5 ? value : null,
    i===6||i===7 ? value : null, i>=8 ? value : null,
  ]).reverse();
  await page.route('**/api/**',route=>{
    const path=new URL(route.request().url()).pathname;
    if(path==='/api/session')return route.fulfill({json:{maxRows:1000, token:'a'.repeat(64)}});
    if(path==='/api/compile')return route.fulfill({json:{selector:{path:'report.lua'},title:'report',generation:'1',sql:'SELECT 1',parameters:[]}});
    if(path==='/api/execute')return route.fulfill({json:{
      database:'snowflake',elapsedMs:1,rowCount:rows.length,truncated:false,executedSql:'SELECT 1',
      columns:columns.map(displayName=>({displayName,type:'type/Decimal'})), rows,
    }});
    return route.fulfill({json:[]});
  });
  await page.goto('/m/report.lua#typeql-token='+'a'.repeat(64));
  await page.getByRole('columnheader',{name:/Точно/}).click();
  for(const [index,value] of ordered.entries()){
    await expect(page.locator('.ag-row[row-index="'+index+'"] .ag-cell[col-id=c0]')).toHaveText(value);
  }
  const search=page.getByRole('searchbox',{name:'Поиск в результате'});
  await search.fill(ordered[6]);
  await expect(page.locator('.ag-cell[col-id=c0]')).toHaveText(ordered[6]);
  await search.clear();
  await page.getByRole('button',{name:/График/}).click();
  await expect(page.getByLabel('Значение графика').locator('option')).toHaveText(['Цена']);
  await expect(page.locator('query-chart canvas')).toBeVisible();
});
