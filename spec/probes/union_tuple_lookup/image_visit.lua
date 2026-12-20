local ns = tq.use("union_tuple_visit")
ns.A = tq.dimension{key = tq.Integer}
local a = ns.A:with_namespace(ns)
a.key = a.id.key[1]
local ac = tq.catalog{schema = ns.A, rows = {{KEY = 1}, {KEY = 2}}}
ac.KEY = a.id.key[1]
ns.As = ac
ns.A:require_storage{from = {ns.As}}
ns.A._value = a.key + 100

ns.Visit = tq.dimension{key = tq.Integer}
local v = ns.Visit:with_namespace(ns)
v.seq = v.id.key[1]
v:declare("user", ns.A)
local vc = tq.catalog{schema = ns.Visit, rows = {{SEQ = 1, U = 1}, {SEQ = 2, U = 1}, {SEQ = 3, U = 2}}}
vc.SEQ = v.id.key[1]
vc.U = v.user:with_namespace(ns).id.key[1]
ns.Visits = vc
ns.Visit:require_storage{from = {ns.Visits}}

local key = v.seq:lt(3):choose(tq.tuple(v.user, v.seq), tq.unit)
local img = key:image{"k"}
img.n = ns.Visit:count{by = key}
return img
