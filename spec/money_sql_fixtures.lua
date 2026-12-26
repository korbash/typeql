local null = require('typeql.json').null
local function table_seed(name, columns, rows)
  local fields = {}
  for column, kind in pairs(columns) do fields[#fields+1] = {name=column,kind=kind} end
  return {database='fixture',name=name,fields=fields,rows=rows}
end
local function query(name, expected)
  return {selector='sql.money.' .. name,expected=expected}
end
return {
  tables={
    table_seed('MoneyA', {id='number',amount='number',currency='string',nested_amount='number',nested_currency='string',flag='boolean'}, {
      {id=1,amount=0,currency='rub',nested_amount=12.5,nested_currency='usd',flag=false},
      {id=2,currency='usd',nested_amount=0,nested_currency='rub',flag=true},
    }),
    table_seed('MoneyB', {id='string',amount='number',currency='string',only_b='boolean'}, {
      {id='two',amount=7,currency='usd',only_b=true},
    }),
  },
  queries={
    query('scalar', {{amount=0,currency='rub'},{amount=null,currency='usd'}}),
    query('nested', {{amount=12.5,currency='usd',flag=false},{amount=0,currency='rub',flag=true}}),
    query('doubled', {{amount=0,currency='rub'},{amount=null,currency='usd'}}),
    query('money_union', {{amount=0,currency='rub',only_b=null},{amount=null,currency='usd',only_b=null},
      {amount=7,currency='usd',only_b=true}}),
    query('identifiers', {{identifier='1'},{identifier='2'},{identifier='two'}}),
    query('hidden_identity', {{label='same'},{label='same'},{label='same'}}),
  },
}
