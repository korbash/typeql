-- A lookup by a key computed from another lookup (an aggregate read at the
-- current row). Several stages read the found fact: each link of the chain
-- is joined once, below all of them.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Day = tq.dimension{key = tq.Integer}
local d = s.Day:with_namespace(s)
d.day = d.id.key[1]
d:declare("v", tq.Integer | nil)
local t = s.Day:materialized_as{database = "fixture", table = "LW_D", key = {"DAY"}}
t.DAY = d.id.key[1]
t.V = d.v
dwh.LW_D = t
d:require_storage{from = {dwh.LW_D}}
s.Order = tq.dimension{key = tq.Integer}
local order = s.Order:with_namespace(s)
order.seq = order.id.key[1]
order:declare("src", tq.String)
order:declare("nid", tq.Integer | nil)
local to = s.Order:materialized_as{database = "fixture", table = "LW_O", key = {"SEQ"}}
to.SEQ = order.id.key[1]
to.SRC = order.src
to.NID = order.nid
dwh.LW_O = to
order:require_storage{from = {dwh.LW_O}}
local last = order.nid:max{by = order.src}:at(order.src)
order.day = d.id.key[1]:inverse(last)
local found = order.day:with_namespace(s)
local out = s.Order:with_namespace(O)
out.seq = order.seq
out.v = found.v
out.by_src = found.v:sum{by = order.src}:at(order.src)
out.by_nid = found.v:count{by = order.nid}:at(order.nid)
return out
