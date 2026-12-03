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
P.rk = p.id:row_number{order_by = p.v * 10 + p.id}
s.V = P:filter(p.ok)
local v = s.V:with_namespace(s)
s.W = s.V:filter(v.rk:gt(3))
local w = s.W:with_namespace(s)
local out = s.W:with_namespace(O)
out.id = w.id
out.n = cn(w.ds:to_date()).name
return out
