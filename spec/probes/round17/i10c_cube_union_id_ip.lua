local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local report = require("cube")
local function roles(input) return {k = input.id} end
return report(f.Target, f.n, roles, {"k"}, {{}, {"k"}},
  {cnt = function(input, key) return input:count{by = key} end,
   total = function(input, key) return input.value:sum{by = key} end})
