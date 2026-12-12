
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
f.n.Tagmap = tq.dimension()
local tm = f.n.Tagmap:with_namespace(f.n)
tm:declare("code", tq.String, {inverse = true})
tm:declare("mapped", tq.String)
local t = f.n.Tagmap:materialized_as{database = "fixture", table = "TAGMAP", key = {"CODE"}}
t.CODE = tm.code
t.MAPPED = tm.mapped
f.physical.TAGMAP = t
tm:require_storage{from = {f.physical.TAGMAP}}
local tag = tm.code:inverse(p.tag):with_namespace(f.n).mapped
return f.show{v = f.fact(tag, p.n).value}
