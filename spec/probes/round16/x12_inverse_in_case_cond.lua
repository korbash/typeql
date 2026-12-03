local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local x = f.fact(p.tag, p.n)
return f.show{c = f.Probe:case{{x.value:gt(150), "hi"}, default = "lo"}}
