local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "d", kind = "deep", table = "T_DEEP"}})
local p = f.probe
local x = f.fact(p.tag, p.n)
local out = x:image{"t"}
out.v = out.t:with_namespace(f.n).value
return out
