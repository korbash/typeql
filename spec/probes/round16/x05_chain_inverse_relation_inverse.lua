
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
f.n.Lab = tq.dimension()
local lab = f.n.Lab:with_namespace(f.n)
lab:declare("id", tq.Integer, {inverse = true})
lab:declare("k", tq.Integer)
lab:declare("name", tq.String)
local t = f.n.Lab:materialized_as{database = "fixture", table = "LAB", key = {"ID"}}
t.ID = lab.id
t.K = lab.k
t.NAME = lab.name
f.physical.LAB = t
lab:require_storage{from = {f.physical.LAB}}
local x1 = f.fact(p.tag, p.n)
local l = lab.id:inverse(x1.value):with_namespace(f.n)
local x2 = f.fact("i", l.k)
return f.show{v = x2.value, nm = l.name}
