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
local ref = P:case{{p.ok, cal.id:inverse(p.ds:to_date())}, {p.c:eq(1), num.id:inverse(p.ns:to_number())}}
local out = P:with_namespace(O)
out.id = p.id
out.x = P:case{{ref:is(Cal), ref:with_namespace(s).name}, {ref:is(Num), ref:with_namespace(s).name:upper()}}
return out
