
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}})
local out = f.Target:with_namespace(tq.file_namespace("out"))
out.k = f.target.identifier
out.w = tq.tuple{k = f.target.identifier, v = f.target.value}
out.v = f.target.value
return out
