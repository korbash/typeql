local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "d", kind = "deep", table = "T_DEEP"}})
local p = f.probe
local x = f.fact(p.tag, p.n)
local out = x:image{"t"}
out.v = out.t:with_namespace(f.n).value
out.sm = p.seq:sum{by = x}
out.cnt = f.Probe:count{by = x}
out.uq = p.tag:uniq{by = x}
out.av = p.seq:avg{by = x}
out.mn = p.seq:min{by = x}
out.mx = p.seq:max{by = x}
return out
