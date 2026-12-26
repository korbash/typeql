
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
s.V0 = P:filter(P:case{{p.ok, cn(p.ds:to_date()).name}}:is_not())
local v0 = s.V0:with_namespace(s)
local out = s.V0:with_namespace(O)
out.identifier = v0.id.key[1]
out.f = s.V0:case{{v0.ok, cn(v0.ds:to_date()).name}}
out.g = cn(v0.ds:to_date()).n
return out
