local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.S1 = tq.dimension()
local S1 = n.S1:with_namespace(n)
S1:declare("id", tq.Integer, {inverse = true})
S1:declare("v", tq.Integer)
local tA1 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA1.ID = S1.id
tA1.C1 = S1.v
w.A01 = tA1
local tB1 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB1.ID = S1.id
tB1.C1 = S1.v
w.B01 = tB1
S1:require_storage{from = {w.A01, w.B01}}
n.S2 = tq.dimension()
local S2 = n.S2:with_namespace(n)
S2:declare("id", tq.Integer, {inverse = true})
S2:declare("v", tq.Integer)
local tA2 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA2.ID = S2.id
tA2.C2 = S2.v
w.A02 = tA2
local tB2 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB2.ID = S2.id
tB2.C2 = S2.v
w.B02 = tB2
S2:require_storage{from = {w.A02, w.B02}}
n.S3 = tq.dimension()
local S3 = n.S3:with_namespace(n)
S3:declare("id", tq.Integer, {inverse = true})
S3:declare("v", tq.Integer)
local tA3 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA3.ID = S3.id
tA3.C3 = S3.v
w.A03 = tA3
local tB3 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB3.ID = S3.id
tB3.C3 = S3.v
w.B03 = tB3
S3:require_storage{from = {w.A03, w.B03}}
n.S4 = tq.dimension()
local S4 = n.S4:with_namespace(n)
S4:declare("id", tq.Integer, {inverse = true})
S4:declare("v", tq.Integer)
local tA4 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA4.ID = S4.id
tA4.C4 = S4.v
w.A04 = tA4
local tB4 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB4.ID = S4.id
tB4.C4 = S4.v
w.B04 = tB4
S4:require_storage{from = {w.A04, w.B04}}
n.S5 = tq.dimension()
local S5 = n.S5:with_namespace(n)
S5:declare("id", tq.Integer, {inverse = true})
S5:declare("v", tq.Integer)
local tA5 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA5.ID = S5.id
tA5.C5 = S5.v
w.A05 = tA5
local tB5 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB5.ID = S5.id
tB5.C5 = S5.v
w.B05 = tB5
S5:require_storage{from = {w.A05, w.B05}}
n.S6 = tq.dimension()
local S6 = n.S6:with_namespace(n)
S6:declare("id", tq.Integer, {inverse = true})
S6:declare("v", tq.Integer)
local tA6 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA6.ID = S6.id
tA6.C6 = S6.v
w.A06 = tA6
local tB6 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB6.ID = S6.id
tB6.C6 = S6.v
w.B06 = tB6
S6:require_storage{from = {w.A06, w.B06}}
n.S7 = tq.dimension()
local S7 = n.S7:with_namespace(n)
S7:declare("id", tq.Integer, {inverse = true})
S7:declare("v", tq.Integer)
local tA7 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA7.ID = S7.id
tA7.C7 = S7.v
w.A07 = tA7
local tB7 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB7.ID = S7.id
tB7.C7 = S7.v
w.B07 = tB7
S7:require_storage{from = {w.A07, w.B07}}
n.S8 = tq.dimension()
local S8 = n.S8:with_namespace(n)
S8:declare("id", tq.Integer, {inverse = true})
S8:declare("v", tq.Integer)
local tA8 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA8.ID = S8.id
tA8.C8 = S8.v
w.A08 = tA8
local tB8 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB8.ID = S8.id
tB8.C8 = S8.v
w.B08 = tB8
S8:require_storage{from = {w.A08, w.B08}}
n.S9 = tq.dimension()
local S9 = n.S9:with_namespace(n)
S9:declare("id", tq.Integer, {inverse = true})
S9:declare("v", tq.Integer)
local tA9 = n.S9:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA9.ID = S9.id
tA9.C9 = S9.v
w.A09 = tA9
local tB9 = n.S9:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB9.ID = S9.id
tB9.C9 = S9.v
w.B09 = tB9
S9:require_storage{from = {w.A09, w.B09}}
n.S10 = tq.dimension()
local S10 = n.S10:with_namespace(n)
S10:declare("id", tq.Integer, {inverse = true})
S10:declare("v", tq.Integer)
local tA10 = n.S10:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA10.ID = S10.id
tA10.C10 = S10.v
w.A10 = tA10
local tB10 = n.S10:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB10.ID = S10.id
tB10.C10 = S10.v
w.B10 = tB10
S10:require_storage{from = {w.A10, w.B10}}
n.D = tq.dimension()
local D = n.D:with_namespace(n)
D:declare("id", tq.Integer, {inverse = true})
D:declare("r1", n.S1)
D:declare("r2", n.S2)
D:declare("r3", n.S3)
D:declare("r4", n.S4)
D:declare("r5", n.S5)
D:declare("r6", n.S6)
D:declare("r7", n.S7)
D:declare("r8", n.S8)
D:declare("r9", n.S9)
D:declare("r10", n.S10)
local d = n.D:materialized_as{database = "fixture", table = "RV2_WIDE"}
d.ID = D.id
d.K1 = D.r1.id
d.K2 = D.r2.id
d.K3 = D.r3.id
d.K4 = D.r4.id
d.K5 = D.r5.id
d.K6 = D.r6.id
d.K7 = D.r7.id
d.K8 = D.r8.id
d.K9 = D.r9.id
d.K10 = D.r10.id
w.D = d
D:require_storage{from = {w.D}}
local o = n.D:with_namespace(O)
o.id = D.id
o.v1 = D.r1.v
o.v2 = D.r2.v
o.v3 = D.r3.v
o.v4 = D.r4.v
o.v5 = D.r5.v
o.v6 = D.r6.v
o.v7 = D.r7.v
o.v8 = D.r8.v
o.v9 = D.r9.v
o.v10 = D.r10.v
return o
