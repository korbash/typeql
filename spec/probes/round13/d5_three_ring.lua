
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
local x = P:case{{N2.name:is_not(), N1.name}}
local y = P:case{{N3.name:is_not(), N2.name}}
local z = P:case{{N1.name:is_not(), N3.name}}
out.x = x
out.y = y
out.z = z
out.w = P:case{{x:is_not():and_(y:is_not()):and_(z:is_not()), cn(p.ds:to_date()).name}}
return out
