
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local Cal, cal = W.Cal, W.cal
s.V = G:filter(g.ok)
local v = s.V:with_namespace(s)
local nm = cal.id.key[1]:inverse(v.at:to_timezone(v.zone):to_day()):with_namespace(s).name
local I = nm:image{"nm"}
I.n = s.V:count{by = nm}
return I
