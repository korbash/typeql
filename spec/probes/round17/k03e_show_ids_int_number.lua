
local I, N = tq.Integer, tq.Number
local f = tq.use("probe_k17").build({
  {tag = "i", ty = I, cols = {ID = function(x) return x end},
   rows = {{ID = 9007199254740993, VALUE = 2}, {ID = 1, VALUE = 3}}},
  {tag = "n", ty = N, cols = {ID = function(x) return x end},
   rows = {{ID = 1.0, VALUE = 4}, {ID = 2.5, VALUE = 5}}},
}, {primary = true, props = {}, rows = {{SEQ = 1}}})
local out = f.Target:with_namespace(tq.file_namespace("out"))
out.k = f.target.identifier
out.nat = f.target.identifier.native
out.v = f.target.value
return out
