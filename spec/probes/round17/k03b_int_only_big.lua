local tq = require("typeql")
local S, I, N, B = tq.String, tq.Integer, tq.Number, tq.Bool
local f = require("k17")({
  {tag = "i", ty = I, cols = {ID = function(x) return x end},
   rows = {{ID = 9007199254740992, VALUE = 1}, {ID = 9007199254740993, VALUE = 2}, {ID = 1, VALUE = 3}}},
  {tag = "n", ty = N, cols = {ID = function(x) return x end},
   rows = {{ID = 1.0, VALUE = 4}, {ID = 2.5, VALUE = 5}}},
}, {props = {tag = S, xi = I}, rows = {
  {SEQ = 1, TAG = "i", XI = 9007199254740993},
  {SEQ = 2, TAG = "i", XI = 9007199254740992},
  {SEQ = 3, TAG = "n", XI = 1},
  {SEQ = 4, TAG = "i", XI = 9007199254740991},
}})
local p = f.probe
return f.show{v = f.fact(p.tag, p.xi).value}
