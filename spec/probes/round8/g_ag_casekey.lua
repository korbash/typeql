local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local key = G:case{{g.ok:and_(g.k:ne(3)), g.ds:to_date()}, {g.ok, g.at:to_timezone(g.zone):to_day()}}
local I = key:image{"d"}
I.n = G:count{by = key}
return I
