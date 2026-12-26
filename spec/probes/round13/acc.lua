
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, cal = W.P, W.p, W.cal
local O = tq.file_namespace("output")
local D = P:with_namespace(O)
local a = cal.id.key[1]:inverse(p.ds:to_date()):with_namespace(s).name
local b = cal.id.key[1]:inverse(p.ds:upper():to_date()):with_namespace(s).name
local seed = p.c:eq(1)
local tail = p.ds:to_date():gt(tq.value(tq.Day, "2025-01-01"))
local qa = P:case{{seed, b:is():or_(b:is_not())}, {p.c:eq(-1),tail}}
local qb = P:case{{seed, a:is():or_(a:is_not())}, {p.c:eq(-1),tail}}
D.identifier = p.id.key[1]
D.a0 = P:case{{seed, a}}
D.a1 = P:case{{qa, a}}
D.b0 = P:case{{seed, b}}
D.b1 = P:case{{qb, b}}
return D
