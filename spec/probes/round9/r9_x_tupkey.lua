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
s.V = P:filter(p.c:is_not())
local v = s.V:with_namespace(s)
local key = tq.tuple(cn(s.V:case{{v.ok, v.ds:to_date()}}).name, v.c)
local I = key:image{"n", "cc"}
I.k = s.V:count{by = key}
I.mx = cn(s.V:case{{v.ok:is(false):and_(v.c:eq(1)), v.ds:to_date()}}):with_namespace(s).name:max{by = key}
return I
