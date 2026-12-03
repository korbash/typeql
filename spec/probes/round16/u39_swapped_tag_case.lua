local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local tag = f.Probe:case{{p.tag:eq("i"), "j"}, {p.tag:eq("j"), "i"}}
return f.show{v = f.fact(tag, p.n).value}
