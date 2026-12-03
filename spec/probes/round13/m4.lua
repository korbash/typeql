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
local G = num.id:inverse(A.n:to_number()):with_namespace(s)
D.x1 = P:case{{seed, a}}
D.x2 = P:case{{P:case{{seed, a:is()}}, b}}
D.x3 = P:case{{P:case{{seed, b:is()}, {p.id:eq(3), true}}, G.name}}
return D
