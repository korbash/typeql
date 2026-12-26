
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
out.a = cn(P:case{{p.ok:and_(p.c:eq(1)), p.at:to_timezone(p.zone):to_day()}}).name
out.b = cn(P:case{{p.ok:and_(p.c:eq(2)), p.at:to_timezone(p.zone):to_day()}}).name
out.d = cn(P:case{{p.ok:and_(p.c:eq(3)), p.at:to_timezone(p.zone):to_day()}}).name
return out
