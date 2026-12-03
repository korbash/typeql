local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "k", kind = "int", table = "T_INT3"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
return f.show{v00 = f.fact(p.tag, p.n + 0).value, v01 = f.fact(p.tag, p.n + 1).value, v02 = f.fact(p.tag, p.n + 2).value, v03 = f.fact(p.tag, p.n + 3).value, v04 = f.fact(p.tag, p.n + 4).value, v05 = f.fact(p.tag, p.n + 5).value, v06 = f.fact(p.tag, p.n + 6).value, v07 = f.fact(p.tag, p.n + 7).value}
