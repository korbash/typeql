
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
s.V0 = P:filter(p.ok:eq(false):and_(p.c:eq(1)))
local v0 = s.V0:with_namespace(s)
s.V1 = s.V0:filter(cn(v0.ds:to_date()).name:ne("jan3"))
local v1 = s.V1:with_namespace(s)
local out = s.V1:with_namespace(O)
out.identifier = v1.id.key[1]
out.f = cn(v1.ds:to_date()).name
out.g = v1.ds:to_date()
return out
