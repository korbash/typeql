local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}, {tag = "s", kind = "str", table = "T_STR"}})
local p = f.probe
local tag = f.Probe:case{{p.tag:eq("i"), p.seq:literal("j", tq.String)}, {p.tag:eq("j"), p.seq:literal("i", tq.String)}, default = p.tag}
local native = f.Probe:case{{p.tag:eq("s"), p.s}, default = p.n}
local x = f.fact(tag, native)
local out = x:image{"t"}
out.v = out.t:with_namespace(f.n).value
out.cnt = f.Probe:count{by = x}
return out
