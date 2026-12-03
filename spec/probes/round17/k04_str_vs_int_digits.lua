local tq = require("typeql")
local S, I, B = tq.String, tq.Integer, tq.Bool
local f = require("k17")({
  {tag = "i", ty = I, cols = {ID = function(x) return x end}, rows = {{ID = 1, VALUE = 10}, {ID = 2, VALUE = 20}}},
  {tag = "s", ty = S, cols = {ID = function(x) return x end}, rows = {{ID = "1", VALUE = 30}, {ID = "2", VALUE = 40}}},
}, {props = {tag = S, asstr = B, n = I, s = S}, rows = {
  {SEQ = 1, TAG = "i", ASSTR = false, N = 1, S = "1"},
  {SEQ = 2, TAG = "s", ASSTR = true, N = 1, S = "1"},
  {SEQ = 3, TAG = "s", ASSTR = false, N = 1, S = "1"},
  {SEQ = 4, TAG = "i", ASSTR = true, N = 1, S = "1"},
  {SEQ = 5, TAG = "s", ASSTR = true, N = 9, S = "2"},
  {SEQ = 6, TAG = "i", ASSTR = false, N = 2, S = "9"},
  {SEQ = 7, TAG = "i", N = 1, S = "1"},
}})
local p = f.probe
local native = f.Probe:case{{p.asstr, p.s}, default = p.n}
local x = f.fact(p.tag, native)
local out = f.show{v = x.value}
return out
