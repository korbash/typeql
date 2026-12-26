tq.use("u16", {only = {"identifier"}})

local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "p", kind = "pair", table = "T_PAIR"}, {tag = "d", kind = "deep", table = "T_DEEP"}})
local p = f.probe
local native = f.Probe:case{{p.tag:eq("i"), p.n}, {p.tag:eq("s"), p.s}, {p.tag:eq("p"), tq.tuple{a = p.a, b = p.b}}, {p.tag:eq("d"), tq.tuple{a = p.a, d = tq.tuple{b = p.b, c = p.c}}}}
local x = f.fact(p.tag, native)
-- publish relation Probe.hit on the probe and aggregate Targets reached
f.probe.hit = x
local hit = f.probe.hit
local out = hit:image{"t"}
out.cnt = f.Probe:count{by = hit}
out.v = out.t:with_namespace(f.n).value
local report = tq.file_namespace("result")
report:with_fields_in(report).Rows = out
return report.Rows:with_namespace(report)
