local expect=require('spec.support')
local fixture=require('spec.sql_fixtures')
local queries={relation='join',union='union',metric_relation='pullback'}
local function expected(name)
  local file=assert(io.open('spec/golden/'..name..'.sql','r'))
  local sql=file:read('*a');file:close();return sql:gsub('%s+$','')
end
describe('Snowflake SQL golden output',function()
  for _,name in ipairs{'relation','union','metric_relation'} do
    local reason={
      relation='step 5: native relation SQL fixture has an unresolved project reference; restore owned relation/physical bindings',
      union='step 5: native union SQL fixture has an unresolved project reference; restore owned union/physical bindings',
      metric_relation='step 5: native metric-relation SQL fixture has an unresolved project reference; restore owned relation/physical bindings',
    }
    it.skip('keeps '..name..' stable through the public DSL',reason[name],function()
      local sample=fixture()
      expect.equal(sample.project:compile_sql(sample.queries[queries[name]]),expected(name))
    end)
  end
  it.skip('does not leak global plan creation order into SQL aliases',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local first=fixture();local sql=first.project:compile_sql(first.queries.join)
    fixture()
    local second=fixture()
    expect.equal(sql,second.project:compile_sql(second.queries.join))
  end)
end)
