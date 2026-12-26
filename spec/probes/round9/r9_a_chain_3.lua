
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
local out = P:with_namespace(O)
out.identifier = p.id.key[1]
out.a = cn(P:case{{p.ok, p.ds:to_date()}}).name
out.b = nn(cn(P:case{{p.ok, p.ds:to_date()}}).n:to_number()).name
out.x = cn(P:case{{nn(cn(P:case{{p.ok, p.ds:to_date()}}).n:to_number()).name:eq("one"), nn(cn(P:case{{p.ok, p.ds:to_date()}}).n:to_number()).ds:to_date()}}).name
return out
