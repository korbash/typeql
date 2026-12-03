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
local fx = cn(P:case{{p.ok, p.at:to_timezone(p.zone):to_day()}}).name:ne("zz")
s.V = P:filter(fx)
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = v.id
out.x = cn(s.V:case{{v.ok, v.at:to_timezone(v.zone):to_day()}}).name
out.y = cn(v.at:to_timezone(v.zone):to_day()).name
return out
