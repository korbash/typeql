local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.S = tq.dimension{key = tq.Integer}
local S = n.S:with_namespace(n)

S:declare("p1", tq.Integer)
S:declare("p2", tq.Integer)
S:declare("p3", tq.Integer)
S:declare("p4", tq.Integer)
S:declare("p5", tq.Integer)
local t0 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t0.ID = S.id.key[1]
w.A01 = t0
local t1 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1.ID = S.id.key[1]
w.A02 = t1
local t2 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2.ID = S.id.key[1]
w.A03 = t2
local t3 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3.ID = S.id.key[1]
w.A04 = t3
local t4 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4.ID = S.id.key[1]
w.A05 = t4
local t5 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5.ID = S.id.key[1]
w.A06 = t5
local t6 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6.ID = S.id.key[1]
w.A07 = t6
local t7 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7.ID = S.id.key[1]
w.A08 = t7
local t8 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8.ID = S.id.key[1]
w.A09 = t8
local t9 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t9.ID = S.id.key[1]
w.A10 = t9
local t10 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t10.ID = S.id.key[1]
w.A11 = t10
local t11 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t11.ID = S.id.key[1]
t11.C1 = S.p1
w.Z1 = t11
local t12 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t12.ID = S.id.key[1]
t12.C2 = S.p2
w.Z2 = t12
local t13 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t13.ID = S.id.key[1]
t13.C3 = S.p3
w.Z3 = t13
local t14 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t14.ID = S.id.key[1]
t14.C4 = S.p4
w.Z4 = t14
local t15 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t15.ID = S.id.key[1]
t15.C5 = S.p5
w.Z5 = t15
S:require_storage{from = {w.A01, w.A02, w.A03, w.A04, w.A05, w.A06, w.A07, w.A08, w.A09, w.A10, w.A11, w.Z1, w.Z2, w.Z3, w.Z4, w.Z5}}
-- The least cover is {Z1..Z5}: 5 reads, 4 joins; the A tables store only id.
local o = n.S:with_namespace(O)
o.identifier = S.id.key[1]
o.p1 = S.p1
o.p2 = S.p2
o.p3 = S.p3
o.p4 = S.p4
o.p5 = S.p5
return o
