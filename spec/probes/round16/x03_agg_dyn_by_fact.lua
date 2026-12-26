
tq.use("u16", {only = {"identifier"}})
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "d", kind = "deep", table = "T_DEEP"}})
local p = f.probe
local x = f.fact(p.tag, p.n)
local out = x:image{"t"}
out.v = out.t:with_namespace(f.n).value
out.sm = p.seq:sum{by = x}
out.cnt = f.Probe:count{by = x}
out.uq = p.tag:uniq{by = x}
out.av = p.seq:avg{by = x}
out.mn = p.seq:min{by = x}
out.mx = p.seq:max{by = x}
local report = tq.file_namespace("report")
report:with_fields_in(report).Rows = out
return report.Rows:with_namespace(report)
