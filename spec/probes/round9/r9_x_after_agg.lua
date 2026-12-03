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
local I = p.c:image{"c"}
I.m = p.ds:max{by = p.c}
I.d = cn(I:case{{I.c:ne(3), I.m:to_date()}}).name
I.e = I:case{{I.c:eq(1), cn(I.m:to_date()).n}}
return I
