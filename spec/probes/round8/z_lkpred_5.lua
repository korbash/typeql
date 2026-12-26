
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
s.V0 = G:filter(g.ok)
local v0 = s.V0:with_namespace(s)
s.V1 = s.V0:filter(cal.id.key[1]:inverse(v0.ds:to_date()):with_namespace(s).name:ne("zz1"))
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(cal.id.key[1]:inverse(v1.ds:to_date()):with_namespace(s).name:ne("zz2"))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(cal.id.key[1]:inverse(v2.ds:to_date()):with_namespace(s).name:ne("zz3"))
local v3 = s.V3:with_namespace(s)
s.V4 = s.V3:filter(cal.id.key[1]:inverse(v3.ds:to_date()):with_namespace(s).name:ne("zz4"))
local v4 = s.V4:with_namespace(s)
s.V = s.V4:filter(cal.id.key[1]:inverse(v4.ds:to_date()):with_namespace(s).name:ne("zz5"))
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
out.f = v.ds:to_date()
return out
