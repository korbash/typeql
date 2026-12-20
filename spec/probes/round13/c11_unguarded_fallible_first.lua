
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
s.D = P:filter(cn(p.ds:to_date()).name:is_not()):filter(p.ok)
local d = s.D:with_namespace(s)
local out = s.D:with_namespace(O)
out.identifier = d.id.key[1]
return out
-- Semantics §3.2 defines filter narrowing. Architecture §3.10 allows the
-- total local condition to run at the scan.
