
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
f.n.Tagmap = tq.dimension{key = tq.String}
local tm = f.n.Tagmap:with_namespace(f.n)
tm.code = tm.id.key[1]
tm:declare("mapped", tq.String)
local t = f.n.Tagmap:materialized_as{database = "fixture", table = "TAGMAP", key = {"CODE"}}
t.CODE = tm.id.key[1]
t.MAPPED = tm.mapped
f.physical.TAGMAP = t
tm:require_storage{from = {f.physical.TAGMAP}}
local tag = tm.id.key[1]:inverse(p.tag):with_namespace(f.n).mapped
return f.show{v = f.fact(tag, p.n).value}
