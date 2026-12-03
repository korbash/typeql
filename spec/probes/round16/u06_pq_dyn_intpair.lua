local tq = require("typeql")
local f = require("u16")({{tag = "p", kind = "pair", table = "T_PAIR"}, {tag = "q", kind = "pairi", table = "T_PAIRI"}})
local p = f.probe
return f.show{v = f.fact(p.tag, f.key("pairi")).value}
