local tq = require("typeql")
local f = require("u16")({{tag = "e", kind = "deep3", table = "T_DEEP3"}, {tag = "i", kind = "int", table = "T_INT"}})
local p = f.probe
return f.show{v = f.fact(p.tag, f.key("deep3")).value}
