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
local key = P:case{{p.ok, cn(p.at:to_timezone(p.zone):to_day()).name}, {p.c:eq(2), cn(p.at:to_timezone(p.zone):to_day()).name:upper()}}
local I = key:image{"k"}
I.n = P:count{by = key}
I.s = p.v:sum{by = key}
return I
