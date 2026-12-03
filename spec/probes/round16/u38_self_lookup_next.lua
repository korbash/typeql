local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local t = f.target
local out = f.Target:with_namespace(tq.file_namespace("out"))
out.v = t.value
out.nxt = f.fact(t.id.source, t.id.native + 1).value
return out
