local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local rows = f.Probe:filter(p.tag:eq("p"))
return f.show({v = f.fact(p.tag, p.n).value}, rows)
