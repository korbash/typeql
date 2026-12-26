tq.use("k17", {only = {"identifier"}})

local S, I = tq.String, tq.Integer
local f = tq.use("probe_k17").build({
  {tag = "a", ty = tq.product{batch = S, detail = tq.product{line = S, code = I}},
   cols = {BATCH = function(x) return x.batch end, LINE = function(x) return x.detail.line end, CODE = function(x) return x.detail.code end},
   rows = {{BATCH = "A", LINE = "L", CODE = 1, VALUE = 110}, {BATCH = "B", LINE = "L", CODE = 1, VALUE = 220}}},
  {tag = "b", ty = tq.product{batch = S, detail = I},
   cols = {BATCH = function(x) return x.batch end, CODE = function(x) return x.detail end},
   rows = {{BATCH = "A", CODE = 1, VALUE = 11}, {BATCH = "B", CODE = 7, VALUE = 27}}},
}, {props = {tag = S, batch = S, line = S, code = I}, rows = {
  {SEQ = 1, TAG = "a", BATCH = "A", LINE = "L", CODE = 1},
  {SEQ = 2, TAG = "b", BATCH = "A", CODE = 1},
  {SEQ = 3, TAG = "b", BATCH = "B", LINE = "L", CODE = 7},
  {SEQ = 4, TAG = "a", BATCH = "B", LINE = "L", CODE = 1},
  {SEQ = 5, TAG = "a", BATCH = "A", LINE = "L", CODE = 1},
  {SEQ = 6, TAG = "b", BATCH = "A", LINE = "L", CODE = 1},
  {SEQ = 7, TAG = "a", BATCH = "A", CODE = 1},
}})
local p = f.probe
local detail = f.Probe:case{{p.tag:eq("a"), tq.tuple{line = p.line, code = p.code}}, default = p.code}
local x = f.fact(p.tag, tq.tuple{batch = p.batch, detail = detail})
local out = x:image{"t"}
out.v = out.t:with_namespace(f.n).value
out.cnt = f.Probe:count{by = x}
out.sm = p.seq:sum{by = x}
local report = tq.file_namespace("result")
report:with_fields_in(report).Rows = out
return report.Rows:with_namespace(report)
