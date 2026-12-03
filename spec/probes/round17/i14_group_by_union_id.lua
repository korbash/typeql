local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}})
local k = tq.tuple{src = f.target.id.source, k = f.target.id}
local out = k:image()
out.cnt = f.Target:count{by = k}
out.total = f.target.value:sum{by = k}
return out
