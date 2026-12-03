local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "d", kind = "deep", table = "T_DEEP"}})
local p = f.probe
local x = f.fact(p.tag, p.n)
local k = x.value
local out = k:image{"v"}
out.sm = p.seq:sum{by = k}
return out
