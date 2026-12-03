local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local x = f.fact(p.tag, p.n)
local out = f.Target:with_namespace(tq.file_namespace("out"))
out.v = f.target.value
out.hits = f.Probe:count{by = x}
return out
