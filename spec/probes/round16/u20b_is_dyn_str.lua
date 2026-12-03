local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}})
local p = f.probe
return f.show{v = f.fact(p.tag, f.key("str")).value}
