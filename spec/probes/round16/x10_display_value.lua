local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
f.Target._value = f.target.value + 1000
return f.show{t = f.fact(p.tag, p.n)}
