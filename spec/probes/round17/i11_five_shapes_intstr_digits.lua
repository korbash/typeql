tq.use("u16", {only = {"identifier"}})

local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "q", kind = "pairi", table = "T_PAIRI"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local native = f.Probe:case{{p.tag:eq("i"), p.n}, {p.tag:eq("j"), p.n}, {p.tag:eq("s"), p.s}, {p.tag:eq("q"), tq.tuple{a = p.ai, b = p.bi}}, {p.tag:eq("e"), tq.tuple{a = p.a, d = tq.tuple{b = p.b, e = tq.tuple{c = p.c, g = p.s}}}}}
local x = f.fact(p.tag, native)
local out = x:image{"t"}
out.v = out.t:with_namespace(f.n).value
out.cnt = f.Probe:count{by = x}
out.mx = p.seq:max{by = x}
local report = tq.file_namespace("result")
report:with_fields_in(report).Rows = out
return report.Rows:with_namespace(report)
