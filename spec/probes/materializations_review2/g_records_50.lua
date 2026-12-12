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
n.S11 = tq.dimension()
local S11 = n.S11:with_namespace(n)
S11:declare("id", tq.Integer, {inverse = true})
S11:declare("v", tq.Integer)
local tA11 = n.S11:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA11.ID = S11.id
tA11.C11 = S11.v
w.A11 = tA11
local tB11 = n.S11:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB11.ID = S11.id
tB11.C11 = S11.v
w.B11 = tB11
S11:require_storage{from = {w.A11, w.B11}}
n.S12 = tq.dimension()
local S12 = n.S12:with_namespace(n)
S12:declare("id", tq.Integer, {inverse = true})
S12:declare("v", tq.Integer)
local tA12 = n.S12:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA12.ID = S12.id
tA12.C12 = S12.v
w.A12 = tA12
local tB12 = n.S12:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB12.ID = S12.id
tB12.C12 = S12.v
w.B12 = tB12
S12:require_storage{from = {w.A12, w.B12}}
n.S13 = tq.dimension()
local S13 = n.S13:with_namespace(n)
S13:declare("id", tq.Integer, {inverse = true})
S13:declare("v", tq.Integer)
local tA13 = n.S13:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA13.ID = S13.id
tA13.C13 = S13.v
w.A13 = tA13
local tB13 = n.S13:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB13.ID = S13.id
tB13.C13 = S13.v
w.B13 = tB13
S13:require_storage{from = {w.A13, w.B13}}
n.S14 = tq.dimension()
local S14 = n.S14:with_namespace(n)
S14:declare("id", tq.Integer, {inverse = true})
S14:declare("v", tq.Integer)
local tA14 = n.S14:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA14.ID = S14.id
tA14.C14 = S14.v
w.A14 = tA14
local tB14 = n.S14:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB14.ID = S14.id
tB14.C14 = S14.v
w.B14 = tB14
S14:require_storage{from = {w.A14, w.B14}}
n.S15 = tq.dimension()
local S15 = n.S15:with_namespace(n)
S15:declare("id", tq.Integer, {inverse = true})
S15:declare("v", tq.Integer)
local tA15 = n.S15:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA15.ID = S15.id
tA15.C15 = S15.v
w.A15 = tA15
local tB15 = n.S15:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB15.ID = S15.id
tB15.C15 = S15.v
w.B15 = tB15
S15:require_storage{from = {w.A15, w.B15}}
n.S16 = tq.dimension()
local S16 = n.S16:with_namespace(n)
S16:declare("id", tq.Integer, {inverse = true})
S16:declare("v", tq.Integer)
local tA16 = n.S16:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA16.ID = S16.id
tA16.C16 = S16.v
w.A16 = tA16
local tB16 = n.S16:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB16.ID = S16.id
tB16.C16 = S16.v
w.B16 = tB16
S16:require_storage{from = {w.A16, w.B16}}
n.S17 = tq.dimension()
local S17 = n.S17:with_namespace(n)
S17:declare("id", tq.Integer, {inverse = true})
S17:declare("v", tq.Integer)
local tA17 = n.S17:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA17.ID = S17.id
tA17.C17 = S17.v
w.A17 = tA17
local tB17 = n.S17:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB17.ID = S17.id
tB17.C17 = S17.v
w.B17 = tB17
S17:require_storage{from = {w.A17, w.B17}}
n.S18 = tq.dimension()
local S18 = n.S18:with_namespace(n)
S18:declare("id", tq.Integer, {inverse = true})
S18:declare("v", tq.Integer)
local tA18 = n.S18:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA18.ID = S18.id
tA18.C18 = S18.v
w.A18 = tA18
local tB18 = n.S18:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB18.ID = S18.id
tB18.C18 = S18.v
w.B18 = tB18
S18:require_storage{from = {w.A18, w.B18}}
n.S19 = tq.dimension()
local S19 = n.S19:with_namespace(n)
S19:declare("id", tq.Integer, {inverse = true})
S19:declare("v", tq.Integer)
local tA19 = n.S19:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA19.ID = S19.id
tA19.C19 = S19.v
w.A19 = tA19
local tB19 = n.S19:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB19.ID = S19.id
tB19.C19 = S19.v
w.B19 = tB19
S19:require_storage{from = {w.A19, w.B19}}
n.S20 = tq.dimension()
local S20 = n.S20:with_namespace(n)
S20:declare("id", tq.Integer, {inverse = true})
S20:declare("v", tq.Integer)
local tA20 = n.S20:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA20.ID = S20.id
tA20.C20 = S20.v
w.A20 = tA20
local tB20 = n.S20:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB20.ID = S20.id
tB20.C20 = S20.v
w.B20 = tB20
S20:require_storage{from = {w.A20, w.B20}}
n.S21 = tq.dimension()
local S21 = n.S21:with_namespace(n)
S21:declare("id", tq.Integer, {inverse = true})
S21:declare("v", tq.Integer)
local tA21 = n.S21:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA21.ID = S21.id
tA21.C21 = S21.v
w.A21 = tA21
local tB21 = n.S21:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB21.ID = S21.id
tB21.C21 = S21.v
w.B21 = tB21
S21:require_storage{from = {w.A21, w.B21}}
n.S22 = tq.dimension()
local S22 = n.S22:with_namespace(n)
S22:declare("id", tq.Integer, {inverse = true})
S22:declare("v", tq.Integer)
local tA22 = n.S22:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA22.ID = S22.id
tA22.C22 = S22.v
w.A22 = tA22
local tB22 = n.S22:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB22.ID = S22.id
tB22.C22 = S22.v
w.B22 = tB22
S22:require_storage{from = {w.A22, w.B22}}
n.S23 = tq.dimension()
local S23 = n.S23:with_namespace(n)
S23:declare("id", tq.Integer, {inverse = true})
S23:declare("v", tq.Integer)
local tA23 = n.S23:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA23.ID = S23.id
tA23.C23 = S23.v
w.A23 = tA23
local tB23 = n.S23:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB23.ID = S23.id
tB23.C23 = S23.v
w.B23 = tB23
S23:require_storage{from = {w.A23, w.B23}}
n.S24 = tq.dimension()
local S24 = n.S24:with_namespace(n)
S24:declare("id", tq.Integer, {inverse = true})
S24:declare("v", tq.Integer)
local tA24 = n.S24:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA24.ID = S24.id
tA24.C24 = S24.v
w.A24 = tA24
local tB24 = n.S24:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB24.ID = S24.id
tB24.C24 = S24.v
w.B24 = tB24
S24:require_storage{from = {w.A24, w.B24}}
n.S25 = tq.dimension()
local S25 = n.S25:with_namespace(n)
S25:declare("id", tq.Integer, {inverse = true})
S25:declare("v", tq.Integer)
local tA25 = n.S25:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA25.ID = S25.id
tA25.C25 = S25.v
w.A25 = tA25
local tB25 = n.S25:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB25.ID = S25.id
tB25.C25 = S25.v
w.B25 = tB25
S25:require_storage{from = {w.A25, w.B25}}
n.S26 = tq.dimension()
local S26 = n.S26:with_namespace(n)
S26:declare("id", tq.Integer, {inverse = true})
S26:declare("v", tq.Integer)
local tA26 = n.S26:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA26.ID = S26.id
tA26.C26 = S26.v
w.A26 = tA26
local tB26 = n.S26:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB26.ID = S26.id
tB26.C26 = S26.v
w.B26 = tB26
S26:require_storage{from = {w.A26, w.B26}}
n.S27 = tq.dimension()
local S27 = n.S27:with_namespace(n)
S27:declare("id", tq.Integer, {inverse = true})
S27:declare("v", tq.Integer)
local tA27 = n.S27:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA27.ID = S27.id
tA27.C27 = S27.v
w.A27 = tA27
local tB27 = n.S27:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB27.ID = S27.id
tB27.C27 = S27.v
w.B27 = tB27
S27:require_storage{from = {w.A27, w.B27}}
n.S28 = tq.dimension()
local S28 = n.S28:with_namespace(n)
S28:declare("id", tq.Integer, {inverse = true})
S28:declare("v", tq.Integer)
local tA28 = n.S28:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA28.ID = S28.id
tA28.C28 = S28.v
w.A28 = tA28
local tB28 = n.S28:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB28.ID = S28.id
tB28.C28 = S28.v
w.B28 = tB28
S28:require_storage{from = {w.A28, w.B28}}
n.S29 = tq.dimension()
local S29 = n.S29:with_namespace(n)
S29:declare("id", tq.Integer, {inverse = true})
S29:declare("v", tq.Integer)
local tA29 = n.S29:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA29.ID = S29.id
tA29.C29 = S29.v
w.A29 = tA29
local tB29 = n.S29:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB29.ID = S29.id
tB29.C29 = S29.v
w.B29 = tB29
S29:require_storage{from = {w.A29, w.B29}}
n.S30 = tq.dimension()
local S30 = n.S30:with_namespace(n)
S30:declare("id", tq.Integer, {inverse = true})
S30:declare("v", tq.Integer)
local tA30 = n.S30:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA30.ID = S30.id
tA30.C30 = S30.v
w.A30 = tA30
local tB30 = n.S30:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB30.ID = S30.id
tB30.C30 = S30.v
w.B30 = tB30
S30:require_storage{from = {w.A30, w.B30}}
n.S31 = tq.dimension()
local S31 = n.S31:with_namespace(n)
S31:declare("id", tq.Integer, {inverse = true})
S31:declare("v", tq.Integer)
local tA31 = n.S31:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA31.ID = S31.id
tA31.C31 = S31.v
w.A31 = tA31
local tB31 = n.S31:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB31.ID = S31.id
tB31.C31 = S31.v
w.B31 = tB31
S31:require_storage{from = {w.A31, w.B31}}
n.S32 = tq.dimension()
local S32 = n.S32:with_namespace(n)
S32:declare("id", tq.Integer, {inverse = true})
S32:declare("v", tq.Integer)
local tA32 = n.S32:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA32.ID = S32.id
tA32.C32 = S32.v
w.A32 = tA32
local tB32 = n.S32:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB32.ID = S32.id
tB32.C32 = S32.v
w.B32 = tB32
S32:require_storage{from = {w.A32, w.B32}}
n.S33 = tq.dimension()
local S33 = n.S33:with_namespace(n)
S33:declare("id", tq.Integer, {inverse = true})
S33:declare("v", tq.Integer)
local tA33 = n.S33:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA33.ID = S33.id
tA33.C33 = S33.v
w.A33 = tA33
local tB33 = n.S33:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB33.ID = S33.id
tB33.C33 = S33.v
w.B33 = tB33
S33:require_storage{from = {w.A33, w.B33}}
n.S34 = tq.dimension()
local S34 = n.S34:with_namespace(n)
S34:declare("id", tq.Integer, {inverse = true})
S34:declare("v", tq.Integer)
local tA34 = n.S34:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA34.ID = S34.id
tA34.C34 = S34.v
w.A34 = tA34
local tB34 = n.S34:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB34.ID = S34.id
tB34.C34 = S34.v
w.B34 = tB34
S34:require_storage{from = {w.A34, w.B34}}
n.S35 = tq.dimension()
local S35 = n.S35:with_namespace(n)
S35:declare("id", tq.Integer, {inverse = true})
S35:declare("v", tq.Integer)
local tA35 = n.S35:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA35.ID = S35.id
tA35.C35 = S35.v
w.A35 = tA35
local tB35 = n.S35:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB35.ID = S35.id
tB35.C35 = S35.v
w.B35 = tB35
S35:require_storage{from = {w.A35, w.B35}}
n.S36 = tq.dimension()
local S36 = n.S36:with_namespace(n)
S36:declare("id", tq.Integer, {inverse = true})
S36:declare("v", tq.Integer)
local tA36 = n.S36:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA36.ID = S36.id
tA36.C36 = S36.v
w.A36 = tA36
local tB36 = n.S36:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB36.ID = S36.id
tB36.C36 = S36.v
w.B36 = tB36
S36:require_storage{from = {w.A36, w.B36}}
n.S37 = tq.dimension()
local S37 = n.S37:with_namespace(n)
S37:declare("id", tq.Integer, {inverse = true})
S37:declare("v", tq.Integer)
local tA37 = n.S37:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA37.ID = S37.id
tA37.C37 = S37.v
w.A37 = tA37
local tB37 = n.S37:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB37.ID = S37.id
tB37.C37 = S37.v
w.B37 = tB37
S37:require_storage{from = {w.A37, w.B37}}
n.S38 = tq.dimension()
local S38 = n.S38:with_namespace(n)
S38:declare("id", tq.Integer, {inverse = true})
S38:declare("v", tq.Integer)
local tA38 = n.S38:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA38.ID = S38.id
tA38.C38 = S38.v
w.A38 = tA38
local tB38 = n.S38:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB38.ID = S38.id
tB38.C38 = S38.v
w.B38 = tB38
S38:require_storage{from = {w.A38, w.B38}}
n.S39 = tq.dimension()
local S39 = n.S39:with_namespace(n)
S39:declare("id", tq.Integer, {inverse = true})
S39:declare("v", tq.Integer)
local tA39 = n.S39:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA39.ID = S39.id
tA39.C39 = S39.v
w.A39 = tA39
local tB39 = n.S39:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB39.ID = S39.id
tB39.C39 = S39.v
w.B39 = tB39
S39:require_storage{from = {w.A39, w.B39}}
n.S40 = tq.dimension()
local S40 = n.S40:with_namespace(n)
S40:declare("id", tq.Integer, {inverse = true})
S40:declare("v", tq.Integer)
local tA40 = n.S40:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA40.ID = S40.id
tA40.C40 = S40.v
w.A40 = tA40
local tB40 = n.S40:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB40.ID = S40.id
tB40.C40 = S40.v
w.B40 = tB40
S40:require_storage{from = {w.A40, w.B40}}
n.S41 = tq.dimension()
local S41 = n.S41:with_namespace(n)
S41:declare("id", tq.Integer, {inverse = true})
S41:declare("v", tq.Integer)
local tA41 = n.S41:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA41.ID = S41.id
tA41.C41 = S41.v
w.A41 = tA41
local tB41 = n.S41:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB41.ID = S41.id
tB41.C41 = S41.v
w.B41 = tB41
S41:require_storage{from = {w.A41, w.B41}}
n.S42 = tq.dimension()
local S42 = n.S42:with_namespace(n)
S42:declare("id", tq.Integer, {inverse = true})
S42:declare("v", tq.Integer)
local tA42 = n.S42:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA42.ID = S42.id
tA42.C42 = S42.v
w.A42 = tA42
local tB42 = n.S42:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB42.ID = S42.id
tB42.C42 = S42.v
w.B42 = tB42
S42:require_storage{from = {w.A42, w.B42}}
n.S43 = tq.dimension()
local S43 = n.S43:with_namespace(n)
S43:declare("id", tq.Integer, {inverse = true})
S43:declare("v", tq.Integer)
local tA43 = n.S43:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA43.ID = S43.id
tA43.C43 = S43.v
w.A43 = tA43
local tB43 = n.S43:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB43.ID = S43.id
tB43.C43 = S43.v
w.B43 = tB43
S43:require_storage{from = {w.A43, w.B43}}
n.S44 = tq.dimension()
local S44 = n.S44:with_namespace(n)
S44:declare("id", tq.Integer, {inverse = true})
S44:declare("v", tq.Integer)
local tA44 = n.S44:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA44.ID = S44.id
tA44.C44 = S44.v
w.A44 = tA44
local tB44 = n.S44:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB44.ID = S44.id
tB44.C44 = S44.v
w.B44 = tB44
S44:require_storage{from = {w.A44, w.B44}}
n.S45 = tq.dimension()
local S45 = n.S45:with_namespace(n)
S45:declare("id", tq.Integer, {inverse = true})
S45:declare("v", tq.Integer)
local tA45 = n.S45:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA45.ID = S45.id
tA45.C45 = S45.v
w.A45 = tA45
local tB45 = n.S45:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB45.ID = S45.id
tB45.C45 = S45.v
w.B45 = tB45
S45:require_storage{from = {w.A45, w.B45}}
n.S46 = tq.dimension()
local S46 = n.S46:with_namespace(n)
S46:declare("id", tq.Integer, {inverse = true})
S46:declare("v", tq.Integer)
local tA46 = n.S46:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA46.ID = S46.id
tA46.C46 = S46.v
w.A46 = tA46
local tB46 = n.S46:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB46.ID = S46.id
tB46.C46 = S46.v
w.B46 = tB46
S46:require_storage{from = {w.A46, w.B46}}
n.S47 = tq.dimension()
local S47 = n.S47:with_namespace(n)
S47:declare("id", tq.Integer, {inverse = true})
S47:declare("v", tq.Integer)
local tA47 = n.S47:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA47.ID = S47.id
tA47.C47 = S47.v
w.A47 = tA47
local tB47 = n.S47:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB47.ID = S47.id
tB47.C47 = S47.v
w.B47 = tB47
S47:require_storage{from = {w.A47, w.B47}}
n.S48 = tq.dimension()
local S48 = n.S48:with_namespace(n)
S48:declare("id", tq.Integer, {inverse = true})
S48:declare("v", tq.Integer)
local tA48 = n.S48:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA48.ID = S48.id
tA48.C48 = S48.v
w.A48 = tA48
local tB48 = n.S48:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB48.ID = S48.id
tB48.C48 = S48.v
w.B48 = tB48
S48:require_storage{from = {w.A48, w.B48}}
n.S49 = tq.dimension()
local S49 = n.S49:with_namespace(n)
S49:declare("id", tq.Integer, {inverse = true})
S49:declare("v", tq.Integer)
local tA49 = n.S49:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA49.ID = S49.id
tA49.C49 = S49.v
w.A49 = tA49
local tB49 = n.S49:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB49.ID = S49.id
tB49.C49 = S49.v
w.B49 = tB49
S49:require_storage{from = {w.A49, w.B49}}
n.S50 = tq.dimension()
local S50 = n.S50:with_namespace(n)
S50:declare("id", tq.Integer, {inverse = true})
S50:declare("v", tq.Integer)
local tA50 = n.S50:materialized_as{database = "fixture", table = "RV2_WIDE"}
tA50.ID = S50.id
tA50.C50 = S50.v
w.A50 = tA50
local tB50 = n.S50:materialized_as{database = "fixture", table = "RV2_WIDE"}
tB50.ID = S50.id
tB50.C50 = S50.v
w.B50 = tB50
S50:require_storage{from = {w.A50, w.B50}}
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
D:declare("r26", n.S26)
D:declare("r27", n.S27)
D:declare("r28", n.S28)
D:declare("r29", n.S29)
D:declare("r30", n.S30)
D:declare("r31", n.S31)
D:declare("r32", n.S32)
D:declare("r33", n.S33)
D:declare("r34", n.S34)
D:declare("r35", n.S35)
D:declare("r36", n.S36)
D:declare("r37", n.S37)
D:declare("r38", n.S38)
D:declare("r39", n.S39)
D:declare("r40", n.S40)
D:declare("r41", n.S41)
D:declare("r42", n.S42)
D:declare("r43", n.S43)
D:declare("r44", n.S44)
D:declare("r45", n.S45)
D:declare("r46", n.S46)
D:declare("r47", n.S47)
D:declare("r48", n.S48)
D:declare("r49", n.S49)
D:declare("r50", n.S50)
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
d.K11 = D.r11.id
d.K12 = D.r12.id
d.K13 = D.r13.id
d.K14 = D.r14.id
d.K15 = D.r15.id
d.K16 = D.r16.id
d.K17 = D.r17.id
d.K18 = D.r18.id
d.K19 = D.r19.id
d.K20 = D.r20.id
d.K21 = D.r21.id
d.K22 = D.r22.id
d.K23 = D.r23.id
d.K24 = D.r24.id
d.K25 = D.r25.id
d.K26 = D.r26.id
d.K27 = D.r27.id
d.K28 = D.r28.id
d.K29 = D.r29.id
d.K30 = D.r30.id
d.K31 = D.r31.id
d.K32 = D.r32.id
d.K33 = D.r33.id
d.K34 = D.r34.id
d.K35 = D.r35.id
d.K36 = D.r36.id
d.K37 = D.r37.id
d.K38 = D.r38.id
d.K39 = D.r39.id
d.K40 = D.r40.id
d.K41 = D.r41.id
d.K42 = D.r42.id
d.K43 = D.r43.id
d.K44 = D.r44.id
d.K45 = D.r45.id
d.K46 = D.r46.id
d.K47 = D.r47.id
d.K48 = D.r48.id
d.K49 = D.r49.id
d.K50 = D.r50.id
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
o.v26 = D.r26.v
o.v27 = D.r27.v
o.v28 = D.r28.v
o.v29 = D.r29.v
o.v30 = D.r30.v
o.v31 = D.r31.v
o.v32 = D.r32.v
o.v33 = D.r33.v
o.v34 = D.r34.v
o.v35 = D.r35.v
o.v36 = D.r36.v
o.v37 = D.r37.v
o.v38 = D.r38.v
o.v39 = D.r39.v
o.v40 = D.r40.v
o.v41 = D.r41.v
o.v42 = D.r42.v
o.v43 = D.r43.v
o.v44 = D.r44.v
o.v45 = D.r45.v
o.v46 = D.r46.v
o.v47 = D.r47.v
o.v48 = D.r48.v
o.v49 = D.r49.v
o.v50 = D.r50.v
return o
