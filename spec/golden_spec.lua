local expect=require('spec.support')
local fixture=require('spec.sql_fixtures')
local queries={relation='join',union='union',metric_relation='pullback'}
local function expected(name)
  local file=assert(io.open('spec/golden/'..name..'.sql','r'))
  local sql=file:read('*a');file:close();return sql:gsub('%s+$','')
end
describe('Snowflake SQL golden output',function()
  for _,name in ipairs{'relation','union','metric_relation'} do
    it('keeps '..name..' stable through the public DSL',function()
      local sample=fixture()
      expect.equal(sample.project:compile_sql(sample.queries[queries[name]]),expected(name))
    end)
  end
  it('does not leak global plan creation order into SQL aliases',function()
    local first=fixture();local sql=first.project:compile_sql(first.queries.join)
    fixture()
    local second=fixture()
    expect.equal(sql,second.project:compile_sql(second.queries.join))
  end)
end)
