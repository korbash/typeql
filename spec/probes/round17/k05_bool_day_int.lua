local tq = require("typeql")
local S, I, B, D = tq.String, tq.Integer, tq.Bool, tq.Day
local function day(s) return tq.value(tq.Day, s) end
local f = require("k17")({
  {tag = "b", ty = B, cols = {ID = function(x) return x end}, rows = {{ID = true, VALUE = 1}, {ID = false, VALUE = 2}}},
  {tag = "d", ty = D, cols = {ID = function(x) return x end}, rows = {{ID = day("2024-01-01"), VALUE = 3}, {ID = day("2024-01-02"), VALUE = 4}}},
  {tag = "i", ty = I, cols = {ID = function(x) return x end}, rows = {{ID = 1, VALUE = 5}, {ID = 0, VALUE = 6}}},
}, {props = {tag = S, mode = S, flag = B, dy = D, n = I}, rows = {
  {SEQ = 1, TAG = "b", MODE = "flag", FLAG = true},
  {SEQ = 2, TAG = "b", MODE = "flag", FLAG = false},
  {SEQ = 3, TAG = "b", MODE = "flag"},
  {SEQ = 4, TAG = "d", MODE = "day", DY = day("2024-01-02")},
  {SEQ = 5, TAG = "d", MODE = "day", DY = day("2024-01-03")},
  {SEQ = 6, TAG = "d", MODE = "day"},
  {SEQ = 7, TAG = "i", MODE = "int", N = 1},
  {SEQ = 8, TAG = "i", MODE = "flag", FLAG = true},
  {SEQ = 9, TAG = "b", MODE = "int", N = 1},
  {SEQ = 10, TAG = "i", MODE = "flag", FLAG = false},
  {SEQ = 11, TAG = "b", MODE = "int", N = 0},
  {SEQ = 12, TAG = "i", MODE = "int", N = 0},
}})
local p = f.probe
local native = f.Probe:case{{p.mode:eq("flag"), p.flag}, {p.mode:eq("day"), p.dy}, default = p.n}
local x = f.fact(p.tag, native)
return f.show{v = x.value}
