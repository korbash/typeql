-- Independent expected rows for the executable SDK examples.
local json = require('typeql.json')
local tq = require('typeql')
local null = json.null
arg = {'--check'}
local function table_fixture(name, columns, rows)
  local fields = {}
  for _, column in ipairs(columns) do fields[#fields + 1] = {name=column,kind='any'} end
  local records = {}
  for _, row in ipairs(rows) do
    local record = {}
    for i, column in ipairs(columns) do record[column] = row[i] end
    records[#records + 1] = record
  end
  return {database='DEFAULT',name=name,fields=fields,rows=records}
end
local function queries(example, expected)
  local result = {}
  for name, query in pairs(dofile(example).queries) do
    assert(expected[name], 'missing expectation: '..name)
    result[#result+1] = {name=name,sql=tq.compile_sql(query),parameters=json.array(),expected=expected[name]}
  end
  return result
end
local dimensions = {normalize_dates=false,tables={
  table_fixture('Users', {'user_id','name','email','registered','kind','confirmed'}, {
    {1,'Alice','a@example.org','2026-01-01','human',false},
    {2,'Robot',null,null,'bot',true},
    {3,'Carol','','2026-01-02','human',null},
    {4,'Dave','a@example.org','2026-01-03','human',false},
  }),
  table_fixture('Deals', {'deal_id','buyer_id','amount'}, {
    {101,1,10},{102,1,10},{103,2,30},{104,null,40},{105,4,5},{106,999,50},{107,3,0},
  }),
},queries=queries('examples/dimensions/main.lua', {
  profiles={{1,'a@example.org','2026-01-01'},{2,null,null},{3,'','2026-01-02'},{4,'a@example.org','2026-01-03'}},
  confirmed={{1,false},{2,true},{4,false}}, sales={{'a@example.org',25,3},{'',0,1}},
  bots={{'Automated agent'}},narrowed={{2,'Automated agent','ROBOT'}},
  inverse={{101,'a@example.org'},{102,'a@example.org'},{103,null},{104,null},{105,'a@example.org'},{106,null},{107,''}},
  membership={{1,true,false},{2,true,true},{3,false,false},{4,true,false}},
})}
local expected = {
  countries={}, shared={}, outside={}, grid={}, self_product={}, nested={},
  values={
    {id=1,next_id=2,upper='ALICE',rounded=10,active=false},
    {id=2,next_id=3,upper='BOB',rounded=7,active=true},
    {id=3,next_id=4,upper='',rounded=2,active=null},
  },
  daily={
    {day='2026-01-31T00:00:00Z',active=false,total=10.5,count=1},
    {day='2026-01-31T00:00:00Z',active=true,total=7.25,count=1},
  },
  temporal={
    {id=1,aligned_hour=0,second='2026-01-31T23:45:30Z',quarter='2026-01-01T00:00:00Z',minute='2026-01-31T23:45:00Z',hour='2026-01-31T23:00:00Z',day='2026-01-31T00:00:00Z',week='2026-01-26T00:00:00Z',month='2026-01-01T00:00:00Z',year='2026-01-01T00:00:00Z',next_hour='2026-02-01T00:00:00Z',finer='2026-01-31T23:01:00Z',next_month='2026-02-01T00:00:00Z',work_seconds=7200,elapsed_seconds=3600,optional_hour=null},
    {id=2,aligned_hour=0,second='2026-01-31T23:15:00Z',quarter='2026-01-01T00:00:00Z',minute='2026-01-31T23:15:00Z',hour='2026-01-31T23:00:00Z',day='2026-01-31T00:00:00Z',week='2026-01-26T00:00:00Z',month='2026-01-01T00:00:00Z',year='2026-01-01T00:00:00Z',next_hour='2026-02-01T00:00:00Z',finer='2026-01-31T23:01:00Z',next_month='2026-02-01T00:00:00Z',work_seconds=14400,elapsed_seconds=3600,optional_hour='2026-01-31T23:00:00Z'},
    {id=3,aligned_hour=1,second='2026-06-01T00:00:00Z',quarter='2026-04-01T00:00:00Z',minute='2026-06-01T00:00:00Z',hour='2026-06-01T00:00:00Z',day='2026-06-01T00:00:00Z',week='2026-06-01T00:00:00Z',month='2026-06-01T00:00:00Z',year='2026-01-01T00:00:00Z',next_hour='2026-06-01T01:00:00Z',finer='2026-06-01T00:01:00Z',next_month='2026-07-01T00:00:00Z',work_seconds=0,elapsed_seconds=3600,optional_hour='2026-06-01T00:00:00Z'},
  },
}
for _, c in ipairs({'DE','FR','JP','SG'}) do
  expected.countries[#expected.countries+1] = {country=c}
  for _, ch in ipairs({'email','bot'}) do expected.grid[#expected.grid+1] = {country=c,channel=ch} end
end
for _, c in ipairs({'DE','FR'}) do
  expected.shared[#expected.shared+1] = {country=c}
  for _, b in ipairs({'DE','FR'}) do expected.self_product[#expected.self_product+1] = {a=c,b=b} end
  for _, ch in ipairs({'email','bot'}) do
    for _, a in ipairs({'JP','SG'}) do expected.nested[#expected.nested+1] = {country=c,channel=ch,asia=a} end
  end
end
for _, c in ipairs({'JP','SG'}) do expected.outside[#expected.outside+1] = {country=c} end
local builtins = {normalize_dates=false,tables={table_fixture('Events', {'id','label','amount','active','happened_at','work_seconds','optional_at'}, {
  {1,' alice ',10.5,false,'2026-01-31T23:45:30Z',3600,null},
  {2,'Bob',7.25,true,'2026-02-01T02:15:00+03:00',7200,'2026-02-01T02:15:00+03:00'},
  {3,'',2,null,'2026-06-01T00:00:00Z',0,'2026-06-01T00:00:00Z'},
})},queries=queries('examples/dimensions/builtins.lua',expected)}
print(json.encode({dimensions=dimensions,builtins=builtins}))
