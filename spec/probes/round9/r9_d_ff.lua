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
s.V2 = s.V1:filter(cn(v1.at:to_timezone(v1.zone):to_day()).name:ne("zz"))
local v2 = s.V2:with_namespace(s)
local out = s.V2:with_namespace(O)
out.id = v2.id
out.f = cn(v2.ds:to_date()).name
out.g = cn(v2.at:to_timezone(v2.zone):to_day()).name
return out
