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
local rk = p.id:row_number{order_by = p.v * 10 + p.id}
s.V = P:filter(p.ok)
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = v.id
out.r = P:case{{p.ok, rk}}
return out
