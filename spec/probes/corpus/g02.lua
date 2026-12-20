
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")

local out = User:with_namespace(O)
out.identifier = user.id.key[1]
local k0 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s0 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 0
local k1 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s1 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 1
local k2 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s2 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 2
local k3 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s3 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 3
local k4 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s4 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 4
local k5 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s5 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 5
local k6 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s6 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 6
local k7 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s7 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 7
local k8 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s8 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 8
local k9 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s9 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 9
local k10 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s10 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 10
local k11 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s11 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 11
local k12 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s12 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 12
local k13 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s13 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 13
local k14 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s14 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 14
local k15 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s15 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 15
local k16 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s16 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 16
local k17 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s17 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 17
local k18 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s18 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 18
local k19 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s19 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 19
local k20 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s20 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 20
local k21 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s21 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 21
local k22 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s22 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 22
local k23 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s23 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 23
local k24 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s24 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 24
local k25 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s25 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 25
local k26 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s26 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 26
local k27 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s27 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 27
local k28 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s28 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 28
local k29 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s29 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 29
local k30 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s30 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 30
local k31 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s31 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 31
local k32 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s32 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 32
local k33 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s33 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 33
local k34 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s34 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 34
local k35 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s35 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 35
local k36 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s36 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 36
local k37 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s37 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 37
local k38 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s38 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 38
local k39 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s39 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 39
local k40 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s40 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 40
local k41 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s41 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 41
local k42 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s42 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 42
local k43 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s43 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 43
local k44 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s44 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 44
local k45 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s45 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 45
local k46 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s46 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 46
local k47 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s47 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 47
local k48 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s48 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 48
local k49 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s49 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 49
local k50 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s50 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 50
local k51 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s51 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 51
local k52 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s52 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 52
local k53 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s53 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 53
local k54 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s54 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 54
local k55 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s55 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 55
local k56 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(0))
out.s56 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 56
local k57 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(1))
out.s57 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 57
local k58 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(2))
out.s58 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 58
local k59 = tq.tuple(user.id.key[1]:inverse(deal.aid), deal.day:gt(3))
out.s59 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)} + 59
local I = k0:image{"u","g"}
I.m0 = deal.amt:max{by = k0}
I.m1 = deal.amt:max{by = k1}
I.m2 = deal.amt:max{by = k2}
I.m3 = deal.amt:max{by = k3}
I.m4 = deal.amt:max{by = k4}
I.m5 = deal.amt:max{by = k5}
I.m6 = deal.amt:max{by = k6}
I.m7 = deal.amt:max{by = k7}
I.m8 = deal.amt:max{by = k8}
I.m9 = deal.amt:max{by = k9}
I.m10 = deal.amt:max{by = k10}
I.m11 = deal.amt:max{by = k11}
I.m12 = deal.amt:max{by = k12}
I.m13 = deal.amt:max{by = k13}
I.m14 = deal.amt:max{by = k14}
I.m15 = deal.amt:max{by = k15}
I.m16 = deal.amt:max{by = k16}
I.m17 = deal.amt:max{by = k17}
I.m18 = deal.amt:max{by = k18}
I.m19 = deal.amt:max{by = k19}
I.m20 = deal.amt:max{by = k20}
I.m21 = deal.amt:max{by = k21}
I.m22 = deal.amt:max{by = k22}
I.m23 = deal.amt:max{by = k23}
I.m24 = deal.amt:max{by = k24}
I.m25 = deal.amt:max{by = k25}
I.m26 = deal.amt:max{by = k26}
I.m27 = deal.amt:max{by = k27}
I.m28 = deal.amt:max{by = k28}
I.m29 = deal.amt:max{by = k29}
I.m30 = deal.amt:max{by = k30}
I.m31 = deal.amt:max{by = k31}
I.m32 = deal.amt:max{by = k32}
I.m33 = deal.amt:max{by = k33}
I.m34 = deal.amt:max{by = k34}
I.m35 = deal.amt:max{by = k35}
I.m36 = deal.amt:max{by = k36}
I.m37 = deal.amt:max{by = k37}
I.m38 = deal.amt:max{by = k38}
I.m39 = deal.amt:max{by = k39}
return out
