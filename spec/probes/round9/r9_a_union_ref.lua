
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
local ref = P:case{{p.ok, cal.id.key[1]:inverse(p.ds:to_date())}, {p.c:eq(1), num.id.key[1]:inverse(p.ns:to_number())}}
local out = P:with_namespace(O)
out.identifier = p.id.key[1]
out.x = P:case{{ref:is(Cal), ref:with_namespace(s).name}, {ref:is(Num), ref:with_namespace(s).name:upper()}}
return out
