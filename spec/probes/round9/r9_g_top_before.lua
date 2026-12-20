
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
s.V = P:filter(p.ok)
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
out.t = v.c:top{by = v.v, limit = 1, other = 0}
return out
