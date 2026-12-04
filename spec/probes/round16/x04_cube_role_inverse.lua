
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local report = tq.use("probe_cube").build
local function roles(input) return {v = f.fact(input.tag, input.n).value} end
return report(f.Probe, f.n, roles, {"v"}, {{}, {"v"}},
  {total = function(input, key) return input.seq:sum{by = key} end,
   cnt = function(input, key) return input:count{by = key} end})
