local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}, {tag = "d", kind = "deep", table = "T_DEEP"}})
local p = f.probe
local native = f.Probe:case{{p.tag:eq("i"), p.n}, {p.tag:eq("p"), tq.tuple{a = p.a, b = p.b}}, {p.tag:eq("d"), tq.tuple{a = p.a, d = tq.tuple{b = p.b, c = p.c}}}}
local x = f.fact(p.tag, native)
local k = x.id
local out = k:image()
out.cnt = f.Probe:count{by = k}
return out
