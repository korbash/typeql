local null = require('typeql.json').null
local function query(name, expected)
  return {selector='sql.constants.' .. name, expected=expected}
end
local function value(id, amount)
  return {id=id,amount=amount,zero=0,flag=false,note='',price_amount=amount,currency='usd',fixed_amount=0,fixed_currency='usd'}
end
local expected = {value(1,12),value(2,null),value(3,0)}

return {
  tables={{database='fixture',name='ValueRows',fields={{name='id',kind='number'},{name='amount',kind='number'}},
    rows={{id=1,amount=12},{id=2},{id=3,amount=0}}}},
  queries={
    query('plain',expected),
    query('anchored',expected),
    query('cases',{
      {id=1,flag=false,skipped=12,nullable=null},
      {id=2,flag=true,skipped=null,nullable=0},
      {id=3,flag=true,skipped=0,nullable=0},
    }),
    query('explicit',{{zero=0,flag=false},{zero=0,flag=false},{zero=0,flag=false}}),
    query('assigned',{{id=1,zero=0,flag=false,note=''},{id=2,zero=0,flag=false,note=''},{id=3,zero=0,flag=false,note=''}}),
  },
}
