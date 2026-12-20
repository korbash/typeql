local null = require('typeql.json').null

local function table_seed(name, columns, rows)
  local fields = {}
  for column, kind in pairs(columns) do fields[#fields+1] = {name=column,kind=kind} end
  return {database='fixture',name=name,fields=fields,rows=rows}
end

local function query(name, expected)
  return {selector='sql.imports.' .. name,expected=expected}
end

return {
  tables={
    -- Two copies of one fact of A, told apart by their load number.
    table_seed('ImportAStorage', {load_id='number',id='number',amount='number',backend='string'}, {
      {load_id=1,id=1,amount=2,backend='hidden'},{load_id=2,id=1,amount=2,backend='hidden'},
    }),
    table_seed('ImportBStorage', {id='string',amount='number',extra='boolean'}, {{id='b',amount=3,extra=true}}),
    table_seed('ImportPeople', {id='string'}, {{id='u1'},{id='u2'}}),
  },
  queries={
    query('public', {{identifier='1',amount=2,extra=null},{identifier='b',amount=3,extra=true}}),
    query('diagnostic', {{identifier='1',backend='hidden'},{identifier='b',backend=null}}),
    query('empty_count', {{value=2}}),
    query('hidden_identity', {{label='same'},{label='same'}}),
    query('filtered', {{amount=2,double_amount=4},{amount=3,double_amount=6}}),
    query('membership', {{identifier='u1',selected=true},{identifier='u2',selected=false}}),
    query('identity_aliases', {{identifier='u1'}}),
  },
}
