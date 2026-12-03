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
local out = P:with_namespace(O)
out.id = p.id
out.x = p.ok:choose(cn(p.ds:to_date()).name, "n")
out.y = P:case{{p.ok:choose(cn(p.ds:to_date()).name, "n"):eq("jan2"), cn(p.at:to_timezone(p.zone):to_day()).name}}
out.b = P:case{{p.ok:eq(false):and_(p.c:eq(1)), cn(p.ds:to_date()).name}}
return out
