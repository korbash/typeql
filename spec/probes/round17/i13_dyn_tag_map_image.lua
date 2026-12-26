tq.use("u16", {only = {"identifier"}})

local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "s", kind = "str", table = "T_STR"}})
local p = f.probe
local tag = f.Probe:case{{p.tag:eq("i"), p.seq:literal("j", tq.String)}, {p.tag:eq("j"), p.seq:literal("i", tq.String)}, default = p.tag}
local native = f.Probe:case{{p.tag:eq("s"), p.s}, default = p.n}
local x = f.fact(tag, native)
local out = x:image{"t"}
out.v = out.t:with_namespace(f.n).value
out.cnt = f.Probe:count{by = x}
local report = tq.file_namespace("result")
report:with_fields_in(report).Rows = out
return report.Rows:with_namespace(report)
