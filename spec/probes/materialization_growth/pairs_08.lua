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
S:declare("p6", tq.Integer)
S:declare("p7", tq.Integer)
S:declare("p8", tq.Integer)
local t1 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1.ID = S.id.key[1]
t1.C1 = S.p1
t1.C2 = S.p2
w.T01 = t1
local t2 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2.ID = S.id.key[1]
t2.C2 = S.p2
t2.C3 = S.p3
w.T02 = t2
local t3 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3.ID = S.id.key[1]
t3.C3 = S.p3
t3.C4 = S.p4
w.T03 = t3
local t4 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4.ID = S.id.key[1]
t4.C4 = S.p4
t4.C5 = S.p5
w.T04 = t4
local t5 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5.ID = S.id.key[1]
t5.C5 = S.p5
t5.C6 = S.p6
w.T05 = t5
local t6 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6.ID = S.id.key[1]
t6.C6 = S.p6
t6.C7 = S.p7
w.T06 = t6
local t7 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7.ID = S.id.key[1]
t7.C7 = S.p7
t7.C8 = S.p8
w.T07 = t7
local t8 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8.ID = S.id.key[1]
t8.C8 = S.p8
t8.C1 = S.p1
w.T08 = t8
-- Table i stores p_i and p_(i+1): every property has two recipes and no table
-- is mandatory; the least cover is every other table (4 reads).
S:require_storage{from = {w.T01, w.T02, w.T03, w.T04, w.T05, w.T06, w.T07, w.T08}}
local o = n.S:with_namespace(O)
o.identifier = S.id.key[1]
o.p1 = S.p1
o.p2 = S.p2
o.p3 = S.p3
o.p4 = S.p4
o.p5 = S.p5
o.p6 = S.p6
o.p7 = S.p7
o.p8 = S.p8
return o
