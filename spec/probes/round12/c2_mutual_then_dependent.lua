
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
local a = P:case{{N2.name:eq("one"), N1.name}}
local b = P:case{{N1.name:eq("one"), N2.name}}
out.a = a
out.b = b
out.c = P:case{{a:eq("one"), N3.name}, default = b}
return out
