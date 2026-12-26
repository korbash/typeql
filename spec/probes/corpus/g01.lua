
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")

local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.c0 = tq.tuple{a = deal.amt + 0, b = deal.tag, r = ref}
out.c1 = tq.tuple(deal.isu, tq.tuple(deal.day, 1), user.id.key[1]:inverse(deal.aid))
out.c2 = deal:case{{deal.amt:gt(2), tq.tuple(deal.amt, "x2")}, default = deal.tag}
out.c3 = (deal.amt * 3) / 7
out.c4 = tq.tuple{a = deal.amt + 4, b = deal.tag, r = ref}
out.c5 = tq.tuple(deal.isu, tq.tuple(deal.day, 5), user.id.key[1]:inverse(deal.aid))
out.c6 = deal:case{{deal.amt:gt(6), tq.tuple(deal.amt, "x6")}, default = deal.tag}
out.c7 = (deal.amt * 7) / 7
out.c8 = tq.tuple{a = deal.amt + 8, b = deal.tag, r = ref}
out.c9 = tq.tuple(deal.isu, tq.tuple(deal.day, 9), user.id.key[1]:inverse(deal.aid))
out.c10 = deal:case{{deal.amt:gt(10), tq.tuple(deal.amt, "x10")}, default = deal.tag}
out.c11 = (deal.amt * 11) / 7
out.c12 = tq.tuple{a = deal.amt + 12, b = deal.tag, r = ref}
out.c13 = tq.tuple(deal.isu, tq.tuple(deal.day, 13), user.id.key[1]:inverse(deal.aid))
out.c14 = deal:case{{deal.amt:gt(14), tq.tuple(deal.amt, "x14")}, default = deal.tag}
out.c15 = (deal.amt * 15) / 7
out.c16 = tq.tuple{a = deal.amt + 16, b = deal.tag, r = ref}
out.c17 = tq.tuple(deal.isu, tq.tuple(deal.day, 17), user.id.key[1]:inverse(deal.aid))
out.c18 = deal:case{{deal.amt:gt(18), tq.tuple(deal.amt, "x18")}, default = deal.tag}
out.c19 = (deal.amt * 19) / 7
out.c20 = tq.tuple{a = deal.amt + 20, b = deal.tag, r = ref}
out.c21 = tq.tuple(deal.isu, tq.tuple(deal.day, 21), user.id.key[1]:inverse(deal.aid))
out.c22 = deal:case{{deal.amt:gt(22), tq.tuple(deal.amt, "x22")}, default = deal.tag}
out.c23 = (deal.amt * 23) / 7
out.c24 = tq.tuple{a = deal.amt + 24, b = deal.tag, r = ref}
out.c25 = tq.tuple(deal.isu, tq.tuple(deal.day, 25), user.id.key[1]:inverse(deal.aid))
out.c26 = deal:case{{deal.amt:gt(26), tq.tuple(deal.amt, "x26")}, default = deal.tag}
out.c27 = (deal.amt * 27) / 7
out.c28 = tq.tuple{a = deal.amt + 28, b = deal.tag, r = ref}
out.c29 = tq.tuple(deal.isu, tq.tuple(deal.day, 29), user.id.key[1]:inverse(deal.aid))
out.c30 = deal:case{{deal.amt:gt(30), tq.tuple(deal.amt, "x30")}, default = deal.tag}
out.c31 = (deal.amt * 31) / 7
out.c32 = tq.tuple{a = deal.amt + 32, b = deal.tag, r = ref}
out.c33 = tq.tuple(deal.isu, tq.tuple(deal.day, 33), user.id.key[1]:inverse(deal.aid))
out.c34 = deal:case{{deal.amt:gt(34), tq.tuple(deal.amt, "x34")}, default = deal.tag}
out.c35 = (deal.amt * 35) / 7
out.c36 = tq.tuple{a = deal.amt + 36, b = deal.tag, r = ref}
out.c37 = tq.tuple(deal.isu, tq.tuple(deal.day, 37), user.id.key[1]:inverse(deal.aid))
out.c38 = deal:case{{deal.amt:gt(38), tq.tuple(deal.amt, "x38")}, default = deal.tag}
out.c39 = (deal.amt * 39) / 7
out.c40 = tq.tuple{a = deal.amt + 40, b = deal.tag, r = ref}
out.c41 = tq.tuple(deal.isu, tq.tuple(deal.day, 41), user.id.key[1]:inverse(deal.aid))
out.c42 = deal:case{{deal.amt:gt(42), tq.tuple(deal.amt, "x42")}, default = deal.tag}
out.c43 = (deal.amt * 43) / 7
out.c44 = tq.tuple{a = deal.amt + 44, b = deal.tag, r = ref}
out.c45 = tq.tuple(deal.isu, tq.tuple(deal.day, 45), user.id.key[1]:inverse(deal.aid))
out.c46 = deal:case{{deal.amt:gt(46), tq.tuple(deal.amt, "x46")}, default = deal.tag}
out.c47 = (deal.amt * 47) / 7
out.c48 = tq.tuple{a = deal.amt + 48, b = deal.tag, r = ref}
out.c49 = tq.tuple(deal.isu, tq.tuple(deal.day, 49), user.id.key[1]:inverse(deal.aid))
out.c50 = deal:case{{deal.amt:gt(50), tq.tuple(deal.amt, "x50")}, default = deal.tag}
out.c51 = (deal.amt * 51) / 7
out.c52 = tq.tuple{a = deal.amt + 52, b = deal.tag, r = ref}
out.c53 = tq.tuple(deal.isu, tq.tuple(deal.day, 53), user.id.key[1]:inverse(deal.aid))
out.c54 = deal:case{{deal.amt:gt(54), tq.tuple(deal.amt, "x54")}, default = deal.tag}
out.c55 = (deal.amt * 55) / 7
out.c56 = tq.tuple{a = deal.amt + 56, b = deal.tag, r = ref}
out.c57 = tq.tuple(deal.isu, tq.tuple(deal.day, 57), user.id.key[1]:inverse(deal.aid))
out.c58 = deal:case{{deal.amt:gt(58), tq.tuple(deal.amt, "x58")}, default = deal.tag}
out.c59 = (deal.amt * 59) / 7
out.c60 = tq.tuple{a = deal.amt + 60, b = deal.tag, r = ref}
out.c61 = tq.tuple(deal.isu, tq.tuple(deal.day, 61), user.id.key[1]:inverse(deal.aid))
out.c62 = deal:case{{deal.amt:gt(62), tq.tuple(deal.amt, "x62")}, default = deal.tag}
out.c63 = (deal.amt * 63) / 7
out.c64 = tq.tuple{a = deal.amt + 64, b = deal.tag, r = ref}
out.c65 = tq.tuple(deal.isu, tq.tuple(deal.day, 65), user.id.key[1]:inverse(deal.aid))
out.c66 = deal:case{{deal.amt:gt(66), tq.tuple(deal.amt, "x66")}, default = deal.tag}
out.c67 = (deal.amt * 67) / 7
out.c68 = tq.tuple{a = deal.amt + 68, b = deal.tag, r = ref}
out.c69 = tq.tuple(deal.isu, tq.tuple(deal.day, 69), user.id.key[1]:inverse(deal.aid))
out.c70 = deal:case{{deal.amt:gt(70), tq.tuple(deal.amt, "x70")}, default = deal.tag}
out.c71 = (deal.amt * 71) / 7
out.c72 = tq.tuple{a = deal.amt + 72, b = deal.tag, r = ref}
out.c73 = tq.tuple(deal.isu, tq.tuple(deal.day, 73), user.id.key[1]:inverse(deal.aid))
out.c74 = deal:case{{deal.amt:gt(74), tq.tuple(deal.amt, "x74")}, default = deal.tag}
out.c75 = (deal.amt * 75) / 7
out.c76 = tq.tuple{a = deal.amt + 76, b = deal.tag, r = ref}
out.c77 = tq.tuple(deal.isu, tq.tuple(deal.day, 77), user.id.key[1]:inverse(deal.aid))
out.c78 = deal:case{{deal.amt:gt(78), tq.tuple(deal.amt, "x78")}, default = deal.tag}
out.c79 = (deal.amt * 79) / 7
out.c80 = tq.tuple{a = deal.amt + 80, b = deal.tag, r = ref}
out.c81 = tq.tuple(deal.isu, tq.tuple(deal.day, 81), user.id.key[1]:inverse(deal.aid))
out.c82 = deal:case{{deal.amt:gt(82), tq.tuple(deal.amt, "x82")}, default = deal.tag}
out.c83 = (deal.amt * 83) / 7
out.c84 = tq.tuple{a = deal.amt + 84, b = deal.tag, r = ref}
out.c85 = tq.tuple(deal.isu, tq.tuple(deal.day, 85), user.id.key[1]:inverse(deal.aid))
out.c86 = deal:case{{deal.amt:gt(86), tq.tuple(deal.amt, "x86")}, default = deal.tag}
out.c87 = (deal.amt * 87) / 7
out.c88 = tq.tuple{a = deal.amt + 88, b = deal.tag, r = ref}
out.c89 = tq.tuple(deal.isu, tq.tuple(deal.day, 89), user.id.key[1]:inverse(deal.aid))
out.c90 = deal:case{{deal.amt:gt(90), tq.tuple(deal.amt, "x90")}, default = deal.tag}
out.c91 = (deal.amt * 91) / 7
out.c92 = tq.tuple{a = deal.amt + 92, b = deal.tag, r = ref}
out.c93 = tq.tuple(deal.isu, tq.tuple(deal.day, 93), user.id.key[1]:inverse(deal.aid))
out.c94 = deal:case{{deal.amt:gt(94), tq.tuple(deal.amt, "x94")}, default = deal.tag}
out.c95 = (deal.amt * 95) / 7
out.c96 = tq.tuple{a = deal.amt + 96, b = deal.tag, r = ref}
out.c97 = tq.tuple(deal.isu, tq.tuple(deal.day, 97), user.id.key[1]:inverse(deal.aid))
out.c98 = deal:case{{deal.amt:gt(98), tq.tuple(deal.amt, "x98")}, default = deal.tag}
out.c99 = (deal.amt * 99) / 7
out.c100 = tq.tuple{a = deal.amt + 100, b = deal.tag, r = ref}
out.c101 = tq.tuple(deal.isu, tq.tuple(deal.day, 101), user.id.key[1]:inverse(deal.aid))
out.c102 = deal:case{{deal.amt:gt(102), tq.tuple(deal.amt, "x102")}, default = deal.tag}
out.c103 = (deal.amt * 103) / 7
out.c104 = tq.tuple{a = deal.amt + 104, b = deal.tag, r = ref}
out.c105 = tq.tuple(deal.isu, tq.tuple(deal.day, 105), user.id.key[1]:inverse(deal.aid))
out.c106 = deal:case{{deal.amt:gt(106), tq.tuple(deal.amt, "x106")}, default = deal.tag}
out.c107 = (deal.amt * 107) / 7
out.c108 = tq.tuple{a = deal.amt + 108, b = deal.tag, r = ref}
out.c109 = tq.tuple(deal.isu, tq.tuple(deal.day, 109), user.id.key[1]:inverse(deal.aid))
out.c110 = deal:case{{deal.amt:gt(110), tq.tuple(deal.amt, "x110")}, default = deal.tag}
out.c111 = (deal.amt * 111) / 7
out.c112 = tq.tuple{a = deal.amt + 112, b = deal.tag, r = ref}
out.c113 = tq.tuple(deal.isu, tq.tuple(deal.day, 113), user.id.key[1]:inverse(deal.aid))
out.c114 = deal:case{{deal.amt:gt(114), tq.tuple(deal.amt, "x114")}, default = deal.tag}
out.c115 = (deal.amt * 115) / 7
out.c116 = tq.tuple{a = deal.amt + 116, b = deal.tag, r = ref}
out.c117 = tq.tuple(deal.isu, tq.tuple(deal.day, 117), user.id.key[1]:inverse(deal.aid))
out.c118 = deal:case{{deal.amt:gt(118), tq.tuple(deal.amt, "x118")}, default = deal.tag}
out.c119 = (deal.amt * 119) / 7
return out
