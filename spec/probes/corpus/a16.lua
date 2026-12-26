
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local base = tq.use("probe_support").build(s, dwh)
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
local R, r = base("R", tq.Integer, {route = tq.String | nil, native = tq.Integer | nil}, {
  {ID = 1, ROUTE = "a", NATIVE = 1}, {ID = 2, ROUTE = "b", NATIVE = 1}, {ID = 3, ROUTE = "a", NATIVE = 2},
  {ID = 4, ROUTE = "b", NATIVE = 3}, {ID = 5, ROUTE = "c", NATIVE = 1}, {ID = 6, ROUTE = "a", NATIVE = 9}, {ID = 7}, {ID = 8, ROUTE = "c"}})
local key = tq.tuple{route = r:case{{r.route:eq("a"), r.id.key[1]:literal("a", a)}, {r.route:eq("b"), r.id.key[1]:literal("b", b)}, {r.route:eq("c"), r.id.key[1]:literal("c", c)}}, native = r.native}
s.Big = s.Event:filter(event.amount:gt(15))
local big = s.Big:with_namespace(s)

local out = tq.Unit:with_namespace(O)
out.ce = event.id.key:inverse(key):count()
out.cb = big.id.key:inverse(key):count()
out.ge = R:count{by = event.id.key:inverse(key)}:count()
out.gb = R:count{by = big.id.key:inverse(key)}:count()
return out
