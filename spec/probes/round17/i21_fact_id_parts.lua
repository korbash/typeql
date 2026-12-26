
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "p", kind = "pair", table = "T_PAIR"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}})
local p = f.probe
local native = f.Probe:case{{p.tag:eq("i"), p.n}, {p.tag:eq("s"), p.s}, {p.tag:eq("p"), tq.tuple{a = p.a, b = p.b}}, {p.tag:eq("e"), tq.tuple{a = p.a, d = tq.tuple{b = p.b, e = tq.tuple{c = p.c, g = p.s}}}}}
local x = f.fact(p.tag, native)
return f.show{identifier = x.identifier, nat = x.identifier.native, src = x.identifier.source}
