local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}})
local report = require("cube")
local function roles(input) return {k = input.id, src = input.id.source} end
return report(f.Target, f.n, roles, {"src", "k"}, {{}, {"src"}, {"src", "k"}},
  {cnt = function(input, key) return input:count{by = key} end,
   total = function(input, key) return input.value:sum{by = key} end})
