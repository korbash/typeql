local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local nat = f.Probe:case{{p.n:gt(2), p.n - 1}, default = p.n}
return f.show{v = f.fact(p.tag, nat).value}
