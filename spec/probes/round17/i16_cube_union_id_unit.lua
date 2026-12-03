local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}})
local k = f.Target:case{{f.target.value:gt(500), f.target.id}, default = tq.unit}
local key = tq.tuple{k = k, z = f.target.id.source}
local out = key:image()
out.cnt = f.Target:count{by = key}
return out
