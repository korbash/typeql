
tq.use("u16", {only = {"identifier"}})
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local x = f.fact(p.tag, p.n)
local out = x:image{"t"}
out.v = out.t:with_namespace(f.n).value
local report = tq.file_namespace("report")
report:with_fields_in(report).Rows = out
return report.Rows:with_namespace(report)
