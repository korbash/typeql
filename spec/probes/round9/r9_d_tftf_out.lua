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
s.V0 = P:filter(p.ok)
local v0 = s.V0:with_namespace(s)
s.V1 = s.V0:filter(cn(v0.ds:to_date()).name:ne("jan3"))
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.c:ne(3))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(cn(v2.at:to_timezone(v2.zone):to_day()).name:ne("zz"))
local v3 = s.V3:with_namespace(s)
local out = s.V3:with_namespace(O)
out.id = v3.id
out.f = cn(v3.ds:to_date()).name
out.g = s.V3:case{{v3.c:eq(1), cn(v3.at:to_timezone(v3.zone):to_day()).name}, default = cn(v3.ds:to_date()).name:upper()}
return out
