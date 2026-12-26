
local KI = tq.product{source = tq.value(tq.String, "i"), native = tq.Integer}
local KP = tq.product{source = tq.value(tq.String, "i"), native = tq.product{a = tq.String, b = tq.String}}
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT", filter = function(t) return t.identifier:is(KI) end},
  {tag = "i", kind = "pair", table = "T_PAIR", filter = function(t) return t.identifier:is(KP) end}})
local p = f.probe
return f.show{v = f.fact("i", p.n).value, w = f.fact("i", f.key("pair")).value, z = f.fact(p.tag, p.n).value}
