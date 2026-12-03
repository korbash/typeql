local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w9")(s, dwh)
local P, p, cal, num = W.P, W.p, W.cal, W.num
local O = tq.file_namespace("output")
local D = P:with_namespace(O)
local A = cal.id:inverse(p.ds:to_date()):with_namespace(s)
local B = cal.id:inverse(p.ds:upper():to_date()):with_namespace(s)
local a, b = A.name, B.name
local seed = p.c:eq(1)
D.id = p.id
local qa = P:case{{seed, b:is():or_(p.c:eq(1))}}
local qb = P:case{{seed, a:is():or_(p.c:eq(1))}}
D.x = P:case{{qa, a}}
D.y = P:case{{qb, b}}
return D
