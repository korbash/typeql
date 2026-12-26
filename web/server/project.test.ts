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

test('Decimal ordering preserves sign, exponent and significant digits',()=>{
  const ordered = [
    '-1e+99999','-9007199254740993','-9007199254740992','-1.00000000000000002e-1',
    '-1.00000000000000001e-1','-0.1','-2e-500','-1e-500',0,'1e-500','2e-500',
    '0.0000001000000000000000001','0.0000001000000000000000002',
    0.1,'1.00000000000000001e-1','1.00000000000000002e-1',
    '9007199254740992','9007199254740993','1e+99999',
  ];
  assert.deepEqual([...ordered].reverse().sort(compareNumbers),ordered);
  for (const equivalent of ['+001.000e-1','.1000','10.E-2','0.1']) {
    assert.equal(compareNumbers(equivalent,0.1),0);
    assert.ok(chartable(equivalent));
  }
  assert.equal(compareNumbers('-0.00e+100',0),0);
  assert.ok(compareNumbers(null,'-1e+99999')<0);
  for(const value of ordered.filter(v=>typeof v==='string' && v!=='-0.1'))assert.ok(!chartable(value),String(value));
  for(const bad of ['', ' ', '.', '+', '0x10', '1e-', '1.2.3', 'NaN', 'Infinity', false, undefined]) {
    assert.ok(!chartable(bad),String(bad));
  }
});
