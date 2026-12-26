local fields = tq.namespace("null_tuple_group_fields")
local storage = tq.file_namespace("storage")
tq.use(fields)
tq.set_default_namespace(fields)
local base = tq.use("probe_support").build(fields, storage)
local Fact, fact = base("Fact", tq.Integer, {a=tq.String | nil,b=tq.String | nil,amount=tq.Integer}, {
  {ID=1, AMOUNT=5}, {ID=2, AMOUNT=8}, {ID=3, A="x", AMOUNT=3},
})
local key = tq.tuple{a=fact.a, b=fact.b}
local out = Fact:with_namespace(tq.file_namespace("output"))
out.identifier = fact.id.key[1]
out.scalar = fact.amount:sum{by=fact.a}:at(fact.a)
out.tuple = fact.amount:sum{by=key}:at(key)
return out
