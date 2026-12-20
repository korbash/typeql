
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
return f.show{v = f.target.identifier:inverse(tq.tuple{native = p.n, source = p.tag}):with_namespace(f.n).value}
