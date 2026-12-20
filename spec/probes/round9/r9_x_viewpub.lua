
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
s.V.nm = cn(v.ds:to_date()).name
local out = P:with_namespace(O)
out.identifier = p.id.key[1]
out.a = p.nm
out.b = cn(P:case{{p.c:eq(1):and_(p.ok:is(false)), p.ds:to_date()}}).name
out.c = P:case{{p.nm:is_not(), cn(p.ds:to_date()).n}}
return out
