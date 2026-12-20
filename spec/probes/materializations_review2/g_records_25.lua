local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.S1 = tq.dimension{key = tq.Integer}
local S1 = n.S1:with_namespace(n)

S1:declare("v", tq.Integer)
local tA1 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA1.ID = S1.id.key[1]
tA1.C1 = S1.v
w.A01 = tA1
local tB1 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB1.ID = S1.id.key[1]
tB1.C1 = S1.v
w.B01 = tB1
S1:require_storage{from = {w.A01, w.B01}}
n.S2 = tq.dimension{key = tq.Integer}
local S2 = n.S2:with_namespace(n)

S2:declare("v", tq.Integer)
local tA2 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA2.ID = S2.id.key[1]
tA2.C2 = S2.v
w.A02 = tA2
local tB2 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB2.ID = S2.id.key[1]
tB2.C2 = S2.v
w.B02 = tB2
S2:require_storage{from = {w.A02, w.B02}}
n.S3 = tq.dimension{key = tq.Integer}
local S3 = n.S3:with_namespace(n)

S3:declare("v", tq.Integer)
local tA3 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA3.ID = S3.id.key[1]
tA3.C3 = S3.v
w.A03 = tA3
local tB3 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB3.ID = S3.id.key[1]
tB3.C3 = S3.v
w.B03 = tB3
S3:require_storage{from = {w.A03, w.B03}}
n.S4 = tq.dimension{key = tq.Integer}
local S4 = n.S4:with_namespace(n)

S4:declare("v", tq.Integer)
local tA4 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA4.ID = S4.id.key[1]
tA4.C4 = S4.v
w.A04 = tA4
local tB4 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB4.ID = S4.id.key[1]
tB4.C4 = S4.v
w.B04 = tB4
S4:require_storage{from = {w.A04, w.B04}}
n.S5 = tq.dimension{key = tq.Integer}
local S5 = n.S5:with_namespace(n)

S5:declare("v", tq.Integer)
local tA5 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA5.ID = S5.id.key[1]
tA5.C5 = S5.v
w.A05 = tA5
local tB5 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB5.ID = S5.id.key[1]
tB5.C5 = S5.v
w.B05 = tB5
S5:require_storage{from = {w.A05, w.B05}}
n.S6 = tq.dimension{key = tq.Integer}
local S6 = n.S6:with_namespace(n)

S6:declare("v", tq.Integer)
local tA6 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA6.ID = S6.id.key[1]
tA6.C6 = S6.v
w.A06 = tA6
local tB6 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB6.ID = S6.id.key[1]
tB6.C6 = S6.v
w.B06 = tB6
S6:require_storage{from = {w.A06, w.B06}}
n.S7 = tq.dimension{key = tq.Integer}
local S7 = n.S7:with_namespace(n)

S7:declare("v", tq.Integer)
local tA7 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA7.ID = S7.id.key[1]
tA7.C7 = S7.v
w.A07 = tA7
local tB7 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB7.ID = S7.id.key[1]
tB7.C7 = S7.v
w.B07 = tB7
S7:require_storage{from = {w.A07, w.B07}}
n.S8 = tq.dimension{key = tq.Integer}
local S8 = n.S8:with_namespace(n)

S8:declare("v", tq.Integer)
local tA8 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA8.ID = S8.id.key[1]
tA8.C8 = S8.v
w.A08 = tA8
local tB8 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB8.ID = S8.id.key[1]
tB8.C8 = S8.v
w.B08 = tB8
S8:require_storage{from = {w.A08, w.B08}}
n.S9 = tq.dimension{key = tq.Integer}
local S9 = n.S9:with_namespace(n)

S9:declare("v", tq.Integer)
local tA9 = n.S9:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA9.ID = S9.id.key[1]
tA9.C9 = S9.v
w.A09 = tA9
local tB9 = n.S9:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB9.ID = S9.id.key[1]
tB9.C9 = S9.v
w.B09 = tB9
S9:require_storage{from = {w.A09, w.B09}}
n.S10 = tq.dimension{key = tq.Integer}
local S10 = n.S10:with_namespace(n)

S10:declare("v", tq.Integer)
local tA10 = n.S10:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA10.ID = S10.id.key[1]
tA10.C10 = S10.v
w.A10 = tA10
local tB10 = n.S10:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB10.ID = S10.id.key[1]
tB10.C10 = S10.v
w.B10 = tB10
S10:require_storage{from = {w.A10, w.B10}}
n.S11 = tq.dimension{key = tq.Integer}
local S11 = n.S11:with_namespace(n)

S11:declare("v", tq.Integer)
local tA11 = n.S11:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA11.ID = S11.id.key[1]
tA11.C11 = S11.v
w.A11 = tA11
local tB11 = n.S11:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB11.ID = S11.id.key[1]
tB11.C11 = S11.v
w.B11 = tB11
S11:require_storage{from = {w.A11, w.B11}}
n.S12 = tq.dimension{key = tq.Integer}
local S12 = n.S12:with_namespace(n)

S12:declare("v", tq.Integer)
local tA12 = n.S12:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA12.ID = S12.id.key[1]
tA12.C12 = S12.v
w.A12 = tA12
local tB12 = n.S12:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB12.ID = S12.id.key[1]
tB12.C12 = S12.v
w.B12 = tB12
S12:require_storage{from = {w.A12, w.B12}}
n.S13 = tq.dimension{key = tq.Integer}
local S13 = n.S13:with_namespace(n)

S13:declare("v", tq.Integer)
local tA13 = n.S13:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA13.ID = S13.id.key[1]
tA13.C13 = S13.v
w.A13 = tA13
local tB13 = n.S13:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB13.ID = S13.id.key[1]
tB13.C13 = S13.v
w.B13 = tB13
S13:require_storage{from = {w.A13, w.B13}}
n.S14 = tq.dimension{key = tq.Integer}
local S14 = n.S14:with_namespace(n)

S14:declare("v", tq.Integer)
local tA14 = n.S14:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA14.ID = S14.id.key[1]
tA14.C14 = S14.v
w.A14 = tA14
local tB14 = n.S14:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB14.ID = S14.id.key[1]
tB14.C14 = S14.v
w.B14 = tB14
S14:require_storage{from = {w.A14, w.B14}}
n.S15 = tq.dimension{key = tq.Integer}
local S15 = n.S15:with_namespace(n)

S15:declare("v", tq.Integer)
local tA15 = n.S15:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA15.ID = S15.id.key[1]
tA15.C15 = S15.v
w.A15 = tA15
local tB15 = n.S15:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB15.ID = S15.id.key[1]
tB15.C15 = S15.v
w.B15 = tB15
S15:require_storage{from = {w.A15, w.B15}}
n.S16 = tq.dimension{key = tq.Integer}
local S16 = n.S16:with_namespace(n)

S16:declare("v", tq.Integer)
local tA16 = n.S16:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA16.ID = S16.id.key[1]
tA16.C16 = S16.v
w.A16 = tA16
local tB16 = n.S16:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB16.ID = S16.id.key[1]
tB16.C16 = S16.v
w.B16 = tB16
S16:require_storage{from = {w.A16, w.B16}}
n.S17 = tq.dimension{key = tq.Integer}
local S17 = n.S17:with_namespace(n)

S17:declare("v", tq.Integer)
local tA17 = n.S17:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA17.ID = S17.id.key[1]
tA17.C17 = S17.v
w.A17 = tA17
local tB17 = n.S17:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB17.ID = S17.id.key[1]
tB17.C17 = S17.v
w.B17 = tB17
S17:require_storage{from = {w.A17, w.B17}}
n.S18 = tq.dimension{key = tq.Integer}
local S18 = n.S18:with_namespace(n)

S18:declare("v", tq.Integer)
local tA18 = n.S18:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA18.ID = S18.id.key[1]
tA18.C18 = S18.v
w.A18 = tA18
local tB18 = n.S18:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB18.ID = S18.id.key[1]
tB18.C18 = S18.v
w.B18 = tB18
S18:require_storage{from = {w.A18, w.B18}}
n.S19 = tq.dimension{key = tq.Integer}
local S19 = n.S19:with_namespace(n)

S19:declare("v", tq.Integer)
local tA19 = n.S19:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA19.ID = S19.id.key[1]
tA19.C19 = S19.v
w.A19 = tA19
local tB19 = n.S19:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB19.ID = S19.id.key[1]
tB19.C19 = S19.v
w.B19 = tB19
S19:require_storage{from = {w.A19, w.B19}}
n.S20 = tq.dimension{key = tq.Integer}
local S20 = n.S20:with_namespace(n)

S20:declare("v", tq.Integer)
local tA20 = n.S20:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA20.ID = S20.id.key[1]
tA20.C20 = S20.v
w.A20 = tA20
local tB20 = n.S20:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB20.ID = S20.id.key[1]
tB20.C20 = S20.v
w.B20 = tB20
S20:require_storage{from = {w.A20, w.B20}}
n.S21 = tq.dimension{key = tq.Integer}
local S21 = n.S21:with_namespace(n)

S21:declare("v", tq.Integer)
local tA21 = n.S21:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA21.ID = S21.id.key[1]
tA21.C21 = S21.v
w.A21 = tA21
local tB21 = n.S21:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB21.ID = S21.id.key[1]
tB21.C21 = S21.v
w.B21 = tB21
S21:require_storage{from = {w.A21, w.B21}}
n.S22 = tq.dimension{key = tq.Integer}
local S22 = n.S22:with_namespace(n)

S22:declare("v", tq.Integer)
local tA22 = n.S22:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA22.ID = S22.id.key[1]
tA22.C22 = S22.v
w.A22 = tA22
local tB22 = n.S22:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB22.ID = S22.id.key[1]
tB22.C22 = S22.v
w.B22 = tB22
S22:require_storage{from = {w.A22, w.B22}}
n.S23 = tq.dimension{key = tq.Integer}
local S23 = n.S23:with_namespace(n)

S23:declare("v", tq.Integer)
local tA23 = n.S23:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA23.ID = S23.id.key[1]
tA23.C23 = S23.v
w.A23 = tA23
local tB23 = n.S23:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB23.ID = S23.id.key[1]
tB23.C23 = S23.v
w.B23 = tB23
S23:require_storage{from = {w.A23, w.B23}}
n.S24 = tq.dimension{key = tq.Integer}
local S24 = n.S24:with_namespace(n)

S24:declare("v", tq.Integer)
local tA24 = n.S24:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA24.ID = S24.id.key[1]
tA24.C24 = S24.v
w.A24 = tA24
local tB24 = n.S24:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB24.ID = S24.id.key[1]
tB24.C24 = S24.v
w.B24 = tB24
S24:require_storage{from = {w.A24, w.B24}}
n.S25 = tq.dimension{key = tq.Integer}
local S25 = n.S25:with_namespace(n)

S25:declare("v", tq.Integer)
local tA25 = n.S25:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA25.ID = S25.id.key[1]
tA25.C25 = S25.v
w.A25 = tA25
local tB25 = n.S25:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB25.ID = S25.id.key[1]
tB25.C25 = S25.v
w.B25 = tB25
S25:require_storage{from = {w.A25, w.B25}}
n.D = tq.dimension{key = tq.Integer}
local D = n.D:with_namespace(n)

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
D:declare("r11", n.S11)
D:declare("r12", n.S12)
D:declare("r13", n.S13)
D:declare("r14", n.S14)
D:declare("r15", n.S15)
D:declare("r16", n.S16)
D:declare("r17", n.S17)
D:declare("r18", n.S18)
D:declare("r19", n.S19)
D:declare("r20", n.S20)
D:declare("r21", n.S21)
D:declare("r22", n.S22)
D:declare("r23", n.S23)
D:declare("r24", n.S24)
D:declare("r25", n.S25)
local d = n.D:materialized_as{database = "fixture", table = "RV2_WIDE"}
d.ID = D.id.key[1]
d.K1 = D.r1.id.key[1]
d.K2 = D.r2.id.key[1]
d.K3 = D.r3.id.key[1]
d.K4 = D.r4.id.key[1]
d.K5 = D.r5.id.key[1]
d.K6 = D.r6.id.key[1]
d.K7 = D.r7.id.key[1]
d.K8 = D.r8.id.key[1]
d.K9 = D.r9.id.key[1]
d.K10 = D.r10.id.key[1]
d.K11 = D.r11.id.key[1]
d.K12 = D.r12.id.key[1]
d.K13 = D.r13.id.key[1]
d.K14 = D.r14.id.key[1]
d.K15 = D.r15.id.key[1]
d.K16 = D.r16.id.key[1]
d.K17 = D.r17.id.key[1]
d.K18 = D.r18.id.key[1]
d.K19 = D.r19.id.key[1]
d.K20 = D.r20.id.key[1]
d.K21 = D.r21.id.key[1]
d.K22 = D.r22.id.key[1]
d.K23 = D.r23.id.key[1]
d.K24 = D.r24.id.key[1]
d.K25 = D.r25.id.key[1]
w.D = d
D:require_storage{from = {w.D}}
local o = n.D:with_namespace(O)
o.identifier = D.id.key[1]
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
o.v11 = D.r11.v
o.v12 = D.r12.v
o.v13 = D.r13.v
o.v14 = D.r14.v
o.v15 = D.r15.v
o.v16 = D.r16.v
o.v17 = D.r17.v
o.v18 = D.r18.v
o.v19 = D.r19.v
o.v20 = D.r20.v
o.v21 = D.r21.v
o.v22 = D.r22.v
o.v23 = D.r23.v
o.v24 = D.r24.v
o.v25 = D.r25.v
return o
