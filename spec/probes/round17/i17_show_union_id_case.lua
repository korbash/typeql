local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}})
local out = f.Target:with_namespace(tq.file_namespace("out"))
out.k = f.target.id
out.w = tq.tuple{k = f.target.id, v = f.target.value}
out.v = f.target.value
return out
