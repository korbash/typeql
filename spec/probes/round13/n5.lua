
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
local G = num.id.key[1]:inverse(A.n:to_number()):with_namespace(s)
D.x = P:case{{seed, P:case{{b:is_not(), G.name}}}}
D.y = P:case{{seed, P:case{{G.name:is_not(), B.n}}}}
return D
