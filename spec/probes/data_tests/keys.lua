-- Row keys: a composite image key with a nullable component, an explicit
-- composite key on a table without a storage requirement, single-row tables with 0, 1 and
-- 2 rows, an explicit single key.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
tq.set_default_namespace(n)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)
Deal.identifier = Deal.id.key[1]
Deal:declare("buyer", tq.Integer)
Deal:declare("channel", tq.String | nil)
local d = n.Deal:materialized_as{database = "fixture", table = "RV_K_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER = Deal.buyer
d.CHANNEL = Deal.channel
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
local key = tq.tuple{buyer = Deal.buyer, channel = Deal.channel}
local Pairs = key:image()
Pairs.deals = n.Deal:count{by = key}
n.Pairs = Pairs
local p = n.Pairs:materialized_as{database = "fixture", table = "RV_K_PAIRS"}
p.BUYER = p.buyer
p.CHANNEL = p.channel
p.DEALS = p.deals
w.PAIRS = p
n.Ev = tq.dimension{key = tq.Integer}
local Ev = n.Ev:with_namespace(n)
Ev:declare("a", tq.Integer)
Ev:declare("b", tq.String | nil)
local e = n.Ev:materialized_as{database = "fixture", table = "RV_K_EV", key = {"A", "B"}}
e.A = Ev.a
e.B = Ev.b
w.EV = e
n.Tick = tq.dimension{key = tq.Integer}
local Tick = n.Tick:with_namespace(n)
Tick:declare("code", tq.String)
local t = n.Tick:materialized_as{database = "fixture", table = "RV_K_TICK", key = {"CODE"}}
t.CODE = Tick.code
w.TICK = t
for i, name in ipairs({"T0", "T1", "T2"}) do
  local total = tq.Unit:materialized_as{database = "fixture", table = "RV_K_" .. name}
  total.N = n.Deal:count()
  w[name] = total
end
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
