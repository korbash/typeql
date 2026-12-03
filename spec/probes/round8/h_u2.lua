local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.A = G:filter(g.ok:and_(g.k:eq(1)))
s.B = G:filter(g.ok:and_(g.k:eq(3)))
s.U = s.A | s.B
local u = s.U:with_namespace(s)
s.V = s.U:filter(u.ds:to_date():gt(tq.value(tq.Day, "2026-01-01")))
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = v.id
out.f = v.at:to_timezone(v.zone):to_day()
return out
