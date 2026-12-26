
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
local N1, N2, N3 = nn(p.d), nn(p.c), nn(p.v)
local out = P:with_namespace(O)
out.identifier = p.id.key[1]
local k1 = nn(p.d)
local x = P:case{{k1.name:ne("two"), cn(k1.ds:to_date()).name}}
out.x = x
out.y = P:case{{x:is_not(), cn(p.ds:to_date()).name}}
return out
