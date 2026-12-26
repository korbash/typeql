
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local a, b, c = tq.value(tq.String, "a"), tq.value(tq.String, "b"), tq.value(tq.String, "c")
s.Event = tq.dimension{key = tq.product{route = a | b | c, native = tq.Integer}}
local event = s.Event:with_namespace(s)

event:declare("amount", tq.Integer)
event:declare("code", tq.String | nil)
local function part(route, rows)
  local population = s.Event:filter(event.id.key.route:eq(route))
  local t = tq.catalog{schema = population, rows = rows}
  t.ID, t.AMOUNT, t.CODE = event.id.key.native, event.amount, event.code
  dwh["EV_" .. route] = t
  return dwh["EV_" .. route]
end
event:require_storage{from = {
  part("a", {{ID = 1, AMOUNT = 10, CODE = "x"}, {ID = 2, AMOUNT = 20, CODE = "y"}}),
  part("b", {{ID = 1, AMOUNT = 30, CODE = "z"}, {ID = 3, AMOUNT = 5}}),
  part("c", {{ID = 1, AMOUNT = 99, CODE = "w"}}),
}}
local R, r = base("R", tq.Integer, {route = tq.String | nil, native = tq.Integer | nil, code = tq.String | nil}, {
  {ID = 1, ROUTE = "a", NATIVE = 1, CODE = "x"}, {ID = 2, ROUTE = "b", NATIVE = 1, CODE = "z"}, {ID = 3, ROUTE = "a", NATIVE = 2, CODE = "y"},
  {ID = 4, ROUTE = "b", NATIVE = 3}, {ID = 5, ROUTE = "c", NATIVE = 1, CODE = "w"}, {ID = 6, ROUTE = "a", NATIVE = 9}, {ID = 7}})
s.Big = s.Event:filter(event.amount:gt(15))
local big = s.Big:with_namespace(s)
local key = tq.tuple{route = r:case{{r.route:eq("a"), r.id.key[1]:literal("a", a)}, {r.route:eq("b"), r.id.key[1]:literal("b", b)}, {r.route:eq("c"), r.id.key[1]:literal("c", c)}}, native = r.native}
local key = tq.tuple{route = r:case{{r.route:eq("a"), r.id.key[1]:literal("a", a)}, {r.route:eq("b"), r.id.key[1]:literal("b", b)}}, native = r.native}
local ev = event.id.key:inverse(key)
local out = R:with_namespace(O)
out.identifier = r.id.key[1]
out.rn = ev:with_namespace(s).amount:row_number{order_by = r.id.key[1]}
out.lag = ev:lag{order_by = r.id.key[1]}
return out
