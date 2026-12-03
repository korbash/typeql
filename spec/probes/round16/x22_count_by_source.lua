local tq = require("typeql")
local f = require("u16")({{tag = "d", kind = "deep", table = "T_DEEP"}, {tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local k = f.target.id.source
local out = k:image{"src"}
out.cnt = f.Target:count{by = k}
out.sm = f.target.value:sum{by = k}
return out
