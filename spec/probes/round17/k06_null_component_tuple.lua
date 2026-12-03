local tq = require("typeql")
local S, I = tq.String, tq.Integer
local f = require("k17")({
  {tag = "p", ty = tq.product{a = S, b = S | nil},
   cols = {A = function(x) return x.a end, B = function(x) return x.b end},
   rows = {{A = "a", B = "b", VALUE = 1}, {A = "a", VALUE = 2}}},
  {tag = "i", ty = I, cols = {ID = function(x) return x end}, rows = {{ID = 1, VALUE = 3}}},
}, {props = {tag = S, a = S, b = S, n = I}, rows = {
  {SEQ = 1, TAG = "p", A = "a", B = "b"},
  {SEQ = 2, TAG = "p", A = "a"},
  {SEQ = 3, TAG = "p", B = "b"},
  {SEQ = 4, TAG = "i", N = 1},
  {SEQ = 5, TAG = "i"},
}})
local p = f.probe
local native = f.Probe:case{{p.tag:eq("p"), tq.tuple{a = p.a, b = p.b}}, default = p.n}
local x = f.fact(p.tag, native)
return f.show{v = x.value}
