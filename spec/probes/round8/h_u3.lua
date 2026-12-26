
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.A = G:filter(g.ok:and_(g.k:eq(1)))
s.B = G:filter(g.ok:and_(g.k:eq(3)))
s.C = G:filter(g.ok:is(true):not_())
s.U = s.A | s.B | s.C
local u = s.U:with_namespace(s)
local out = s.U:with_namespace(O)
out.identifier = u.id.key[1]
out.f = s.U:case{{u.ok:is(true), u.ds:to_date()}, default = u.s}
return out
