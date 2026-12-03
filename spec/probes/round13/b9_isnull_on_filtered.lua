local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w9")(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id:inverse(k):with_namespace(s) end
local function nn(k) return num.id:inverse(k):with_namespace(s) end
local N1, N2, N3 = nn(p.d), nn(p.c), nn(p.v)
s.V = P:filter(p.c:is_not())
local V = s.V
local v = V:with_namespace(s)
local out = V:with_namespace(O)
out.id = v.id
local b = nn(v.d).name
out.x = V:case{{v.ok:is(), "N"}, {v.ok, "T"}, default = "F"}
out.y = V:case{{b:is(), "N"}, {b:eq("one"), "one"}, default = "other"}
return out
