local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Day = tq.dimension()
local d = s.Day:with_namespace(s)
d:declare("day", tq.Integer, {inverse = true})
d:declare("v", tq.Integer | nil)
local td = s.Day:materialized_as{database = "fixture", table = "RP_D", key = {"DAY"}}
td.DAY = d.day
td.V = d.v
dwh.RP_D = td
d:require_storage{from = {dwh.RP_D}}
s.P = tq.dimension()
local p = s.P:with_namespace(s)
p:declare("seq", tq.Integer, {inverse = true})
p:declare("p1", tq.Integer | nil)
p:declare("p2", tq.Integer | nil)
p:declare("k", tq.String)
local tp = s.P:materialized_as{database = "fixture", table = "RP_P", key = {"SEQ"}}
tp.SEQ = p.seq
tp.P1 = p.p1
tp.P2 = p.p2
tp.K = p.k
dwh.RP_P = tp
p:require_storage{from = {dwh.RP_P}}
local rate = d.v:max{by = d.day}
-- different fallbacks: separate timelines.
local out = s.P:with_namespace(O)
out.seq = p.seq
out.a1 = rate:asof(p.p1)
out.a2 = rate:asof(p.p2, {fallback = "next"})
return out
