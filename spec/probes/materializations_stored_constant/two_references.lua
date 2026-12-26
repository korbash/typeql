local n = tq.namespace("n")
local w = tq.namespace("w")
local o = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)

n.User = tq.dimension{key = tq.Integer}
local U = n.User:with_namespace(n)

local k = U.id.key[1]:literal(1, tq.Integer)
U.calc = U.id.key[1] + k
local u = n.User:materialized_as{database = "fixture", table = "R3_GD"}
u.ID = U.id.key[1]
u.R01 = k
w.users = u
U:require_storage{from = {w.users}}

n.Probe = tq.dimension{key = tq.Integer}
local P = n.Probe:with_namespace(n)

local p = n.Probe:materialized_as{database = "fixture", table = "R3_G"}
p.ID = P.id.key[1]
w.probes = p
P:require_storage{from = {w.probes}}

local out = n.Probe:with_namespace(o)
out.identifier = P.id.key[1]
out.a = U.id.key[1]:inverse(P.id.key[1] - 1).calc
out.b = U.id.key[1]:inverse(P.id.key[1] + 1).calc
return out
