
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
s.V0 = P:filter(p.v:ne(1000))
local v0 = s.V0:with_namespace(s)
s.V1 = s.V0:filter(v0.ok:choose(cn(v0.ds:to_date()).name:ne("z1"), false))
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.v:ne(1002))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.ok:choose(cn(v2.ds:to_date()).name:ne("z3"), false))
local v3 = s.V3:with_namespace(s)
s.V4 = s.V3:filter(v3.v:ne(1004))
local v4 = s.V4:with_namespace(s)
local out = s.V4:with_namespace(O)
out.identifier = v4.id.key[1]
out.f = cn(v4.ds:to_date()).name
out.g = s.V4:case{{v4.c:eq(1), cn(v4.at:to_timezone(v4.zone):to_day()).name}, default = "o"}
return out
