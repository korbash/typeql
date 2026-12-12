-- Two probes of one row read the same as-of metric: one timeline of the
-- observations serves both.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Day = tq.dimension()
local d = s.Day:with_namespace(s)
d:declare("day", tq.Integer, {inverse = true})
d:declare("v", tq.Integer | nil)
local t = s.Day:materialized_as{database = "fixture", table = "LW_D", key = {"DAY"}}
t.DAY = d.day
t.V = d.v
dwh.LW_D = t
d:require_storage{from = {dwh.LW_D}}
s.Order = tq.dimension()
local order = s.Order:with_namespace(s)
order:declare("seq", tq.Integer, {inverse = true})
order:declare("src", tq.String)
order:declare("nid", tq.Integer | nil)
local to = s.Order:materialized_as{database = "fixture", table = "LW_O", key = {"SEQ"}}
to.SEQ = order.seq
to.SRC = order.src
to.NID = order.nid
dwh.LW_O = to
order:require_storage{from = {dwh.LW_O}}
local rate = d.v:max{by = d.day}
local out = s.Order:with_namespace(O)
out.seq = order.seq
out.by_seq = rate:asof(order.seq)
out.by_nid = rate:asof(order.nid)
return out
