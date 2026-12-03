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
local key = P:case{{p.ok, cn(p.ds:to_date()).name}}
local I = key:image{"k"}
I.n = P:count{by = key}
I.b = P:case{{p.ok:is(false):and_(p.c:eq(1)), cn(p.ds:to_date()).name}}:max{by = key}
I.t = P:case{{key:eq("jan2"), cn(p.at:to_timezone(p.zone):to_day()).name}}:max{by = key}
return I
