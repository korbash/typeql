local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "d", kind = "deep", table = "T_DEEP"}})
local p = f.probe
f.Probe:with_namespace(f.n).hit = f.fact(p.tag, p.n).value
local q = f.Probe:with_namespace(f.n)
return f.show({v = q.hit}, q.hit:defined())
