
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
s.V0 = P:filter(p.ok:or_(p.c:eq(2)))
local v0 = s.V0:with_namespace(s)
s.V1 = s.V0:filter(v0.c:ne(2):and_(cn(v0.ds:to_date()).name:ne("jan3")))
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(cn(v1.at:to_timezone(v1.zone):to_day()).name:ne("zz"))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(nn(v2.ns:to_number()).name:ne("zz"))
local v3 = s.V3:with_namespace(s)
s.V4 = s.V3:filter(nn(v3.v / v3.d).name:ne("zz"))
local v4 = s.V4:with_namespace(s)
s.V5 = s.V4:filter(nn(v4.d).name:ne("zz"))
local v5 = s.V5:with_namespace(s)
local out = s.V5:with_namespace(O)
out.identifier = v5.id.key[1]
out.f = cn(v5.ds:to_date()).name
return out
