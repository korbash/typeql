local n = tq.namespace("n")
local w = tq.namespace("w")
local o = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)

n.User = tq.dimension()
local U = n.User:with_namespace(n)
U:declare("id", tq.Integer, {inverse = true})
local k = U.id:literal(1, tq.Integer)
U.calc = U.id + k
local u = n.User:materialized_as{database = "fixture", table = "R3_GD"}
u.ID = U.id
u.R01 = k
w.users = u
U:require_storage{from = {w.users}}

n.Probe = tq.dimension()
local P = n.Probe:with_namespace(n)
P:declare("id", tq.Integer, {inverse = true})
local p = n.Probe:materialized_as{database = "fixture", table = "R3_G"}
p.ID = P.id
w.probes = p
P:require_storage{from = {w.probes}}

local out = n.Probe:with_namespace(o)
out.id = P.id
out.a = U.id:inverse(P.id - 1).calc
out.b = U.id:inverse(P.id + 1).calc
return out
