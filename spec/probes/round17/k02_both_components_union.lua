local tq = require("typeql")
local S, I = tq.String, tq.Integer
local f = require("k17")({
  {tag = "a", ty = tq.product{batch = S, line = S},
   cols = {BATCH = function(x) return x.batch end, LINE = function(x) return x.line end},
   rows = {{BATCH = "A", LINE = "L", VALUE = 110}, {BATCH = "1", LINE = "1", VALUE = 111}}},
  {tag = "b", ty = I, cols = {ID = function(x) return x end},
   rows = {{ID = 1, VALUE = 11}, {ID = 7, VALUE = 17}}},
}, {props = {kind = I, batch = S, line = S, code = I}, rows = {
  {SEQ = 1, KIND = 1, BATCH = "A", LINE = "L", CODE = 1},
  {SEQ = 2, KIND = 2, BATCH = "A", LINE = "L", CODE = 1},
  {SEQ = 3, KIND = 2, CODE = 7},
  {SEQ = 4, BATCH = "A", LINE = "L", CODE = 1},
  {SEQ = 5, KIND = 3, BATCH = "1", LINE = "1", CODE = 1},
  {SEQ = 6, KIND = 1, BATCH = "1", LINE = "1", CODE = 7},
  {SEQ = 7, KIND = 2},
}})
local p = f.probe
local src = f.Probe:case{{p.kind:eq(1), p.seq:literal("a", tq.String)}, {p.kind:eq(2), p.seq:literal("b", tq.String)}}
local native = f.Probe:case{{p.kind:eq(1), tq.tuple{batch = p.batch, line = p.line}}, {p.kind:eq(2), p.code}}
return f.show{v = f.fact(src, native).value}
