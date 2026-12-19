import test from 'node:test';
import assert from 'node:assert/strict';
import {projectLinks, resolveMetric, chartable, resultWindow, compareNumbers} from '../shared/project.ts';

test('short metric links resolve public names and distinguish exact domains',()=>{
  const entry=(id:string,receiver:string|null)=>({file:'orders.lua', receiver,
    saved:{namespace:'файл/отчёт',name:'итог',cell:'c'.repeat(64),domain:id.repeat(64)}});
  const a=entry('a','shop.Orders'), b=entry('b',null);
  const short=projectLinks([a])[0].url;
  assert.equal(decodeURIComponent(short),'/metric/файл/отчёт/итог');
  assert.deepEqual(resolveMetric(short,[a,b]),[a,b]);
  const [left,right]=projectLinks([a,b]);
  assert.ok(left.url.endsWith('/shop.Orders'));
  assert.deepEqual(resolveMetric(left.url,[a,b]),[a]);
  assert.deepEqual(resolveMetric(right.url,[a,b]),[b]);
  assert.deepEqual(resolveMetric(left.url,[b]),[]);
});

test('windows keep exact numeric text, nulls and sampling metadata',()=>{
  const rows=[['9007199254740993',null],[0,false],['9007199254740992','']];
  const result={rows,columns:[],truncated:true,rowCount:3,elapsedMs:1,database:'sqlite',executedSql:'SELECT 1'};
  assert.deepEqual(resultWindow(result,'9007199254740993','first',1).rows,[rows[0]]);
  assert.equal(resultWindow(result,'nothing','last',2).matched,0);
  assert.deepEqual(resultWindow(result,'','last',2).rows,rows.slice(1));
  assert.ok(resultWindow(result,'0 false','first',2).truncated);
  assert.ok(compareNumbers(rows[0][0],rows[2][0])>0);
  assert.ok(compareNumbers('-9007199254740993','-9007199254740992')<0);
  assert.ok(compareNumbers('9007199254740992',9007199254740991)>0);
  assert.ok(compareNumbers('0.100000000000000001',0.1)>0);
  assert.ok(!chartable(rows[0][0]) && !chartable('0.100000000000000001'));
  assert.ok(chartable(null) && chartable(0) && chartable(0.1));
});
