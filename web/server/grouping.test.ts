import test from 'node:test';
import assert from 'node:assert/strict';
import { groupingType, groupingColumns } from '../shared/grouping.ts';
const grouping={branches:[
  {type:{name:'Day × CountryCode'},flags:{__typeql_grouping_2:0}},
  {type:{name:'Day'},flags:{__typeql_grouping_2:1}},
]};
test('cube row identity uses the grouping discriminator, including null-valued detail rows',()=>{
  const columns=[{name:'country'},{name:'__typeql_grouping_2'}];
  assert.equal(groupingType(grouping,columns,[null,0]),'Day × CountryCode');
  assert.equal(groupingType(grouping,columns,[null,1]),'Day');
  assert.equal(groupingType(grouping,columns,[null,'1']),'Day');
  assert.equal(groupingType(grouping,columns,[null,null]),undefined);
  assert.equal(groupingType(grouping,[],[]),undefined);
  assert.deepEqual([...groupingColumns(grouping)],['__typeql_grouping_2']);
  assert.equal(groupingType({branches:[{type:{name:'Unit'},flags:{}}]},[],[]),'Unit');
});
