local tq = require("typeql")
local I, N = tq.Integer, tq.Number
local f = require("k17")({
  {tag = "i", ty = I, cols = {ID = function(x) return x end},
   rows = {{ID = 9007199254740993, VALUE = 2}, {ID = 1, VALUE = 3}}},
  {tag = "n", ty = N, cols = {ID = function(x) return x end},
   rows = {{ID = 1.0, VALUE = 4}, {ID = 2.5, VALUE = 5}}},
}, {props = {}, rows = {{SEQ = 1}}})
local out = f.Target:with_namespace(tq.file_namespace("out"))
out.k = f.target.id
out.nat = f.target.id.native
out.v = f.target.value
return out
