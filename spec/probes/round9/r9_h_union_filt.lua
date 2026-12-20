
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
s.A = P:filter(p.ok)
s.B = P:filter(p.ok:is(false):and_(p.c:eq(1)))
s.U = s.A | s.B
local u = s.U:with_namespace(s)
s.V = s.U:filter(cn(u.ds:to_date()).name:ne("zz"))
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
out.x = cn(v.ds:to_date()).name
return out
