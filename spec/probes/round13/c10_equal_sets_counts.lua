local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w9")(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id:inverse(k):with_namespace(s) end
local function nn(k) return num.id:inverse(k):with_namespace(s) end
local N1, N2, N3 = nn(p.d), nn(p.c), nn(p.v)
local out = tq.Unit:with_namespace(O)
out.c1 = P:filter(p.ok:and_(p.c:eq(1))):count()
out.c2 = P:filter(p.c:eq(1)):filter(p.ok):count()
out.c3 = P:filter(p.c:eq(1):and_(p.ok):and_(p.ok)):count()
out.c4 = P:filter(p.ok:or_(p.c:eq(1))):count()
return out
