tq.use("u16", {only = {"identifier"}})

local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}})
local report = tq.use("probe_cube").build
local function roles(input) return {t = f.fact(input.tag, input:case{{input.tag:eq("e"), tq.tuple{a = input.a, d = tq.tuple{b = input.b, e = tq.tuple{c = input.c, g = input.s}}}}, default = input.n})} end
return report(f.Probe, f.n, roles, {"t"}, {{}, {"t"}},
  {cnt = function(input, key) return input:count{by = key} end})
