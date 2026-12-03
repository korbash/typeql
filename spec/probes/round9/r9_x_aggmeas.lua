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
local key = cn(P:case{{p.ok, p.ds:to_date()}}).name
local I = key:image{"k"}
I.mx = cn(P:case{{p.ok:and_(p.c:ne(1)), p.ds:to_date()}}).n:max{by = key}
I.mn = P:case{{p.c:eq(1), cn(p.ds:to_date()).name}}:min{by = key}
I.cnt = P:count{by = key}
return I
