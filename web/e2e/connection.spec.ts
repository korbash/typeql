import {test, expect} from '@playwright/test';

test('refresh is explicit, does not send settings or rerun SQL, and preserves results', async({page})=>{
  let executions=0, refreshes=0;
  let finish!: ()=>void;
  const pending=new Promise<void>(resolve=>{finish=resolve;});
  let supported=true;
  await page.route('**/api/**',async route=>{
    const request=route.request(), path=new URL(request.url()).pathname;
    if(path==='/api/session')return route.fulfill({json:{
      maxRows:1000, token:'a'.repeat(64), canRefreshConnection:supported,
    }});
    if(path==='/api/compile')return route.fulfill({json:{
      selector:{path:'report.lua'},title:'report',generation:'1',sql:'SELECT 1',parameters:[],
    }});
    if(path==='/api/execute'){
      executions++;
      return route.fulfill({json:{
        database:'snowflake',elapsedMs:1,rowCount:1,truncated:false,executedSql:'SELECT 1',
        columns:[{displayName:'Результат',type:'type/Integer'}],rows:[[42]],
      }});
    }
    if(path==='/api/connection/refresh'){
      expect(request.method()).toBe('POST');
      expect(request.postDataJSON()).toEqual({});
      expect(request.headers()['x-typeql-token']).toBe('a'.repeat(64));
      if(++refreshes===1){
        await pending;
        return route.fulfill({json:{refreshed:true}});
      }
      return route.fulfill({status:503,json:{error:'Не удалось создать клиент Snowflake. Сохранено прежнее подключение.'}});
    }
    return route.fulfill({json:[]});
  });
  await page.goto('/m/report.lua#typeql-token='+'a'.repeat(64));
  const cell=page.locator('.ag-cell[col-id=c0]');
  await expect(cell).toHaveText('42');
  const refresh=page.getByRole('button',{name:'Обновить подключение',exact:true});
  expect(refreshes).toBe(0);
  await refresh.click();
  await expect(page.getByRole('button',{name:'Обновляем подключение…'})).toBeDisabled();
  finish();
  await expect(page.getByText('Клиент обновлён. Доступ к БД проверится при следующем запросе.')).toBeVisible();
  await refresh.click();
  await expect(page.getByRole('alert')).toContainText('Сохранено прежнее подключение');
  await expect(page.getByText(/Клиент обновлён/)).toHaveCount(0);
  await expect(refresh).toBeEnabled();
  await expect(cell).toHaveText('42');
  expect(executions).toBe(1);
  expect(refreshes).toBe(2);
  supported=false;
  await page.reload();
  await expect(cell).toHaveText('42');
  await expect(refresh).toHaveCount(0);
});
