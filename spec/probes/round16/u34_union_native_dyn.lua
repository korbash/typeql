local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local nat = f.Probe:case{{p.tag:eq("p"), f.key("pair")}, default = p.n}
return f.show{v = f.fact(p.tag, nat).value}
