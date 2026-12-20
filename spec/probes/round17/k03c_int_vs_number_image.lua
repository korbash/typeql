tq.use("k17", {only = {"identifier"}})

local S, I, N, B = tq.String, tq.Integer, tq.Number, tq.Bool
local f = tq.use("probe_k17").build({
  {tag = "i", ty = I, cols = {ID = function(x) return x end},
   rows = {{ID = 9007199254740992, VALUE = 1}, {ID = 9007199254740993, VALUE = 2}, {ID = 1, VALUE = 3}}},
  {tag = "n", ty = N, cols = {ID = function(x) return x end},
   rows = {{ID = 1.0, VALUE = 4}, {ID = 2.5, VALUE = 5}}},
}, {primary = true, props = {tag = S, usenum = B, xi = I, xn = N}, rows = {
  {SEQ = 1, TAG = "i", USENUM = false, XI = 9007199254740993},
  {SEQ = 2, TAG = "i", USENUM = false, XI = 9007199254740992},
  {SEQ = 3, TAG = "n", USENUM = false, XI = 1},
  {SEQ = 4, TAG = "i", USENUM = true, XN = 1.0},
  {SEQ = 5, TAG = "n", USENUM = true, XN = 2.5},
  {SEQ = 6, TAG = "i", USENUM = true, XN = 2.5},
  {SEQ = 7, TAG = "i", USENUM = false, XI = 9007199254740991},
  {SEQ = 8, TAG = "n", USENUM = false, XI = 9007199254740993},
}})
local p = f.probe
local native = f.Probe:case{{p.usenum, p.xn}, default = p.xi}
local x = f.fact(p.tag, native)
local out = x:image()
out.t = f.target.identifier
out.v = f.target.value
out.cnt = f.Probe:count{by = x}
local report = tq.file_namespace("result")
report:with_fields_in(report).Rows = out
return report.Rows:with_namespace(report)
