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
n.S5 = tq.dimension{key = tq.Integer}
local S5 = n.S5:with_namespace(n)

S5:declare("p1", tq.Integer)
S5:declare("p2", tq.Integer)
S5:declare("p3", tq.Integer)
S5:declare("p4", tq.Integer)
S5:declare("p5", tq.Integer)
S5:declare("p6", tq.Integer)
S5:declare("p7", tq.Integer)
S5:declare("p8", tq.Integer)
S5:declare("p9", tq.Integer)
S5:declare("p10", tq.Integer)
S5:declare("p11", tq.Integer)
S5:declare("p12", tq.Integer)
S5:declare("p13", tq.Integer)
S5:declare("p14", tq.Integer)
S5:declare("p15", tq.Integer)
S5:declare("p16", tq.Integer)
S5:declare("p17", tq.Integer)
S5:declare("p18", tq.Integer)
S5:declare("p19", tq.Integer)
S5:declare("p20", tq.Integer)
S5:declare("p21", tq.Integer)
S5:declare("p22", tq.Integer)
S5:declare("p23", tq.Integer)
S5:declare("p24", tq.Integer)
S5:declare("p25", tq.Integer)
S5:declare("p26", tq.Integer)
S5:declare("p27", tq.Integer)
S5:declare("p28", tq.Integer)
S5:declare("p29", tq.Integer)
S5:declare("p30", tq.Integer)
S5:declare("p31", tq.Integer)
S5:declare("p32", tq.Integer)
S5:declare("p33", tq.Integer)
S5:declare("p34", tq.Integer)
S5:declare("p35", tq.Integer)
S5:declare("p36", tq.Integer)
S5:declare("p37", tq.Integer)
S5:declare("p38", tq.Integer)
S5:declare("p39", tq.Integer)
S5:declare("p40", tq.Integer)
S5:declare("p41", tq.Integer)
S5:declare("p42", tq.Integer)
S5:declare("p43", tq.Integer)
S5:declare("p44", tq.Integer)
S5:declare("p45", tq.Integer)
S5:declare("p46", tq.Integer)
S5:declare("p47", tq.Integer)
S5:declare("p48", tq.Integer)
local t5_0 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_0.ID = S5.id.key[1]
t5_0.C16 = S5.p16
t5_0.C32 = S5.p32
t5_0.C48 = S5.p48
w.T05_00 = t5_0
local t5_1 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_1.ID = S5.id.key[1]
t5_1.C1 = S5.p1
t5_1.C17 = S5.p17
t5_1.C33 = S5.p33
w.T05_01 = t5_1
local t5_2 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_2.ID = S5.id.key[1]
t5_2.C2 = S5.p2
t5_2.C18 = S5.p18
t5_2.C34 = S5.p34
w.T05_02 = t5_2
local t5_3 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_3.ID = S5.id.key[1]
t5_3.C3 = S5.p3
t5_3.C19 = S5.p19
t5_3.C35 = S5.p35
w.T05_03 = t5_3
local t5_4 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_4.ID = S5.id.key[1]
t5_4.C4 = S5.p4
t5_4.C20 = S5.p20
t5_4.C36 = S5.p36
w.T05_04 = t5_4
local t5_5 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_5.ID = S5.id.key[1]
t5_5.C5 = S5.p5
t5_5.C21 = S5.p21
t5_5.C37 = S5.p37
w.T05_05 = t5_5
local t5_6 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_6.ID = S5.id.key[1]
t5_6.C6 = S5.p6
t5_6.C22 = S5.p22
t5_6.C38 = S5.p38
w.T05_06 = t5_6
local t5_7 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_7.ID = S5.id.key[1]
t5_7.C7 = S5.p7
t5_7.C23 = S5.p23
t5_7.C39 = S5.p39
w.T05_07 = t5_7
local t5_8 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_8.ID = S5.id.key[1]
t5_8.C8 = S5.p8
t5_8.C24 = S5.p24
t5_8.C40 = S5.p40
w.T05_08 = t5_8
local t5_9 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_9.ID = S5.id.key[1]
t5_9.C9 = S5.p9
t5_9.C25 = S5.p25
t5_9.C41 = S5.p41
w.T05_09 = t5_9
local t5_10 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_10.ID = S5.id.key[1]
t5_10.C10 = S5.p10
t5_10.C26 = S5.p26
t5_10.C42 = S5.p42
w.T05_10 = t5_10
local t5_11 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_11.ID = S5.id.key[1]
t5_11.C11 = S5.p11
t5_11.C27 = S5.p27
t5_11.C43 = S5.p43
w.T05_11 = t5_11
local t5_12 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_12.ID = S5.id.key[1]
t5_12.C12 = S5.p12
t5_12.C28 = S5.p28
t5_12.C44 = S5.p44
w.T05_12 = t5_12
local t5_13 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_13.ID = S5.id.key[1]
t5_13.C13 = S5.p13
t5_13.C29 = S5.p29
t5_13.C45 = S5.p45
w.T05_13 = t5_13
local t5_14 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_14.ID = S5.id.key[1]
t5_14.C14 = S5.p14
t5_14.C30 = S5.p30
t5_14.C46 = S5.p46
w.T05_14 = t5_14
local t5_15 = n.S5:materialized_as{database = "fixture", table = "RV2_WIDE"}
t5_15.ID = S5.id.key[1]
t5_15.C15 = S5.p15
t5_15.C31 = S5.p31
t5_15.C47 = S5.p47
w.T05_15 = t5_15
S5:require_storage{from = {w.T05_00, w.T05_01, w.T05_02, w.T05_03, w.T05_04, w.T05_05, w.T05_06, w.T05_07, w.T05_08, w.T05_09, w.T05_10, w.T05_11, w.T05_12, w.T05_13, w.T05_14, w.T05_15}}
n.S6 = tq.dimension{key = tq.Integer}
local S6 = n.S6:with_namespace(n)

S6:declare("p1", tq.Integer)
S6:declare("p2", tq.Integer)
S6:declare("p3", tq.Integer)
S6:declare("p4", tq.Integer)
S6:declare("p5", tq.Integer)
S6:declare("p6", tq.Integer)
S6:declare("p7", tq.Integer)
S6:declare("p8", tq.Integer)
S6:declare("p9", tq.Integer)
S6:declare("p10", tq.Integer)
S6:declare("p11", tq.Integer)
S6:declare("p12", tq.Integer)
S6:declare("p13", tq.Integer)
S6:declare("p14", tq.Integer)
S6:declare("p15", tq.Integer)
S6:declare("p16", tq.Integer)
S6:declare("p17", tq.Integer)
S6:declare("p18", tq.Integer)
S6:declare("p19", tq.Integer)
S6:declare("p20", tq.Integer)
S6:declare("p21", tq.Integer)
S6:declare("p22", tq.Integer)
S6:declare("p23", tq.Integer)
S6:declare("p24", tq.Integer)
S6:declare("p25", tq.Integer)
S6:declare("p26", tq.Integer)
S6:declare("p27", tq.Integer)
S6:declare("p28", tq.Integer)
S6:declare("p29", tq.Integer)
S6:declare("p30", tq.Integer)
S6:declare("p31", tq.Integer)
S6:declare("p32", tq.Integer)
S6:declare("p33", tq.Integer)
S6:declare("p34", tq.Integer)
S6:declare("p35", tq.Integer)
S6:declare("p36", tq.Integer)
S6:declare("p37", tq.Integer)
S6:declare("p38", tq.Integer)
S6:declare("p39", tq.Integer)
S6:declare("p40", tq.Integer)
S6:declare("p41", tq.Integer)
S6:declare("p42", tq.Integer)
S6:declare("p43", tq.Integer)
S6:declare("p44", tq.Integer)
S6:declare("p45", tq.Integer)
S6:declare("p46", tq.Integer)
S6:declare("p47", tq.Integer)
S6:declare("p48", tq.Integer)
local t6_0 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_0.ID = S6.id.key[1]
t6_0.C16 = S6.p16
t6_0.C32 = S6.p32
t6_0.C48 = S6.p48
w.T06_00 = t6_0
local t6_1 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_1.ID = S6.id.key[1]
t6_1.C1 = S6.p1
t6_1.C17 = S6.p17
t6_1.C33 = S6.p33
w.T06_01 = t6_1
local t6_2 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_2.ID = S6.id.key[1]
t6_2.C2 = S6.p2
t6_2.C18 = S6.p18
t6_2.C34 = S6.p34
w.T06_02 = t6_2
local t6_3 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_3.ID = S6.id.key[1]
t6_3.C3 = S6.p3
t6_3.C19 = S6.p19
t6_3.C35 = S6.p35
w.T06_03 = t6_3
local t6_4 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_4.ID = S6.id.key[1]
t6_4.C4 = S6.p4
t6_4.C20 = S6.p20
t6_4.C36 = S6.p36
w.T06_04 = t6_4
local t6_5 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_5.ID = S6.id.key[1]
t6_5.C5 = S6.p5
t6_5.C21 = S6.p21
t6_5.C37 = S6.p37
w.T06_05 = t6_5
local t6_6 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_6.ID = S6.id.key[1]
t6_6.C6 = S6.p6
t6_6.C22 = S6.p22
t6_6.C38 = S6.p38
w.T06_06 = t6_6
local t6_7 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_7.ID = S6.id.key[1]
t6_7.C7 = S6.p7
t6_7.C23 = S6.p23
t6_7.C39 = S6.p39
w.T06_07 = t6_7
local t6_8 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_8.ID = S6.id.key[1]
t6_8.C8 = S6.p8
t6_8.C24 = S6.p24
t6_8.C40 = S6.p40
w.T06_08 = t6_8
local t6_9 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_9.ID = S6.id.key[1]
t6_9.C9 = S6.p9
t6_9.C25 = S6.p25
t6_9.C41 = S6.p41
w.T06_09 = t6_9
local t6_10 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_10.ID = S6.id.key[1]
t6_10.C10 = S6.p10
t6_10.C26 = S6.p26
t6_10.C42 = S6.p42
w.T06_10 = t6_10
local t6_11 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_11.ID = S6.id.key[1]
t6_11.C11 = S6.p11
t6_11.C27 = S6.p27
t6_11.C43 = S6.p43
w.T06_11 = t6_11
local t6_12 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_12.ID = S6.id.key[1]
t6_12.C12 = S6.p12
t6_12.C28 = S6.p28
t6_12.C44 = S6.p44
w.T06_12 = t6_12
local t6_13 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_13.ID = S6.id.key[1]
t6_13.C13 = S6.p13
t6_13.C29 = S6.p29
t6_13.C45 = S6.p45
w.T06_13 = t6_13
local t6_14 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_14.ID = S6.id.key[1]
t6_14.C14 = S6.p14
t6_14.C30 = S6.p30
t6_14.C46 = S6.p46
w.T06_14 = t6_14
local t6_15 = n.S6:materialized_as{database = "fixture", table = "RV2_WIDE"}
t6_15.ID = S6.id.key[1]
t6_15.C15 = S6.p15
t6_15.C31 = S6.p31
t6_15.C47 = S6.p47
w.T06_15 = t6_15
S6:require_storage{from = {w.T06_00, w.T06_01, w.T06_02, w.T06_03, w.T06_04, w.T06_05, w.T06_06, w.T06_07, w.T06_08, w.T06_09, w.T06_10, w.T06_11, w.T06_12, w.T06_13, w.T06_14, w.T06_15}}
n.S7 = tq.dimension{key = tq.Integer}
local S7 = n.S7:with_namespace(n)

S7:declare("p1", tq.Integer)
S7:declare("p2", tq.Integer)
S7:declare("p3", tq.Integer)
S7:declare("p4", tq.Integer)
S7:declare("p5", tq.Integer)
S7:declare("p6", tq.Integer)
S7:declare("p7", tq.Integer)
S7:declare("p8", tq.Integer)
S7:declare("p9", tq.Integer)
S7:declare("p10", tq.Integer)
S7:declare("p11", tq.Integer)
S7:declare("p12", tq.Integer)
S7:declare("p13", tq.Integer)
S7:declare("p14", tq.Integer)
S7:declare("p15", tq.Integer)
S7:declare("p16", tq.Integer)
S7:declare("p17", tq.Integer)
S7:declare("p18", tq.Integer)
S7:declare("p19", tq.Integer)
S7:declare("p20", tq.Integer)
S7:declare("p21", tq.Integer)
S7:declare("p22", tq.Integer)
S7:declare("p23", tq.Integer)
S7:declare("p24", tq.Integer)
S7:declare("p25", tq.Integer)
S7:declare("p26", tq.Integer)
S7:declare("p27", tq.Integer)
S7:declare("p28", tq.Integer)
S7:declare("p29", tq.Integer)
S7:declare("p30", tq.Integer)
S7:declare("p31", tq.Integer)
S7:declare("p32", tq.Integer)
S7:declare("p33", tq.Integer)
S7:declare("p34", tq.Integer)
S7:declare("p35", tq.Integer)
S7:declare("p36", tq.Integer)
S7:declare("p37", tq.Integer)
S7:declare("p38", tq.Integer)
S7:declare("p39", tq.Integer)
S7:declare("p40", tq.Integer)
S7:declare("p41", tq.Integer)
S7:declare("p42", tq.Integer)
S7:declare("p43", tq.Integer)
S7:declare("p44", tq.Integer)
S7:declare("p45", tq.Integer)
S7:declare("p46", tq.Integer)
S7:declare("p47", tq.Integer)
S7:declare("p48", tq.Integer)
local t7_0 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_0.ID = S7.id.key[1]
t7_0.C16 = S7.p16
t7_0.C32 = S7.p32
t7_0.C48 = S7.p48
w.T07_00 = t7_0
local t7_1 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_1.ID = S7.id.key[1]
t7_1.C1 = S7.p1
t7_1.C17 = S7.p17
t7_1.C33 = S7.p33
w.T07_01 = t7_1
local t7_2 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_2.ID = S7.id.key[1]
t7_2.C2 = S7.p2
t7_2.C18 = S7.p18
t7_2.C34 = S7.p34
w.T07_02 = t7_2
local t7_3 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_3.ID = S7.id.key[1]
t7_3.C3 = S7.p3
t7_3.C19 = S7.p19
t7_3.C35 = S7.p35
w.T07_03 = t7_3
local t7_4 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_4.ID = S7.id.key[1]
t7_4.C4 = S7.p4
t7_4.C20 = S7.p20
t7_4.C36 = S7.p36
w.T07_04 = t7_4
local t7_5 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_5.ID = S7.id.key[1]
t7_5.C5 = S7.p5
t7_5.C21 = S7.p21
t7_5.C37 = S7.p37
w.T07_05 = t7_5
local t7_6 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_6.ID = S7.id.key[1]
t7_6.C6 = S7.p6
t7_6.C22 = S7.p22
t7_6.C38 = S7.p38
w.T07_06 = t7_6
local t7_7 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_7.ID = S7.id.key[1]
t7_7.C7 = S7.p7
t7_7.C23 = S7.p23
t7_7.C39 = S7.p39
w.T07_07 = t7_7
local t7_8 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_8.ID = S7.id.key[1]
t7_8.C8 = S7.p8
t7_8.C24 = S7.p24
t7_8.C40 = S7.p40
w.T07_08 = t7_8
local t7_9 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_9.ID = S7.id.key[1]
t7_9.C9 = S7.p9
t7_9.C25 = S7.p25
t7_9.C41 = S7.p41
w.T07_09 = t7_9
local t7_10 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_10.ID = S7.id.key[1]
t7_10.C10 = S7.p10
t7_10.C26 = S7.p26
t7_10.C42 = S7.p42
w.T07_10 = t7_10
local t7_11 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_11.ID = S7.id.key[1]
t7_11.C11 = S7.p11
t7_11.C27 = S7.p27
t7_11.C43 = S7.p43
w.T07_11 = t7_11
local t7_12 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_12.ID = S7.id.key[1]
t7_12.C12 = S7.p12
t7_12.C28 = S7.p28
t7_12.C44 = S7.p44
w.T07_12 = t7_12
local t7_13 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_13.ID = S7.id.key[1]
t7_13.C13 = S7.p13
t7_13.C29 = S7.p29
t7_13.C45 = S7.p45
w.T07_13 = t7_13
local t7_14 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_14.ID = S7.id.key[1]
t7_14.C14 = S7.p14
t7_14.C30 = S7.p30
t7_14.C46 = S7.p46
w.T07_14 = t7_14
local t7_15 = n.S7:materialized_as{database = "fixture", table = "RV2_WIDE"}
t7_15.ID = S7.id.key[1]
t7_15.C15 = S7.p15
t7_15.C31 = S7.p31
t7_15.C47 = S7.p47
w.T07_15 = t7_15
S7:require_storage{from = {w.T07_00, w.T07_01, w.T07_02, w.T07_03, w.T07_04, w.T07_05, w.T07_06, w.T07_07, w.T07_08, w.T07_09, w.T07_10, w.T07_11, w.T07_12, w.T07_13, w.T07_14, w.T07_15}}
n.S8 = tq.dimension{key = tq.Integer}
local S8 = n.S8:with_namespace(n)

S8:declare("p1", tq.Integer)
S8:declare("p2", tq.Integer)
S8:declare("p3", tq.Integer)
S8:declare("p4", tq.Integer)
S8:declare("p5", tq.Integer)
S8:declare("p6", tq.Integer)
S8:declare("p7", tq.Integer)
S8:declare("p8", tq.Integer)
S8:declare("p9", tq.Integer)
S8:declare("p10", tq.Integer)
S8:declare("p11", tq.Integer)
S8:declare("p12", tq.Integer)
S8:declare("p13", tq.Integer)
S8:declare("p14", tq.Integer)
S8:declare("p15", tq.Integer)
S8:declare("p16", tq.Integer)
S8:declare("p17", tq.Integer)
S8:declare("p18", tq.Integer)
S8:declare("p19", tq.Integer)
S8:declare("p20", tq.Integer)
S8:declare("p21", tq.Integer)
S8:declare("p22", tq.Integer)
S8:declare("p23", tq.Integer)
S8:declare("p24", tq.Integer)
S8:declare("p25", tq.Integer)
S8:declare("p26", tq.Integer)
S8:declare("p27", tq.Integer)
S8:declare("p28", tq.Integer)
S8:declare("p29", tq.Integer)
S8:declare("p30", tq.Integer)
S8:declare("p31", tq.Integer)
S8:declare("p32", tq.Integer)
S8:declare("p33", tq.Integer)
S8:declare("p34", tq.Integer)
S8:declare("p35", tq.Integer)
S8:declare("p36", tq.Integer)
S8:declare("p37", tq.Integer)
S8:declare("p38", tq.Integer)
S8:declare("p39", tq.Integer)
S8:declare("p40", tq.Integer)
S8:declare("p41", tq.Integer)
S8:declare("p42", tq.Integer)
S8:declare("p43", tq.Integer)
S8:declare("p44", tq.Integer)
S8:declare("p45", tq.Integer)
S8:declare("p46", tq.Integer)
S8:declare("p47", tq.Integer)
S8:declare("p48", tq.Integer)
local t8_0 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_0.ID = S8.id.key[1]
t8_0.C16 = S8.p16
t8_0.C32 = S8.p32
t8_0.C48 = S8.p48
w.T08_00 = t8_0
local t8_1 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_1.ID = S8.id.key[1]
t8_1.C1 = S8.p1
t8_1.C17 = S8.p17
t8_1.C33 = S8.p33
w.T08_01 = t8_1
local t8_2 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_2.ID = S8.id.key[1]
t8_2.C2 = S8.p2
t8_2.C18 = S8.p18
t8_2.C34 = S8.p34
w.T08_02 = t8_2
local t8_3 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_3.ID = S8.id.key[1]
t8_3.C3 = S8.p3
t8_3.C19 = S8.p19
t8_3.C35 = S8.p35
w.T08_03 = t8_3
local t8_4 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_4.ID = S8.id.key[1]
t8_4.C4 = S8.p4
t8_4.C20 = S8.p20
t8_4.C36 = S8.p36
w.T08_04 = t8_4
local t8_5 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_5.ID = S8.id.key[1]
t8_5.C5 = S8.p5
t8_5.C21 = S8.p21
t8_5.C37 = S8.p37
w.T08_05 = t8_5
local t8_6 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_6.ID = S8.id.key[1]
t8_6.C6 = S8.p6
t8_6.C22 = S8.p22
t8_6.C38 = S8.p38
w.T08_06 = t8_6
local t8_7 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_7.ID = S8.id.key[1]
t8_7.C7 = S8.p7
t8_7.C23 = S8.p23
t8_7.C39 = S8.p39
w.T08_07 = t8_7
local t8_8 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_8.ID = S8.id.key[1]
t8_8.C8 = S8.p8
t8_8.C24 = S8.p24
t8_8.C40 = S8.p40
w.T08_08 = t8_8
local t8_9 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_9.ID = S8.id.key[1]
t8_9.C9 = S8.p9
t8_9.C25 = S8.p25
t8_9.C41 = S8.p41
w.T08_09 = t8_9
local t8_10 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_10.ID = S8.id.key[1]
t8_10.C10 = S8.p10
t8_10.C26 = S8.p26
t8_10.C42 = S8.p42
w.T08_10 = t8_10
local t8_11 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_11.ID = S8.id.key[1]
t8_11.C11 = S8.p11
t8_11.C27 = S8.p27
t8_11.C43 = S8.p43
w.T08_11 = t8_11
local t8_12 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_12.ID = S8.id.key[1]
t8_12.C12 = S8.p12
t8_12.C28 = S8.p28
t8_12.C44 = S8.p44
w.T08_12 = t8_12
local t8_13 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_13.ID = S8.id.key[1]
t8_13.C13 = S8.p13
t8_13.C29 = S8.p29
t8_13.C45 = S8.p45
w.T08_13 = t8_13
local t8_14 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_14.ID = S8.id.key[1]
t8_14.C14 = S8.p14
t8_14.C30 = S8.p30
t8_14.C46 = S8.p46
w.T08_14 = t8_14
local t8_15 = n.S8:materialized_as{database = "fixture", table = "RV2_WIDE"}
t8_15.ID = S8.id.key[1]
t8_15.C15 = S8.p15
t8_15.C31 = S8.p31
t8_15.C47 = S8.p47
w.T08_15 = t8_15
S8:require_storage{from = {w.T08_00, w.T08_01, w.T08_02, w.T08_03, w.T08_04, w.T08_05, w.T08_06, w.T08_07, w.T08_08, w.T08_09, w.T08_10, w.T08_11, w.T08_12, w.T08_13, w.T08_14, w.T08_15}}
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
o.v5_1 = D.r5.p1
o.v5_2 = D.r5.p2
o.v5_3 = D.r5.p3
o.v5_4 = D.r5.p4
o.v5_5 = D.r5.p5
o.v5_6 = D.r5.p6
o.v5_7 = D.r5.p7
o.v5_8 = D.r5.p8
o.v5_9 = D.r5.p9
o.v5_10 = D.r5.p10
o.v5_11 = D.r5.p11
o.v5_12 = D.r5.p12
o.v5_13 = D.r5.p13
o.v5_14 = D.r5.p14
o.v5_15 = D.r5.p15
o.v5_16 = D.r5.p16
o.v5_17 = D.r5.p17
o.v5_18 = D.r5.p18
o.v5_19 = D.r5.p19
o.v5_20 = D.r5.p20
o.v5_21 = D.r5.p21
o.v5_22 = D.r5.p22
o.v5_23 = D.r5.p23
o.v5_24 = D.r5.p24
o.v5_25 = D.r5.p25
o.v5_26 = D.r5.p26
o.v5_27 = D.r5.p27
o.v5_28 = D.r5.p28
o.v5_29 = D.r5.p29
o.v5_30 = D.r5.p30
o.v5_31 = D.r5.p31
o.v5_32 = D.r5.p32
o.v5_33 = D.r5.p33
o.v5_34 = D.r5.p34
o.v5_35 = D.r5.p35
o.v5_36 = D.r5.p36
o.v5_37 = D.r5.p37
o.v5_38 = D.r5.p38
o.v5_39 = D.r5.p39
o.v5_40 = D.r5.p40
o.v5_41 = D.r5.p41
o.v5_42 = D.r5.p42
o.v5_43 = D.r5.p43
o.v5_44 = D.r5.p44
o.v5_45 = D.r5.p45
o.v5_46 = D.r5.p46
o.v5_47 = D.r5.p47
o.v5_48 = D.r5.p48
o.v6_1 = D.r6.p1
o.v6_2 = D.r6.p2
o.v6_3 = D.r6.p3
o.v6_4 = D.r6.p4
o.v6_5 = D.r6.p5
o.v6_6 = D.r6.p6
o.v6_7 = D.r6.p7
o.v6_8 = D.r6.p8
o.v6_9 = D.r6.p9
o.v6_10 = D.r6.p10
o.v6_11 = D.r6.p11
o.v6_12 = D.r6.p12
o.v6_13 = D.r6.p13
o.v6_14 = D.r6.p14
o.v6_15 = D.r6.p15
o.v6_16 = D.r6.p16
o.v6_17 = D.r6.p17
o.v6_18 = D.r6.p18
o.v6_19 = D.r6.p19
o.v6_20 = D.r6.p20
o.v6_21 = D.r6.p21
o.v6_22 = D.r6.p22
o.v6_23 = D.r6.p23
o.v6_24 = D.r6.p24
o.v6_25 = D.r6.p25
o.v6_26 = D.r6.p26
o.v6_27 = D.r6.p27
o.v6_28 = D.r6.p28
o.v6_29 = D.r6.p29
o.v6_30 = D.r6.p30
o.v6_31 = D.r6.p31
o.v6_32 = D.r6.p32
o.v6_33 = D.r6.p33
o.v6_34 = D.r6.p34
o.v6_35 = D.r6.p35
o.v6_36 = D.r6.p36
o.v6_37 = D.r6.p37
o.v6_38 = D.r6.p38
o.v6_39 = D.r6.p39
o.v6_40 = D.r6.p40
o.v6_41 = D.r6.p41
o.v6_42 = D.r6.p42
o.v6_43 = D.r6.p43
o.v6_44 = D.r6.p44
o.v6_45 = D.r6.p45
o.v6_46 = D.r6.p46
o.v6_47 = D.r6.p47
o.v6_48 = D.r6.p48
o.v7_1 = D.r7.p1
o.v7_2 = D.r7.p2
o.v7_3 = D.r7.p3
o.v7_4 = D.r7.p4
o.v7_5 = D.r7.p5
o.v7_6 = D.r7.p6
o.v7_7 = D.r7.p7
o.v7_8 = D.r7.p8
o.v7_9 = D.r7.p9
o.v7_10 = D.r7.p10
o.v7_11 = D.r7.p11
o.v7_12 = D.r7.p12
o.v7_13 = D.r7.p13
o.v7_14 = D.r7.p14
o.v7_15 = D.r7.p15
o.v7_16 = D.r7.p16
o.v7_17 = D.r7.p17
o.v7_18 = D.r7.p18
o.v7_19 = D.r7.p19
o.v7_20 = D.r7.p20
o.v7_21 = D.r7.p21
o.v7_22 = D.r7.p22
o.v7_23 = D.r7.p23
o.v7_24 = D.r7.p24
o.v7_25 = D.r7.p25
o.v7_26 = D.r7.p26
o.v7_27 = D.r7.p27
o.v7_28 = D.r7.p28
o.v7_29 = D.r7.p29
o.v7_30 = D.r7.p30
o.v7_31 = D.r7.p31
o.v7_32 = D.r7.p32
o.v7_33 = D.r7.p33
o.v7_34 = D.r7.p34
o.v7_35 = D.r7.p35
o.v7_36 = D.r7.p36
o.v7_37 = D.r7.p37
o.v7_38 = D.r7.p38
o.v7_39 = D.r7.p39
o.v7_40 = D.r7.p40
o.v7_41 = D.r7.p41
o.v7_42 = D.r7.p42
o.v7_43 = D.r7.p43
o.v7_44 = D.r7.p44
o.v7_45 = D.r7.p45
o.v7_46 = D.r7.p46
o.v7_47 = D.r7.p47
o.v7_48 = D.r7.p48
o.v8_1 = D.r8.p1
o.v8_2 = D.r8.p2
o.v8_3 = D.r8.p3
o.v8_4 = D.r8.p4
o.v8_5 = D.r8.p5
o.v8_6 = D.r8.p6
o.v8_7 = D.r8.p7
o.v8_8 = D.r8.p8
o.v8_9 = D.r8.p9
o.v8_10 = D.r8.p10
o.v8_11 = D.r8.p11
o.v8_12 = D.r8.p12
o.v8_13 = D.r8.p13
o.v8_14 = D.r8.p14
o.v8_15 = D.r8.p15
o.v8_16 = D.r8.p16
o.v8_17 = D.r8.p17
o.v8_18 = D.r8.p18
o.v8_19 = D.r8.p19
o.v8_20 = D.r8.p20
o.v8_21 = D.r8.p21
o.v8_22 = D.r8.p22
o.v8_23 = D.r8.p23
o.v8_24 = D.r8.p24
o.v8_25 = D.r8.p25
o.v8_26 = D.r8.p26
o.v8_27 = D.r8.p27
o.v8_28 = D.r8.p28
o.v8_29 = D.r8.p29
o.v8_30 = D.r8.p30
o.v8_31 = D.r8.p31
o.v8_32 = D.r8.p32
o.v8_33 = D.r8.p33
o.v8_34 = D.r8.p34
o.v8_35 = D.r8.p35
o.v8_36 = D.r8.p36
o.v8_37 = D.r8.p37
o.v8_38 = D.r8.p38
o.v8_39 = D.r8.p39
o.v8_40 = D.r8.p40
o.v8_41 = D.r8.p41
o.v8_42 = D.r8.p42
o.v8_43 = D.r8.p43
o.v8_44 = D.r8.p44
o.v8_45 = D.r8.p45
o.v8_46 = D.r8.p46
o.v8_47 = D.r8.p47
o.v8_48 = D.r8.p48
return o
