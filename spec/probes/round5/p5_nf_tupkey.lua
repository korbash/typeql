local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.V1 = G:filter(g.ok)
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.ds:to_date():is_not())
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.at:to_timezone(v2.zone):to_day():is_not())
local v3 = s.V3:with_namespace(s)
local key = tq.tuple(v3.at:to_timezone(v3.zone):to_day(), v3.ds:to_date())
local I = key:image{"a", "b"}
I.n = s.V3:count{by = key}
return I
