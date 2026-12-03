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
local out = G:with_namespace(O)
out.id = g.id
out.c = G:case{{g.ok, v5}}
return out
