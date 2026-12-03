local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local v0 = tq.tuple(g.at:to_timezone(g.zone):to_day(), 0)
local v1 = G:case{{g.k:ne(1), tq.tuple(v0, 1)}}
local v2 = G:case{{g.k:ne(2), tq.tuple(v1, 2)}}
local v3 = G:case{{g.k:ne(3), tq.tuple(v2, 3)}}
local v4 = G:case{{g.k:ne(4), tq.tuple(v3, 4)}}
local v5 = G:case{{g.k:ne(5), tq.tuple(v4, 5)}}
local v6 = G:case{{g.k:ne(6), tq.tuple(v5, 6)}}
local v7 = G:case{{g.k:ne(7), tq.tuple(v6, 7)}}
local v8 = G:case{{g.k:ne(8), tq.tuple(v7, 8)}}
local v9 = G:case{{g.k:ne(9), tq.tuple(v8, 9)}}
local v10 = G:case{{g.k:ne(10), tq.tuple(v9, 10)}}
local out = G:with_namespace(O)
out.id = g.id
out.c = G:case{{g.ok, v10}}
return out
