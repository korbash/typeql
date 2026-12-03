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
local fx = P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("jan2"):or_(P:case{{p.ok, cn(p.at:to_timezone(p.zone):to_day()).name}}:eq("jan1"))
s.V = P:filter(fx)
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = v.id
out.y = cn(v.at:to_timezone(v.zone):to_day()).name
out.z = cn(v.ds:to_date()).name
return out
