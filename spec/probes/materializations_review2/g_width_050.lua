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
S:declare("p9", tq.Integer)
S:declare("p10", tq.Integer)
S:declare("p11", tq.Integer)
S:declare("p12", tq.Integer)
S:declare("p13", tq.Integer)
S:declare("p14", tq.Integer)
S:declare("p15", tq.Integer)
S:declare("p16", tq.Integer)
S:declare("p17", tq.Integer)
S:declare("p18", tq.Integer)
S:declare("p19", tq.Integer)
S:declare("p20", tq.Integer)
S:declare("p21", tq.Integer)
S:declare("p22", tq.Integer)
S:declare("p23", tq.Integer)
S:declare("p24", tq.Integer)
S:declare("p25", tq.Integer)
S:declare("p26", tq.Integer)
S:declare("p27", tq.Integer)
S:declare("p28", tq.Integer)
S:declare("p29", tq.Integer)
S:declare("p30", tq.Integer)
S:declare("p31", tq.Integer)
S:declare("p32", tq.Integer)
S:declare("p33", tq.Integer)
S:declare("p34", tq.Integer)
S:declare("p35", tq.Integer)
S:declare("p36", tq.Integer)
S:declare("p37", tq.Integer)
S:declare("p38", tq.Integer)
S:declare("p39", tq.Integer)
S:declare("p40", tq.Integer)
S:declare("p41", tq.Integer)
S:declare("p42", tq.Integer)
S:declare("p43", tq.Integer)
S:declare("p44", tq.Integer)
S:declare("p45", tq.Integer)
S:declare("p46", tq.Integer)
S:declare("p47", tq.Integer)
S:declare("p48", tq.Integer)
S:declare("p49", tq.Integer)
S:declare("p50", tq.Integer)
local t0 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t0.ID = S.id.key[1]
t0.C1 = S.p1
t0.C2 = S.p2
t0.C3 = S.p3
t0.C4 = S.p4
t0.C5 = S.p5
t0.C6 = S.p6
t0.C7 = S.p7
t0.C8 = S.p8
t0.C9 = S.p9
t0.C10 = S.p10
t0.C11 = S.p11
t0.C12 = S.p12
t0.C13 = S.p13
t0.C14 = S.p14
t0.C15 = S.p15
t0.C16 = S.p16
t0.C17 = S.p17
t0.C18 = S.p18
t0.C19 = S.p19
t0.C20 = S.p20
t0.C21 = S.p21
t0.C22 = S.p22
t0.C23 = S.p23
t0.C24 = S.p24
t0.C25 = S.p25
t0.C26 = S.p26
t0.C27 = S.p27
t0.C28 = S.p28
t0.C29 = S.p29
t0.C30 = S.p30
t0.C31 = S.p31
t0.C32 = S.p32
t0.C33 = S.p33
t0.C34 = S.p34
t0.C35 = S.p35
t0.C36 = S.p36
t0.C37 = S.p37
t0.C38 = S.p38
t0.C39 = S.p39
t0.C40 = S.p40
t0.C41 = S.p41
t0.C42 = S.p42
t0.C43 = S.p43
t0.C44 = S.p44
t0.C45 = S.p45
t0.C46 = S.p46
t0.C47 = S.p47
t0.C48 = S.p48
t0.C49 = S.p49
t0.C50 = S.p50
w.T01 = t0
local t1 = n.S:materialized_as{database = "fixture", table = "RV2_WIDE"}
t1.ID = S.id.key[1]
t1.C1 = S.p1
t1.C2 = S.p2
t1.C3 = S.p3
t1.C4 = S.p4
t1.C5 = S.p5
t1.C6 = S.p6
t1.C7 = S.p7
t1.C8 = S.p8
t1.C9 = S.p9
t1.C10 = S.p10
t1.C11 = S.p11
t1.C12 = S.p12
t1.C13 = S.p13
t1.C14 = S.p14
t1.C15 = S.p15
t1.C16 = S.p16
t1.C17 = S.p17
t1.C18 = S.p18
t1.C19 = S.p19
t1.C20 = S.p20
t1.C21 = S.p21
t1.C22 = S.p22
t1.C23 = S.p23
t1.C24 = S.p24
t1.C25 = S.p25
t1.C26 = S.p26
t1.C27 = S.p27
t1.C28 = S.p28
t1.C29 = S.p29
t1.C30 = S.p30
t1.C31 = S.p31
t1.C32 = S.p32
t1.C33 = S.p33
t1.C34 = S.p34
t1.C35 = S.p35
t1.C36 = S.p36
t1.C37 = S.p37
t1.C38 = S.p38
t1.C39 = S.p39
t1.C40 = S.p40
t1.C41 = S.p41
t1.C42 = S.p42
t1.C43 = S.p43
t1.C44 = S.p44
t1.C45 = S.p45
t1.C46 = S.p46
t1.C47 = S.p47
t1.C48 = S.p48
t1.C49 = S.p49
t1.C50 = S.p50
w.T02 = t1
S:require_storage{from = {w.T01, w.T02}}
-- Two tables storing all 50 properties: one read.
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
o.p9 = S.p9
o.p10 = S.p10
o.p11 = S.p11
o.p12 = S.p12
o.p13 = S.p13
o.p14 = S.p14
o.p15 = S.p15
o.p16 = S.p16
o.p17 = S.p17
o.p18 = S.p18
o.p19 = S.p19
o.p20 = S.p20
o.p21 = S.p21
o.p22 = S.p22
o.p23 = S.p23
o.p24 = S.p24
o.p25 = S.p25
o.p26 = S.p26
o.p27 = S.p27
o.p28 = S.p28
o.p29 = S.p29
o.p30 = S.p30
o.p31 = S.p31
o.p32 = S.p32
o.p33 = S.p33
o.p34 = S.p34
o.p35 = S.p35
o.p36 = S.p36
o.p37 = S.p37
o.p38 = S.p38
o.p39 = S.p39
o.p40 = S.p40
o.p41 = S.p41
o.p42 = S.p42
o.p43 = S.p43
o.p44 = S.p44
o.p45 = S.p45
o.p46 = S.p46
o.p47 = S.p47
o.p48 = S.p48
o.p49 = S.p49
o.p50 = S.p50
return o
