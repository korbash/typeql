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
local out = P:with_namespace(O)
out.id = p.id
out.x = tq.tuple(P:case{{p.c:eq(1), 1}, {p.c:eq(2), "1"}, {p.c:eq(3), tq.unit}}, P:case{{p.ok, cn(P:case{{p.ok, p.ds:to_date()}}).name}, {p.c:eq(2), 2.5}})
return out
