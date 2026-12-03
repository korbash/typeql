local tq = require("typeql")
local f = require("u16")({{tag = "d", kind = "deep", table = "T_DEEP"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
return f.show{v = f.fact(p.tag, f.key("deep")).value}
