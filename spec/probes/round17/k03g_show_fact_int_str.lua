tq.use("k17", {only = {"identifier"}})

local f = tq.use("probe_k17").build({
  {tag = "i", ty = tq.Integer, cols = {ID = function(x) return x end}, rows = {{ID = 1, VALUE = 3}}},
  {tag = "s", ty = tq.String, cols = {ID = function(x) return x end}, rows = {{ID = "1", VALUE = 5}}},
}, {props = {tag = tq.String, xi = tq.Integer}, rows = {{SEQ = 1, TAG = "i", XI = 1}, {SEQ = 2, TAG = "s", XI = 1}}})
local p = f.probe
return f.show{t = f.fact(p.tag, p.xi)}
