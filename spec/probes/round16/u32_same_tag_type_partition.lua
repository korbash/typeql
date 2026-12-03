local tq = require("typeql")
local KI = tq.product{source = tq.value(tq.String, "i"), native = tq.Integer}
local KP = tq.product{source = tq.value(tq.String, "i"), native = tq.product{a = tq.String, b = tq.String}}
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT", filter = function(t) return t.id:is(KI) end},
  {tag = "i", kind = "pair", table = "T_PAIR", filter = function(t) return t.id:is(KP) end}})
local p = f.probe
return f.show{v = f.fact("i", p.n).value, w = f.fact("i", f.key("pair")).value, z = f.fact(p.tag, p.n).value}
