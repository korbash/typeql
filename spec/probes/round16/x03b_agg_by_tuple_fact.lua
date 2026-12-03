local tq = require("typeql")
local f = require("u16")({{tag = "d", kind = "deep", table = "T_DEEP"}, {tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local x = f.fact(p.tag, f.key("deep"))
local k = tq.tuple{t = x, tag = p.tag}
local out = k:image{"t", "tag"}
out.v = out.t:with_namespace(f.n).value
out.cnt = f.Probe:count{by = k}
return out
