local ns = tq.use("r2_products")
local function base(name, rows)
  ns[name] = tq.dimension{key = tq.Integer}
  local dim = ns[name]:with_namespace(ns)

  local table = tq.catalog{schema = ns[name], rows = rows}
  table.ID = dim.id.key[1]
  ns[name .. "s"] = table
  ns[name]:require_storage{from = {ns[name .. "s"]}}
  return dim
end
local A = base("A", {{ID = 1}, {ID = 2}})
local B = base("B", {{ID = 10}})
local C = base("C", {{ID = 100}, {ID = 200}})
local S1 = (ns.A * ns.B) | (ns.A * ns.C)
local S2 = ns.A * (ns.B | ns.C)
local a, b, c = A.id.key[1]:inverse(1), B.id.key[1]:inverse(10), C.id.key[1]:inverse(100)
local flat = tq.tuple(a, b, c)
local nested = tq.tuple(tq.tuple(a, b), c)
local out = tq.Unit:with_namespace(tq.file_namespace("output"))
out.first_pair = tq.tuple(a, b):is(S1)
out.second_pair = tq.tuple(a, b):is(S2)
out.first_flat = flat:is(S1 * ns.C)
out.first_nested = nested:is(S1 * ns.C)
out.second_flat = flat:is(S2 * ns.C)
out.second_nested = nested:is(S2 * ns.C)
return out
