
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
P.rk = p.id.key[1]:row_number{order_by = p.v * 10 + p.id.key[1]}
s.V = P:filter(p.ok)
local v = s.V:with_namespace(s)
s.W = s.V:filter(v.rk:gt(3))
local w = s.W:with_namespace(s)
local out = s.W:with_namespace(O)
out.identifier = w.id.key[1]
out.n = cn(w.ds:to_date()).name
return out
