local tq = require("typeql")
local f = require("u16")({{tag = "d", kind = "deep", table = "T_DEEP"}, {tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local out = f.Target:with_namespace(tq.file_namespace("out"))
out.src = f.target.id.source
out.v = f.target.value
return out
