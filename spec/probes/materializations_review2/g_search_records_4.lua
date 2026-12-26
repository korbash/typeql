local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.S1 = tq.dimension{key = tq.Integer}
local S1 = n.S1:with_namespace(n)

S1:declare("p1", tq.Integer)
S1:declare("p2", tq.Integer)
S1:declare("p3", tq.Integer)
S1:declare("p4", tq.Integer)
S1:declare("p5", tq.Integer)
S1:declare("p6", tq.Integer)
S1:declare("p7", tq.Integer)
S1:declare("p8", tq.Integer)
S1:declare("p9", tq.Integer)
S1:declare("p10", tq.Integer)
S1:declare("p11", tq.Integer)
S1:declare("p12", tq.Integer)
S1:declare("p13", tq.Integer)
S1:declare("p14", tq.Integer)
S1:declare("p15", tq.Integer)
S1:declare("p16", tq.Integer)
S1:declare("p17", tq.Integer)
S1:declare("p18", tq.Integer)
S1:declare("p19", tq.Integer)
S1:declare("p20", tq.Integer)
S1:declare("p21", tq.Integer)
S1:declare("p22", tq.Integer)
S1:declare("p23", tq.Integer)
S1:declare("p24", tq.Integer)
S1:declare("p25", tq.Integer)
S1:declare("p26", tq.Integer)
S1:declare("p27", tq.Integer)
S1:declare("p28", tq.Integer)
S1:declare("p29", tq.Integer)
S1:declare("p30", tq.Integer)
S1:declare("p31", tq.Integer)
S1:declare("p32", tq.Integer)
S1:declare("p33", tq.Integer)
S1:declare("p34", tq.Integer)
S1:declare("p35", tq.Integer)
S1:declare("p36", tq.Integer)
S1:declare("p37", tq.Integer)
S1:declare("p38", tq.Integer)
S1:declare("p39", tq.Integer)
S1:declare("p40", tq.Integer)
S1:declare("p41", tq.Integer)
S1:declare("p42", tq.Integer)
S1:declare("p43", tq.Integer)
S1:declare("p44", tq.Integer)
S1:declare("p45", tq.Integer)
S1:declare("p46", tq.Integer)
S1:declare("p47", tq.Integer)
S1:declare("p48", tq.Integer)
local t1_0 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_0.ID = S1.id.key[1]
t1_0.C16 = S1.p16
t1_0.C32 = S1.p32
t1_0.C48 = S1.p48
w.T01_00 = t1_0
local t1_1 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_1.ID = S1.id.key[1]
t1_1.C1 = S1.p1
t1_1.C17 = S1.p17
t1_1.C33 = S1.p33
w.T01_01 = t1_1
local t1_2 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_2.ID = S1.id.key[1]
t1_2.C2 = S1.p2
t1_2.C18 = S1.p18
t1_2.C34 = S1.p34
w.T01_02 = t1_2
local t1_3 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_3.ID = S1.id.key[1]
t1_3.C3 = S1.p3
t1_3.C19 = S1.p19
t1_3.C35 = S1.p35
w.T01_03 = t1_3
local t1_4 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_4.ID = S1.id.key[1]
t1_4.C4 = S1.p4
t1_4.C20 = S1.p20
t1_4.C36 = S1.p36
w.T01_04 = t1_4
local t1_5 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_5.ID = S1.id.key[1]
t1_5.C5 = S1.p5
t1_5.C21 = S1.p21
t1_5.C37 = S1.p37
w.T01_05 = t1_5
local t1_6 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_6.ID = S1.id.key[1]
t1_6.C6 = S1.p6
t1_6.C22 = S1.p22
t1_6.C38 = S1.p38
w.T01_06 = t1_6
local t1_7 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_7.ID = S1.id.key[1]
t1_7.C7 = S1.p7
t1_7.C23 = S1.p23
t1_7.C39 = S1.p39
w.T01_07 = t1_7
local t1_8 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_8.ID = S1.id.key[1]
t1_8.C8 = S1.p8
t1_8.C24 = S1.p24
t1_8.C40 = S1.p40
w.T01_08 = t1_8
local t1_9 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_9.ID = S1.id.key[1]
t1_9.C9 = S1.p9
t1_9.C25 = S1.p25
t1_9.C41 = S1.p41
w.T01_09 = t1_9
local t1_10 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_10.ID = S1.id.key[1]
t1_10.C10 = S1.p10
t1_10.C26 = S1.p26
t1_10.C42 = S1.p42
w.T01_10 = t1_10
local t1_11 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_11.ID = S1.id.key[1]
t1_11.C11 = S1.p11
t1_11.C27 = S1.p27
t1_11.C43 = S1.p43
w.T01_11 = t1_11
local t1_12 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_12.ID = S1.id.key[1]
t1_12.C12 = S1.p12
t1_12.C28 = S1.p28
t1_12.C44 = S1.p44
w.T01_12 = t1_12
local t1_13 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_13.ID = S1.id.key[1]
t1_13.C13 = S1.p13
t1_13.C29 = S1.p29
t1_13.C45 = S1.p45
w.T01_13 = t1_13
local t1_14 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_14.ID = S1.id.key[1]
t1_14.C14 = S1.p14
t1_14.C30 = S1.p30
t1_14.C46 = S1.p46
w.T01_14 = t1_14
local t1_15 = n.S1:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1_15.ID = S1.id.key[1]
t1_15.C15 = S1.p15
t1_15.C31 = S1.p31
t1_15.C47 = S1.p47
w.T01_15 = t1_15
S1:require_storage{from = {w.T01_00, w.T01_01, w.T01_02, w.T01_03, w.T01_04, w.T01_05, w.T01_06, w.T01_07, w.T01_08, w.T01_09, w.T01_10, w.T01_11, w.T01_12, w.T01_13, w.T01_14, w.T01_15}}
n.S2 = tq.dimension{key = tq.Integer}
local S2 = n.S2:with_namespace(n)

S2:declare("p1", tq.Integer)
S2:declare("p2", tq.Integer)
S2:declare("p3", tq.Integer)
S2:declare("p4", tq.Integer)
S2:declare("p5", tq.Integer)
S2:declare("p6", tq.Integer)
S2:declare("p7", tq.Integer)
S2:declare("p8", tq.Integer)
S2:declare("p9", tq.Integer)
S2:declare("p10", tq.Integer)
S2:declare("p11", tq.Integer)
S2:declare("p12", tq.Integer)
S2:declare("p13", tq.Integer)
S2:declare("p14", tq.Integer)
S2:declare("p15", tq.Integer)
S2:declare("p16", tq.Integer)
S2:declare("p17", tq.Integer)
S2:declare("p18", tq.Integer)
S2:declare("p19", tq.Integer)
S2:declare("p20", tq.Integer)
S2:declare("p21", tq.Integer)
S2:declare("p22", tq.Integer)
S2:declare("p23", tq.Integer)
S2:declare("p24", tq.Integer)
S2:declare("p25", tq.Integer)
S2:declare("p26", tq.Integer)
S2:declare("p27", tq.Integer)
S2:declare("p28", tq.Integer)
S2:declare("p29", tq.Integer)
S2:declare("p30", tq.Integer)
S2:declare("p31", tq.Integer)
S2:declare("p32", tq.Integer)
S2:declare("p33", tq.Integer)
S2:declare("p34", tq.Integer)
S2:declare("p35", tq.Integer)
S2:declare("p36", tq.Integer)
S2:declare("p37", tq.Integer)
S2:declare("p38", tq.Integer)
S2:declare("p39", tq.Integer)
S2:declare("p40", tq.Integer)
S2:declare("p41", tq.Integer)
S2:declare("p42", tq.Integer)
S2:declare("p43", tq.Integer)
S2:declare("p44", tq.Integer)
S2:declare("p45", tq.Integer)
S2:declare("p46", tq.Integer)
S2:declare("p47", tq.Integer)
S2:declare("p48", tq.Integer)
local t2_0 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_0.ID = S2.id.key[1]
t2_0.C16 = S2.p16
t2_0.C32 = S2.p32
t2_0.C48 = S2.p48
w.T02_00 = t2_0
local t2_1 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_1.ID = S2.id.key[1]
t2_1.C1 = S2.p1
t2_1.C17 = S2.p17
t2_1.C33 = S2.p33
w.T02_01 = t2_1
local t2_2 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_2.ID = S2.id.key[1]
t2_2.C2 = S2.p2
t2_2.C18 = S2.p18
t2_2.C34 = S2.p34
w.T02_02 = t2_2
local t2_3 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_3.ID = S2.id.key[1]
t2_3.C3 = S2.p3
t2_3.C19 = S2.p19
t2_3.C35 = S2.p35
w.T02_03 = t2_3
local t2_4 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_4.ID = S2.id.key[1]
t2_4.C4 = S2.p4
t2_4.C20 = S2.p20
t2_4.C36 = S2.p36
w.T02_04 = t2_4
local t2_5 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_5.ID = S2.id.key[1]
t2_5.C5 = S2.p5
t2_5.C21 = S2.p21
t2_5.C37 = S2.p37
w.T02_05 = t2_5
local t2_6 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_6.ID = S2.id.key[1]
t2_6.C6 = S2.p6
t2_6.C22 = S2.p22
t2_6.C38 = S2.p38
w.T02_06 = t2_6
local t2_7 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_7.ID = S2.id.key[1]
t2_7.C7 = S2.p7
t2_7.C23 = S2.p23
t2_7.C39 = S2.p39
w.T02_07 = t2_7
local t2_8 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_8.ID = S2.id.key[1]
t2_8.C8 = S2.p8
t2_8.C24 = S2.p24
t2_8.C40 = S2.p40
w.T02_08 = t2_8
local t2_9 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_9.ID = S2.id.key[1]
t2_9.C9 = S2.p9
t2_9.C25 = S2.p25
t2_9.C41 = S2.p41
w.T02_09 = t2_9
local t2_10 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_10.ID = S2.id.key[1]
t2_10.C10 = S2.p10
t2_10.C26 = S2.p26
t2_10.C42 = S2.p42
w.T02_10 = t2_10
local t2_11 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_11.ID = S2.id.key[1]
t2_11.C11 = S2.p11
t2_11.C27 = S2.p27
t2_11.C43 = S2.p43
w.T02_11 = t2_11
local t2_12 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_12.ID = S2.id.key[1]
t2_12.C12 = S2.p12
t2_12.C28 = S2.p28
t2_12.C44 = S2.p44
w.T02_12 = t2_12
local t2_13 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_13.ID = S2.id.key[1]
t2_13.C13 = S2.p13
t2_13.C29 = S2.p29
t2_13.C45 = S2.p45
w.T02_13 = t2_13
local t2_14 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_14.ID = S2.id.key[1]
t2_14.C14 = S2.p14
t2_14.C30 = S2.p30
t2_14.C46 = S2.p46
w.T02_14 = t2_14
local t2_15 = n.S2:materialized_as{database = "fixture", table = "RV2_WIDE"}
t2_15.ID = S2.id.key[1]
t2_15.C15 = S2.p15
t2_15.C31 = S2.p31
t2_15.C47 = S2.p47
w.T02_15 = t2_15
S2:require_storage{from = {w.T02_00, w.T02_01, w.T02_02, w.T02_03, w.T02_04, w.T02_05, w.T02_06, w.T02_07, w.T02_08, w.T02_09, w.T02_10, w.T02_11, w.T02_12, w.T02_13, w.T02_14, w.T02_15}}
n.S3 = tq.dimension{key = tq.Integer}
local S3 = n.S3:with_namespace(n)

S3:declare("p1", tq.Integer)
S3:declare("p2", tq.Integer)
S3:declare("p3", tq.Integer)
S3:declare("p4", tq.Integer)
S3:declare("p5", tq.Integer)
S3:declare("p6", tq.Integer)
S3:declare("p7", tq.Integer)
S3:declare("p8", tq.Integer)
S3:declare("p9", tq.Integer)
S3:declare("p10", tq.Integer)
S3:declare("p11", tq.Integer)
S3:declare("p12", tq.Integer)
S3:declare("p13", tq.Integer)
S3:declare("p14", tq.Integer)
S3:declare("p15", tq.Integer)
S3:declare("p16", tq.Integer)
S3:declare("p17", tq.Integer)
S3:declare("p18", tq.Integer)
S3:declare("p19", tq.Integer)
S3:declare("p20", tq.Integer)
S3:declare("p21", tq.Integer)
S3:declare("p22", tq.Integer)
S3:declare("p23", tq.Integer)
S3:declare("p24", tq.Integer)
S3:declare("p25", tq.Integer)
S3:declare("p26", tq.Integer)
S3:declare("p27", tq.Integer)
S3:declare("p28", tq.Integer)
S3:declare("p29", tq.Integer)
S3:declare("p30", tq.Integer)
S3:declare("p31", tq.Integer)
S3:declare("p32", tq.Integer)
S3:declare("p33", tq.Integer)
S3:declare("p34", tq.Integer)
S3:declare("p35", tq.Integer)
S3:declare("p36", tq.Integer)
S3:declare("p37", tq.Integer)
S3:declare("p38", tq.Integer)
S3:declare("p39", tq.Integer)
S3:declare("p40", tq.Integer)
S3:declare("p41", tq.Integer)
S3:declare("p42", tq.Integer)
S3:declare("p43", tq.Integer)
S3:declare("p44", tq.Integer)
S3:declare("p45", tq.Integer)
S3:declare("p46", tq.Integer)
S3:declare("p47", tq.Integer)
S3:declare("p48", tq.Integer)
local t3_0 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_0.ID = S3.id.key[1]
t3_0.C16 = S3.p16
t3_0.C32 = S3.p32
t3_0.C48 = S3.p48
w.T03_00 = t3_0
local t3_1 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_1.ID = S3.id.key[1]
t3_1.C1 = S3.p1
t3_1.C17 = S3.p17
t3_1.C33 = S3.p33
w.T03_01 = t3_1
local t3_2 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_2.ID = S3.id.key[1]
t3_2.C2 = S3.p2
t3_2.C18 = S3.p18
t3_2.C34 = S3.p34
w.T03_02 = t3_2
local t3_3 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_3.ID = S3.id.key[1]
t3_3.C3 = S3.p3
t3_3.C19 = S3.p19
t3_3.C35 = S3.p35
w.T03_03 = t3_3
local t3_4 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_4.ID = S3.id.key[1]
t3_4.C4 = S3.p4
t3_4.C20 = S3.p20
t3_4.C36 = S3.p36
w.T03_04 = t3_4
local t3_5 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_5.ID = S3.id.key[1]
t3_5.C5 = S3.p5
t3_5.C21 = S3.p21
t3_5.C37 = S3.p37
w.T03_05 = t3_5
local t3_6 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_6.ID = S3.id.key[1]
t3_6.C6 = S3.p6
t3_6.C22 = S3.p22
t3_6.C38 = S3.p38
w.T03_06 = t3_6
local t3_7 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_7.ID = S3.id.key[1]
t3_7.C7 = S3.p7
t3_7.C23 = S3.p23
t3_7.C39 = S3.p39
w.T03_07 = t3_7
local t3_8 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_8.ID = S3.id.key[1]
t3_8.C8 = S3.p8
t3_8.C24 = S3.p24
t3_8.C40 = S3.p40
w.T03_08 = t3_8
local t3_9 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_9.ID = S3.id.key[1]
t3_9.C9 = S3.p9
t3_9.C25 = S3.p25
t3_9.C41 = S3.p41
w.T03_09 = t3_9
local t3_10 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_10.ID = S3.id.key[1]
t3_10.C10 = S3.p10
t3_10.C26 = S3.p26
t3_10.C42 = S3.p42
w.T03_10 = t3_10
local t3_11 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_11.ID = S3.id.key[1]
t3_11.C11 = S3.p11
t3_11.C27 = S3.p27
t3_11.C43 = S3.p43
w.T03_11 = t3_11
local t3_12 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_12.ID = S3.id.key[1]
t3_12.C12 = S3.p12
t3_12.C28 = S3.p28
t3_12.C44 = S3.p44
w.T03_12 = t3_12
local t3_13 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_13.ID = S3.id.key[1]
t3_13.C13 = S3.p13
t3_13.C29 = S3.p29
t3_13.C45 = S3.p45
w.T03_13 = t3_13
local t3_14 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_14.ID = S3.id.key[1]
t3_14.C14 = S3.p14
t3_14.C30 = S3.p30
t3_14.C46 = S3.p46
w.T03_14 = t3_14
local t3_15 = n.S3:materialized_as{database = "fixture", table = "RV2_WIDE"}
t3_15.ID = S3.id.key[1]
t3_15.C15 = S3.p15
t3_15.C31 = S3.p31
t3_15.C47 = S3.p47
w.T03_15 = t3_15
S3:require_storage{from = {w.T03_00, w.T03_01, w.T03_02, w.T03_03, w.T03_04, w.T03_05, w.T03_06, w.T03_07, w.T03_08, w.T03_09, w.T03_10, w.T03_11, w.T03_12, w.T03_13, w.T03_14, w.T03_15}}
n.S4 = tq.dimension{key = tq.Integer}
local S4 = n.S4:with_namespace(n)

S4:declare("p1", tq.Integer)
S4:declare("p2", tq.Integer)
S4:declare("p3", tq.Integer)
S4:declare("p4", tq.Integer)
S4:declare("p5", tq.Integer)
S4:declare("p6", tq.Integer)
S4:declare("p7", tq.Integer)
S4:declare("p8", tq.Integer)
S4:declare("p9", tq.Integer)
S4:declare("p10", tq.Integer)
S4:declare("p11", tq.Integer)
S4:declare("p12", tq.Integer)
S4:declare("p13", tq.Integer)
S4:declare("p14", tq.Integer)
S4:declare("p15", tq.Integer)
S4:declare("p16", tq.Integer)
S4:declare("p17", tq.Integer)
S4:declare("p18", tq.Integer)
S4:declare("p19", tq.Integer)
S4:declare("p20", tq.Integer)
S4:declare("p21", tq.Integer)
S4:declare("p22", tq.Integer)
S4:declare("p23", tq.Integer)
S4:declare("p24", tq.Integer)
S4:declare("p25", tq.Integer)
S4:declare("p26", tq.Integer)
S4:declare("p27", tq.Integer)
S4:declare("p28", tq.Integer)
S4:declare("p29", tq.Integer)
S4:declare("p30", tq.Integer)
S4:declare("p31", tq.Integer)
S4:declare("p32", tq.Integer)
S4:declare("p33", tq.Integer)
S4:declare("p34", tq.Integer)
S4:declare("p35", tq.Integer)
S4:declare("p36", tq.Integer)
S4:declare("p37", tq.Integer)
S4:declare("p38", tq.Integer)
S4:declare("p39", tq.Integer)
S4:declare("p40", tq.Integer)
S4:declare("p41", tq.Integer)
S4:declare("p42", tq.Integer)
S4:declare("p43", tq.Integer)
S4:declare("p44", tq.Integer)
S4:declare("p45", tq.Integer)
S4:declare("p46", tq.Integer)
S4:declare("p47", tq.Integer)
S4:declare("p48", tq.Integer)
local t4_0 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_0.ID = S4.id.key[1]
t4_0.C16 = S4.p16
t4_0.C32 = S4.p32
t4_0.C48 = S4.p48
w.T04_00 = t4_0
local t4_1 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_1.ID = S4.id.key[1]
t4_1.C1 = S4.p1
t4_1.C17 = S4.p17
t4_1.C33 = S4.p33
w.T04_01 = t4_1
local t4_2 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_2.ID = S4.id.key[1]
t4_2.C2 = S4.p2
t4_2.C18 = S4.p18
t4_2.C34 = S4.p34
w.T04_02 = t4_2
local t4_3 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_3.ID = S4.id.key[1]
t4_3.C3 = S4.p3
t4_3.C19 = S4.p19
t4_3.C35 = S4.p35
w.T04_03 = t4_3
local t4_4 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_4.ID = S4.id.key[1]
t4_4.C4 = S4.p4
t4_4.C20 = S4.p20
t4_4.C36 = S4.p36
w.T04_04 = t4_4
local t4_5 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_5.ID = S4.id.key[1]
t4_5.C5 = S4.p5
t4_5.C21 = S4.p21
t4_5.C37 = S4.p37
w.T04_05 = t4_5
local t4_6 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_6.ID = S4.id.key[1]
t4_6.C6 = S4.p6
t4_6.C22 = S4.p22
t4_6.C38 = S4.p38
w.T04_06 = t4_6
local t4_7 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_7.ID = S4.id.key[1]
t4_7.C7 = S4.p7
t4_7.C23 = S4.p23
t4_7.C39 = S4.p39
w.T04_07 = t4_7
local t4_8 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_8.ID = S4.id.key[1]
t4_8.C8 = S4.p8
t4_8.C24 = S4.p24
t4_8.C40 = S4.p40
w.T04_08 = t4_8
local t4_9 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_9.ID = S4.id.key[1]
t4_9.C9 = S4.p9
t4_9.C25 = S4.p25
t4_9.C41 = S4.p41
w.T04_09 = t4_9
local t4_10 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_10.ID = S4.id.key[1]
t4_10.C10 = S4.p10
t4_10.C26 = S4.p26
t4_10.C42 = S4.p42
w.T04_10 = t4_10
local t4_11 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_11.ID = S4.id.key[1]
t4_11.C11 = S4.p11
t4_11.C27 = S4.p27
t4_11.C43 = S4.p43
w.T04_11 = t4_11
local t4_12 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_12.ID = S4.id.key[1]
t4_12.C12 = S4.p12
t4_12.C28 = S4.p28
t4_12.C44 = S4.p44
w.T04_12 = t4_12
local t4_13 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_13.ID = S4.id.key[1]
t4_13.C13 = S4.p13
t4_13.C29 = S4.p29
t4_13.C45 = S4.p45
w.T04_13 = t4_13
local t4_14 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_14.ID = S4.id.key[1]
t4_14.C14 = S4.p14
t4_14.C30 = S4.p30
t4_14.C46 = S4.p46
w.T04_14 = t4_14
local t4_15 = n.S4:materialized_as{database = "fixture", table = "RV2_WIDE"}
t4_15.ID = S4.id.key[1]
t4_15.C15 = S4.p15
t4_15.C31 = S4.p31
t4_15.C47 = S4.p47
w.T04_15 = t4_15
S4:require_storage{from = {w.T04_00, w.T04_01, w.T04_02, w.T04_03, w.T04_04, w.T04_05, w.T04_06, w.T04_07, w.T04_08, w.T04_09, w.T04_10, w.T04_11, w.T04_12, w.T04_13, w.T04_14, w.T04_15}}
n.D = tq.dimension{key = tq.Integer}
local D = n.D:with_namespace(n)

D:declare("r1", n.S1)
D:declare("r2", n.S2)
D:declare("r3", n.S3)
D:declare("r4", n.S4)
local d = n.D:materialized_as{database = "fixture", table = "RV2_WIDE"}
d.ID = D.id.key[1]
d.K1 = D.r1.id.key[1]
d.K2 = D.r2.id.key[1]
d.K3 = D.r3.id.key[1]
d.K4 = D.r4.id.key[1]
w.D = d
D:require_storage{from = {w.D}}
local o = n.D:with_namespace(O)
o.identifier = D.id.key[1]
o.v1_1 = D.r1.p1
o.v1_2 = D.r1.p2
o.v1_3 = D.r1.p3
o.v1_4 = D.r1.p4
o.v1_5 = D.r1.p5
o.v1_6 = D.r1.p6
o.v1_7 = D.r1.p7
o.v1_8 = D.r1.p8
o.v1_9 = D.r1.p9
o.v1_10 = D.r1.p10
o.v1_11 = D.r1.p11
o.v1_12 = D.r1.p12
o.v1_13 = D.r1.p13
o.v1_14 = D.r1.p14
o.v1_15 = D.r1.p15
o.v1_16 = D.r1.p16
o.v1_17 = D.r1.p17
o.v1_18 = D.r1.p18
o.v1_19 = D.r1.p19
o.v1_20 = D.r1.p20
o.v1_21 = D.r1.p21
o.v1_22 = D.r1.p22
o.v1_23 = D.r1.p23
o.v1_24 = D.r1.p24
o.v1_25 = D.r1.p25
o.v1_26 = D.r1.p26
o.v1_27 = D.r1.p27
o.v1_28 = D.r1.p28
o.v1_29 = D.r1.p29
o.v1_30 = D.r1.p30
o.v1_31 = D.r1.p31
o.v1_32 = D.r1.p32
o.v1_33 = D.r1.p33
o.v1_34 = D.r1.p34
o.v1_35 = D.r1.p35
o.v1_36 = D.r1.p36
o.v1_37 = D.r1.p37
o.v1_38 = D.r1.p38
o.v1_39 = D.r1.p39
o.v1_40 = D.r1.p40
o.v1_41 = D.r1.p41
o.v1_42 = D.r1.p42
o.v1_43 = D.r1.p43
o.v1_44 = D.r1.p44
o.v1_45 = D.r1.p45
o.v1_46 = D.r1.p46
o.v1_47 = D.r1.p47
o.v1_48 = D.r1.p48
o.v2_1 = D.r2.p1
o.v2_2 = D.r2.p2
o.v2_3 = D.r2.p3
o.v2_4 = D.r2.p4
o.v2_5 = D.r2.p5
o.v2_6 = D.r2.p6
o.v2_7 = D.r2.p7
o.v2_8 = D.r2.p8
o.v2_9 = D.r2.p9
o.v2_10 = D.r2.p10
o.v2_11 = D.r2.p11
o.v2_12 = D.r2.p12
o.v2_13 = D.r2.p13
o.v2_14 = D.r2.p14
o.v2_15 = D.r2.p15
o.v2_16 = D.r2.p16
o.v2_17 = D.r2.p17
o.v2_18 = D.r2.p18
o.v2_19 = D.r2.p19
o.v2_20 = D.r2.p20
o.v2_21 = D.r2.p21
o.v2_22 = D.r2.p22
o.v2_23 = D.r2.p23
o.v2_24 = D.r2.p24
o.v2_25 = D.r2.p25
o.v2_26 = D.r2.p26
o.v2_27 = D.r2.p27
o.v2_28 = D.r2.p28
o.v2_29 = D.r2.p29
o.v2_30 = D.r2.p30
o.v2_31 = D.r2.p31
o.v2_32 = D.r2.p32
o.v2_33 = D.r2.p33
o.v2_34 = D.r2.p34
o.v2_35 = D.r2.p35
o.v2_36 = D.r2.p36
o.v2_37 = D.r2.p37
o.v2_38 = D.r2.p38
o.v2_39 = D.r2.p39
o.v2_40 = D.r2.p40
o.v2_41 = D.r2.p41
o.v2_42 = D.r2.p42
o.v2_43 = D.r2.p43
o.v2_44 = D.r2.p44
o.v2_45 = D.r2.p45
o.v2_46 = D.r2.p46
o.v2_47 = D.r2.p47
o.v2_48 = D.r2.p48
o.v3_1 = D.r3.p1
o.v3_2 = D.r3.p2
o.v3_3 = D.r3.p3
o.v3_4 = D.r3.p4
o.v3_5 = D.r3.p5
o.v3_6 = D.r3.p6
o.v3_7 = D.r3.p7
o.v3_8 = D.r3.p8
o.v3_9 = D.r3.p9
o.v3_10 = D.r3.p10
o.v3_11 = D.r3.p11
o.v3_12 = D.r3.p12
o.v3_13 = D.r3.p13
o.v3_14 = D.r3.p14
o.v3_15 = D.r3.p15
o.v3_16 = D.r3.p16
o.v3_17 = D.r3.p17
o.v3_18 = D.r3.p18
o.v3_19 = D.r3.p19
o.v3_20 = D.r3.p20
o.v3_21 = D.r3.p21
o.v3_22 = D.r3.p22
o.v3_23 = D.r3.p23
o.v3_24 = D.r3.p24
o.v3_25 = D.r3.p25
o.v3_26 = D.r3.p26
o.v3_27 = D.r3.p27
o.v3_28 = D.r3.p28
o.v3_29 = D.r3.p29
o.v3_30 = D.r3.p30
o.v3_31 = D.r3.p31
o.v3_32 = D.r3.p32
o.v3_33 = D.r3.p33
o.v3_34 = D.r3.p34
o.v3_35 = D.r3.p35
o.v3_36 = D.r3.p36
o.v3_37 = D.r3.p37
o.v3_38 = D.r3.p38
o.v3_39 = D.r3.p39
o.v3_40 = D.r3.p40
o.v3_41 = D.r3.p41
o.v3_42 = D.r3.p42
o.v3_43 = D.r3.p43
o.v3_44 = D.r3.p44
o.v3_45 = D.r3.p45
o.v3_46 = D.r3.p46
o.v3_47 = D.r3.p47
o.v3_48 = D.r3.p48
o.v4_1 = D.r4.p1
o.v4_2 = D.r4.p2
o.v4_3 = D.r4.p3
o.v4_4 = D.r4.p4
o.v4_5 = D.r4.p5
o.v4_6 = D.r4.p6
o.v4_7 = D.r4.p7
o.v4_8 = D.r4.p8
o.v4_9 = D.r4.p9
o.v4_10 = D.r4.p10
o.v4_11 = D.r4.p11
o.v4_12 = D.r4.p12
o.v4_13 = D.r4.p13
o.v4_14 = D.r4.p14
o.v4_15 = D.r4.p15
o.v4_16 = D.r4.p16
o.v4_17 = D.r4.p17
o.v4_18 = D.r4.p18
o.v4_19 = D.r4.p19
o.v4_20 = D.r4.p20
o.v4_21 = D.r4.p21
o.v4_22 = D.r4.p22
o.v4_23 = D.r4.p23
o.v4_24 = D.r4.p24
o.v4_25 = D.r4.p25
o.v4_26 = D.r4.p26
o.v4_27 = D.r4.p27
o.v4_28 = D.r4.p28
o.v4_29 = D.r4.p29
o.v4_30 = D.r4.p30
o.v4_31 = D.r4.p31
o.v4_32 = D.r4.p32
o.v4_33 = D.r4.p33
o.v4_34 = D.r4.p34
o.v4_35 = D.r4.p35
o.v4_36 = D.r4.p36
o.v4_37 = D.r4.p37
o.v4_38 = D.r4.p38
o.v4_39 = D.r4.p39
o.v4_40 = D.r4.p40
o.v4_41 = D.r4.p41
o.v4_42 = D.r4.p42
o.v4_43 = D.r4.p43
o.v4_44 = D.r4.p44
o.v4_45 = D.r4.p45
o.v4_46 = D.r4.p46
o.v4_47 = D.r4.p47
o.v4_48 = D.r4.p48
return o
