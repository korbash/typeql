
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.A = G:filter(g.ok:and_(g.k:eq(1)))
s.B = G:filter(g.ok:and_(g.k:eq(3)))
s.U = s.A | s.B
local u = s.U:with_namespace(s)
local out = s.U:with_namespace(O)
out.identifier = u.id.key[1]
out.f = u.ds:to_date()
out.m = (u.big * 2)
return out
