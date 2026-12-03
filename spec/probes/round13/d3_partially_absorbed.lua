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
local out = P:with_namespace(O)
out.id = p.id
local x = P:case{{p.c:eq(1), cn(p.ds:to_date()).name}, {p.ok, cn(p.ds:to_date()).name}}
out.x = x
out.y = P:case{{x:is_not():and_(p.ok), nn(p.ns:to_number()).name}}
return out
