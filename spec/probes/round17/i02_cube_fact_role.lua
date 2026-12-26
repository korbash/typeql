tq.use("u16", {only = {"identifier"}})

local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "p", kind = "pair", table = "T_PAIR"}, {tag = "d", kind = "deep", table = "T_DEEP"}})
local p = f.probe
local native = f.Probe:case{{p.tag:eq("i"), p.n}, {p.tag:eq("s"), p.s}, {p.tag:eq("p"), tq.tuple{a = p.a, b = p.b}}, {p.tag:eq("d"), tq.tuple{a = p.a, d = tq.tuple{b = p.b, c = p.c}}}}
local x = f.fact(p.tag, native)
local report = tq.use("probe_cube").build
local function roles(input) return {t = f.fact(input.tag, input:case{{input.tag:eq("i"), input.n}, {input.tag:eq("s"), input.s}, {input.tag:eq("p"), tq.tuple{a = input.a, b = input.b}}, {input.tag:eq("d"), tq.tuple{a = input.a, d = tq.tuple{b = input.b, c = input.c}}}})} end
return report(f.Probe, f.n, roles, {"t"}, {{}, {"t"}},
  {cnt = function(input, key) return input:count{by = key} end,
   total = function(input, key) return input.seq:sum{by = key} end})
