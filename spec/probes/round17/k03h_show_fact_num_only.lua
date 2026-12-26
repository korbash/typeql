tq.use("k17", {only = {"identifier"}})

local f = tq.use("probe_k17").build({
  {tag = "n", ty = tq.Number, cols = {ID = function(x) return x end}, rows = {{ID = 2.5, VALUE = 5}, {ID = 1.0, VALUE = 6}}},
  {tag = "m", ty = tq.Number, cols = {ID = function(x) return x end}, rows = {{ID = 1.0, VALUE = 7}}},
}, {primary = true, props = {tag = tq.String, xi = tq.Integer}, rows = {{SEQ = 1, TAG = "n", XI = 1}, {SEQ = 2, TAG = "m", XI = 1}}})
local p = f.probe
return f.show{t = f.fact(p.tag, p.xi).identifier}
