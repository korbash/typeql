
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
out.c0 = cn(P:case{{p.ok:and_(p.v:ne(100)), p.ds:to_date()}}).name
out.c1 = cn(P:case{{p.ok:and_(p.v:ne(101)), p.ds:to_date()}}).name
out.c2 = cn(P:case{{p.ok:and_(p.v:ne(102)), p.ds:to_date()}}).name
out.c3 = cn(P:case{{p.ok:and_(p.v:ne(103)), p.ds:to_date()}}).name
out.c4 = cn(P:case{{p.ok:and_(p.v:ne(104)), p.ds:to_date()}}).name
return out
