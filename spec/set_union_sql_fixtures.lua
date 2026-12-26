local null = require('typeql.json').null
local function seed(name, rows)
  return {database='fixture', name=name, fields={
    {name='id',kind='number'},{name='amount',kind='number'},{name='optional',kind='boolean'},
  }, rows=rows}
end
local expected = {
  overlap={{identifier=1,amount=5,optional=false},{identifier=2,amount=5,optional=false},{identifier=3,amount=0,optional=null}},
  projection={{amount=5},{amount=5},{amount=0}},
  sum={{value=10}},
  count={{value=3}},
  repeated={{value=3}},
  nested={{value=3}},
  distinct={{identifier=1,amount=5},{identifier=2,amount=5},{identifier=3,amount=0},{identifier=1,amount=5}},
  distinct_count={{value=4}},
  independent_count={{value=6}},
  groups={{key=false,total=10}},
  cube_count={{value=2}},
  product_count={{value=3}},
  empty_projection={
    {id='{"type":{"@base":["sql.union.first","Fact"]},"key":[1]}'},
    {id='{"type":{"@base":["sql.union.first","Fact"]},"key":[2]}'},
    {id='{"type":{"@base":["sql.union.first","Fact"]},"key":[3]}'},
  },
  finite_overlap={{letter='a'},{letter='b'},{letter='c'}},
  finite_count={{value=3}},
}
local queries = {}
local names = {}
for name in pairs(expected) do names[#names+1] = name end
table.sort(names)
for _, name in ipairs(names) do
  queries[#queries+1] = {selector='sql.set_union.' .. name, expected=expected[name]}
end

return {
  tables={
    seed('UnionFactsStorage',{{id=1,amount=5,optional=false},{id=2,amount=5,optional=false},{id=3,amount=0}}),
    seed('OtherUnionFactsStorage',{{id=1,amount=5,optional=false}}),
  },
  queries=queries,
}
