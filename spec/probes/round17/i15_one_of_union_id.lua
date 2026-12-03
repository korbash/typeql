local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "s", kind = "str", table = "T_STR"}, {tag = "e", kind = "deep3", table = "T_DEEP3"}})
local k1 = tq.tuple{k = f.target.id, z = f.target.id.source}
local a = k1:image()
a.cnt = f.Target:count{by = k1}
local k0 = tq.tuple{k = f.target.value:literal("x", tq.String), z = f.target.id.source}
local b = k0:image()
b.cnt = f.Target:count{by = k0}
local rows = tq.one_of{a, b}
rows.k = rows:case{{rows:is(a), a.k}, {rows:is(b), b.k}}
rows.cnt = rows:case{{rows:is(a), a.cnt}, {rows:is(b), b.cnt}}
return rows
