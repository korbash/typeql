
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
local out = P:with_namespace(O)
out.identifier = p.id.key[1]
out.x = P:case{{p.c:eq(1), P:case{{p.ok, cn(p.at:to_timezone(p.zone):to_day()).name}, default = "n1"}}, {p.c:eq(2), P:case{{p.ok, cn(p.at:to_timezone(p.zone):to_day()).name:upper()}, default = "n2"}}, default = P:case{{p.ok, cn(p.at:to_timezone(p.zone):to_day()).name}, default = "d"}}
return out
