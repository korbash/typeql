
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}})
local report = tq.use("probe_cube").build
local function roles(input) return {k = input.identifier, src = input.identifier.source} end
return report(f.Target, f.n, roles, {"src", "k"}, {{}, {"src"}, {"src", "k"}},
  {cnt = function(input, key) return input:count{by = key} end,
   total = function(input, key) return input.value:sum{by = key} end})
