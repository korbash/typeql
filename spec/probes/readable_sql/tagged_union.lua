-- Facts of three disjoint sources identified by a literal tag and a native key.
local ns = tq.file_namespace("model")
local function source(name, rows)
  ns[name] = tq.dimension{key = tq.Integer}
  local row = ns[name]:with_namespace(ns)

  row:declare("amount", tq.Integer)
  local t = tq.catalog{schema = ns[name], rows = rows}
  t.ID = row.id.key[1]
  t.AMOUNT = row.amount
  ns[name:upper()] = t
  row:require_storage{from = {ns[name:upper()]}}
  return ns[name], row
end
local A, a = source("Alpha", {{ID = 1, AMOUNT = 10}, {ID = 2, AMOUNT = 20}})
local B, b = source("Beta", {{ID = 1, AMOUNT = 5}})
local C, c = source("Gamma", {{ID = 7, AMOUNT = 1}})
local events = tq.one_of{A, B, C}
local id = events:case{
  {events:is(A), tq.tuple{source = "alpha", event_id = a.id.key[1]}},
  {events:is(B), tq.tuple{source = "beta", event_id = b.id.key[1]}},
  {events:is(C), tq.tuple{source = "gamma", event_id = c.id.key[1]}},
}
local amount = events:case{
  {events:is(A), a.amount}, {events:is(B), b.amount}, {events:is(C), c.amount},
}
local fact = id:image()
fact.amount = amount:max{by = id}
fact.alpha = fact.source:eq("alpha")
return fact
