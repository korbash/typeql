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
local l = v.ds:lag{order_by = v.id}
local out = s.V:with_namespace(O)
out.id = v.id
out.l = cn(s.V:case{{v.ok:and_(v.id:ne(5)), l:to_date()}}).name
out.m = s.V:case{{v.c:eq(1):and_(v.id:ne(8)), cn(l:to_date()).name}}
return out
