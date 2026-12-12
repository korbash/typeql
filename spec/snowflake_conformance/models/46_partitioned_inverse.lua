
local n = tq.namespace("partitioned_inverse")
tq.use(n)
tq.set_default_namespace(n)
local a, b = tq.value(tq.String, "a"), tq.value(tq.String, "b")
n.Event = tq.dimension()
local event = n.Event:with_namespace(n)
event:declare("id", tq.product{route = a | b, native = tq.Integer}, {inverse = true})
event:declare("amount", tq.Integer)
local function part(route, rows)
  local population = n.Event:filter(event.id.route:eq(route))
  local table = tq.catalog{schema = population, rows = rows}
  table.ID, table.AMOUNT = event.id.native, event.amount
  n[route] = table
  return n[route]
end
event:require_storage{from = {
  part("a", {{ID = 1, AMOUNT = 10}, {ID = 2, AMOUNT = 20}}),
  part("b", {{ID = 1, AMOUNT = 30}}),
}}
event.routed = event:case{{event.id.route:eq("b"), event.amount + 1}, default = event.amount}

n.Ref = tq.dimension()
local ref = n.Ref:with_namespace(n)
ref:declare("id", tq.Integer, {inverse = true})
ref:declare("native", tq.Integer | nil)
local rows = tq.catalog{schema = n.Ref, rows = {{ID = 1, NATIVE = 1}, {ID = 2, NATIVE = 2}, {ID = 3}}}
rows.ID, rows.NATIVE = ref.id, ref.native
n.Refs = rows
ref:require_storage{from = {n.Refs}}
local key = tq.tuple{route = ref.id:literal("b", b), native = ref.native}
local out = n.Ref:with_namespace(tq.file_namespace("output"))
out.ref_id = ref.id
out.value = event.id:inverse(key):with_namespace(n).routed
return out
