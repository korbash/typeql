local tq = require("typeql")
local f = require("u16")({{tag = "n", kind = "num", table = "T_NUM"}, {tag = "i", kind = "int", table = "T_INT"}})
local p = f.probe
return f.show{v = f.fact("n", p.n + 0.5).value, w = f.fact("n", p.n * 1.0).value}
