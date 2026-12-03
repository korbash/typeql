local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = tq.Unit:with_namespace(O)
for i = 1, 20 do out["c" .. i] = G:case{{g.ok, g.at:to_timezone(g.zone):to_day()}}:uniq() end
for i = 1, 20 do out["m" .. i] = G:case{{g.ok, g.big * g.big + i}}:sum() end
return out
