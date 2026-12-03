local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "k", kind = "int", table = "T_INT3"}})
local p = f.probe
return f.show{v = f.fact(p.tag, f.key("int")).value}
