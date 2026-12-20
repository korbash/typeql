
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
s.A = P:filter(p.c:eq(1))
s.B = P:filter(p.c:eq(2))
s.U = s.A | s.B
local u = s.U:with_namespace(s)
local out = s.U:with_namespace(O)
out.identifier = u.id.key[1]
out.x = cn(s.U:case{{u.ok, u.ds:to_date()}}).name
out.y = s.U:case{{u.ok:is_not(), u.c}}
return out
