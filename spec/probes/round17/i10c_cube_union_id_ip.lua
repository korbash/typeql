
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local report = tq.use("probe_cube").build
local function roles(input) return {k = input.identifier} end
return report(f.Target, f.n, roles, {"k"}, {{}, {"k"}},
  {cnt = function(input, key) return input:count{by = key} end,
   total = function(input, key) return input.value:sum{by = key} end})
