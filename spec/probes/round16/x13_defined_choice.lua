local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local a = f.fact("i", p.n)
local b = f.fact("j", p.n)
return f.show{v = f.Probe:case{{a:is_not(), a.value}, default = b.value}}
