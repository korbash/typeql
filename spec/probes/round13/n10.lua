
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, cal, num = W.P, W.p, W.cal, W.num
local O = tq.file_namespace("output")
local D = P:with_namespace(O)
local A = cal.id.key[1]:inverse(p.ds:to_date()):with_namespace(s)
local B = cal.id.key[1]:inverse(p.ds:upper():to_date()):with_namespace(s)
local a, b = A.name, B.name
local seed = p.c:eq(1)
D.identifier = p.id.key[1]
local C = cal.id.key[1]:inverse(p.ds:lower():to_date()):with_namespace(s)
local c = C.name
D.x = P:case{{P:case{{seed, c:is_not():or_(b:is_not())}}, a}}
D.y = P:case{{P:case{{seed, a:is_not():or_(c:is_not())}}, b}}
D.z = P:case{{P:case{{seed, b:is_not():or_(a:is_not())}}, c}}
return D
