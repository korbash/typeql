
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}}, {no_from = true})
local p = f.probe
local k = tq.product{source = tq.value(tq.String, "p"), native = tq.product{a = tq.String, b = tq.String}}
f.target:from{f.physical.T_INT}
return f.show{v = f.fact("i", p.n).value}
