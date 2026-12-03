local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "p", kind = "pair", table = "T_PAIR"}, {tag = "d", kind = "deep", table = "T_DEEP"}})
local p = f.probe
return f.show{v = f.fact(p.tag, f.key("deep")).value}
