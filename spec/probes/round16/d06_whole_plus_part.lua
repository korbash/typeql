
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}}, {skip_requirement = true})
local p = f.probe
f.target:declare("extra", tq.Integer | nil)
local w = f.Target:materialized_as{database = "fixture", table = "T_IJ", key = {"TAG", "ID"}}
w.TAG = f.target.identifier.source
w.ID = f.target.identifier.native
w.VALUE = f.target.extra
f.physical.T_W = w
f.target:require_storage{from = {f.physical.T_INT, f.physical.T_INT2, f.physical.T_W}}
return f.show{v = f.fact(p.tag, p.n).value, x = f.fact(p.tag, p.n).extra}
