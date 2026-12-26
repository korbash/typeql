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
S:declare("p51", tq.Integer)
S:declare("p52", tq.Integer)
S:declare("p53", tq.Integer)
S:declare("p54", tq.Integer)
S:declare("p55", tq.Integer)
S:declare("p56", tq.Integer)
S:declare("p57", tq.Integer)
S:declare("p58", tq.Integer)
S:declare("p59", tq.Integer)
S:declare("p60", tq.Integer)
S:declare("p61", tq.Integer)
S:declare("p62", tq.Integer)
S:declare("p63", tq.Integer)
S:declare("p64", tq.Integer)
S:declare("p65", tq.Integer)
S:declare("p66", tq.Integer)
S:declare("p67", tq.Integer)
S:declare("p68", tq.Integer)
S:declare("p69", tq.Integer)
S:declare("p70", tq.Integer)
S:declare("p71", tq.Integer)
S:declare("p72", tq.Integer)
S:declare("p73", tq.Integer)
S:declare("p74", tq.Integer)
S:declare("p75", tq.Integer)
S:declare("p76", tq.Integer)
S:declare("p77", tq.Integer)
S:declare("p78", tq.Integer)
S:declare("p79", tq.Integer)
S:declare("p80", tq.Integer)
S:declare("p81", tq.Integer)
S:declare("p82", tq.Integer)
S:declare("p83", tq.Integer)
S:declare("p84", tq.Integer)
S:declare("p85", tq.Integer)
S:declare("p86", tq.Integer)
S:declare("p87", tq.Integer)
S:declare("p88", tq.Integer)
S:declare("p89", tq.Integer)
S:declare("p90", tq.Integer)
S:declare("p91", tq.Integer)
S:declare("p92", tq.Integer)
S:declare("p93", tq.Integer)
S:declare("p94", tq.Integer)
S:declare("p95", tq.Integer)
S:declare("p96", tq.Integer)
S:declare("p97", tq.Integer)
S:declare("p98", tq.Integer)
S:declare("p99", tq.Integer)
S:declare("p100", tq.Integer)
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
t0.C51 = S.p51
t0.C52 = S.p52
t0.C53 = S.p53
t0.C54 = S.p54
t0.C55 = S.p55
t0.C56 = S.p56
t0.C57 = S.p57
t0.C58 = S.p58
t0.C59 = S.p59
t0.C60 = S.p60
t0.C61 = S.p61
t0.C62 = S.p62
t0.C63 = S.p63
t0.C64 = S.p64
t0.C65 = S.p65
t0.C66 = S.p66
t0.C67 = S.p67
t0.C68 = S.p68
t0.C69 = S.p69
t0.C70 = S.p70
t0.C71 = S.p71
t0.C72 = S.p72
t0.C73 = S.p73
t0.C74 = S.p74
t0.C75 = S.p75
t0.C76 = S.p76
t0.C77 = S.p77
t0.C78 = S.p78
t0.C79 = S.p79
t0.C80 = S.p80
t0.C81 = S.p81
t0.C82 = S.p82
t0.C83 = S.p83
t0.C84 = S.p84
t0.C85 = S.p85
t0.C86 = S.p86
t0.C87 = S.p87
t0.C88 = S.p88
t0.C89 = S.p89
t0.C90 = S.p90
t0.C91 = S.p91
t0.C92 = S.p92
t0.C93 = S.p93
t0.C94 = S.p94
t0.C95 = S.p95
t0.C96 = S.p96
t0.C97 = S.p97
t0.C98 = S.p98
t0.C99 = S.p99
t0.C100 = S.p100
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
t1.C51 = S.p51
t1.C52 = S.p52
t1.C53 = S.p53
t1.C54 = S.p54
t1.C55 = S.p55
t1.C56 = S.p56
t1.C57 = S.p57
t1.C58 = S.p58
t1.C59 = S.p59
t1.C60 = S.p60
t1.C61 = S.p61
t1.C62 = S.p62
t1.C63 = S.p63
t1.C64 = S.p64
t1.C65 = S.p65
t1.C66 = S.p66
t1.C67 = S.p67
t1.C68 = S.p68
t1.C69 = S.p69
t1.C70 = S.p70
t1.C71 = S.p71
t1.C72 = S.p72
t1.C73 = S.p73
t1.C74 = S.p74
t1.C75 = S.p75
t1.C76 = S.p76
t1.C77 = S.p77
t1.C78 = S.p78
t1.C79 = S.p79
t1.C80 = S.p80
t1.C81 = S.p81
t1.C82 = S.p82
t1.C83 = S.p83
t1.C84 = S.p84
t1.C85 = S.p85
t1.C86 = S.p86
t1.C87 = S.p87
t1.C88 = S.p88
t1.C89 = S.p89
t1.C90 = S.p90
t1.C91 = S.p91
t1.C92 = S.p92
t1.C93 = S.p93
t1.C94 = S.p94
t1.C95 = S.p95
t1.C96 = S.p96
t1.C97 = S.p97
t1.C98 = S.p98
t1.C99 = S.p99
t1.C100 = S.p100
w.T02 = t1
S:require_storage{from = {w.T01, w.T02}}
-- Two tables storing all 100 properties: one read.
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
o.p51 = S.p51
o.p52 = S.p52
o.p53 = S.p53
o.p54 = S.p54
o.p55 = S.p55
o.p56 = S.p56
o.p57 = S.p57
o.p58 = S.p58
o.p59 = S.p59
o.p60 = S.p60
o.p61 = S.p61
o.p62 = S.p62
o.p63 = S.p63
o.p64 = S.p64
o.p65 = S.p65
o.p66 = S.p66
o.p67 = S.p67
o.p68 = S.p68
o.p69 = S.p69
o.p70 = S.p70
o.p71 = S.p71
o.p72 = S.p72
o.p73 = S.p73
o.p74 = S.p74
o.p75 = S.p75
o.p76 = S.p76
o.p77 = S.p77
o.p78 = S.p78
o.p79 = S.p79
o.p80 = S.p80
o.p81 = S.p81
o.p82 = S.p82
o.p83 = S.p83
o.p84 = S.p84
o.p85 = S.p85
o.p86 = S.p86
o.p87 = S.p87
o.p88 = S.p88
o.p89 = S.p89
o.p90 = S.p90
o.p91 = S.p91
o.p92 = S.p92
o.p93 = S.p93
o.p94 = S.p94
o.p95 = S.p95
o.p96 = S.p96
o.p97 = S.p97
o.p98 = S.p98
o.p99 = S.p99
o.p100 = S.p100
return o
