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
s.V = P:filter(cn(P:case{{p.ok, p.ds:to_date()}}).name:is_not())
local v = s.V:with_namespace(s)
local I = v.c:image{"c"}
I.n = s.V:count{by = v.c}
I.nm = cn(v.ds:to_date()).name:max{by = v.c}
return I
