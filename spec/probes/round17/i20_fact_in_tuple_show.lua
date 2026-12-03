local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local native = f.Probe:case{{p.tag:eq("p"), tq.tuple{a = p.a, b = p.b}}, default = p.n}
local x = f.fact(p.tag, native)
return f.show{w = tq.tuple{id = x.id, v = x.value}, id = x.id}
