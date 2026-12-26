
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
out.c120 = tq.tuple{a = deal.amt + 120, b = deal.tag, r = ref}
out.c121 = tq.tuple(deal.isu, tq.tuple(deal.day, 121), user.id.key[1]:inverse(deal.aid))
out.c122 = deal:case{{deal.amt:gt(122), tq.tuple(deal.amt, "x122")}, default = deal.tag}
out.c123 = (deal.amt * 123) / 7
out.c124 = tq.tuple{a = deal.amt + 124, b = deal.tag, r = ref}
out.c125 = tq.tuple(deal.isu, tq.tuple(deal.day, 125), user.id.key[1]:inverse(deal.aid))
out.c126 = deal:case{{deal.amt:gt(126), tq.tuple(deal.amt, "x126")}, default = deal.tag}
out.c127 = (deal.amt * 127) / 7
out.c128 = tq.tuple{a = deal.amt + 128, b = deal.tag, r = ref}
out.c129 = tq.tuple(deal.isu, tq.tuple(deal.day, 129), user.id.key[1]:inverse(deal.aid))
out.c130 = deal:case{{deal.amt:gt(130), tq.tuple(deal.amt, "x130")}, default = deal.tag}
out.c131 = (deal.amt * 131) / 7
out.c132 = tq.tuple{a = deal.amt + 132, b = deal.tag, r = ref}
out.c133 = tq.tuple(deal.isu, tq.tuple(deal.day, 133), user.id.key[1]:inverse(deal.aid))
out.c134 = deal:case{{deal.amt:gt(134), tq.tuple(deal.amt, "x134")}, default = deal.tag}
out.c135 = (deal.amt * 135) / 7
out.c136 = tq.tuple{a = deal.amt + 136, b = deal.tag, r = ref}
out.c137 = tq.tuple(deal.isu, tq.tuple(deal.day, 137), user.id.key[1]:inverse(deal.aid))
out.c138 = deal:case{{deal.amt:gt(138), tq.tuple(deal.amt, "x138")}, default = deal.tag}
out.c139 = (deal.amt * 139) / 7
out.c140 = tq.tuple{a = deal.amt + 140, b = deal.tag, r = ref}
out.c141 = tq.tuple(deal.isu, tq.tuple(deal.day, 141), user.id.key[1]:inverse(deal.aid))
out.c142 = deal:case{{deal.amt:gt(142), tq.tuple(deal.amt, "x142")}, default = deal.tag}
out.c143 = (deal.amt * 143) / 7
out.c144 = tq.tuple{a = deal.amt + 144, b = deal.tag, r = ref}
out.c145 = tq.tuple(deal.isu, tq.tuple(deal.day, 145), user.id.key[1]:inverse(deal.aid))
out.c146 = deal:case{{deal.amt:gt(146), tq.tuple(deal.amt, "x146")}, default = deal.tag}
out.c147 = (deal.amt * 147) / 7
out.c148 = tq.tuple{a = deal.amt + 148, b = deal.tag, r = ref}
out.c149 = tq.tuple(deal.isu, tq.tuple(deal.day, 149), user.id.key[1]:inverse(deal.aid))
out.c150 = deal:case{{deal.amt:gt(150), tq.tuple(deal.amt, "x150")}, default = deal.tag}
out.c151 = (deal.amt * 151) / 7
out.c152 = tq.tuple{a = deal.amt + 152, b = deal.tag, r = ref}
out.c153 = tq.tuple(deal.isu, tq.tuple(deal.day, 153), user.id.key[1]:inverse(deal.aid))
out.c154 = deal:case{{deal.amt:gt(154), tq.tuple(deal.amt, "x154")}, default = deal.tag}
out.c155 = (deal.amt * 155) / 7
out.c156 = tq.tuple{a = deal.amt + 156, b = deal.tag, r = ref}
out.c157 = tq.tuple(deal.isu, tq.tuple(deal.day, 157), user.id.key[1]:inverse(deal.aid))
out.c158 = deal:case{{deal.amt:gt(158), tq.tuple(deal.amt, "x158")}, default = deal.tag}
out.c159 = (deal.amt * 159) / 7
out.c160 = tq.tuple{a = deal.amt + 160, b = deal.tag, r = ref}
out.c161 = tq.tuple(deal.isu, tq.tuple(deal.day, 161), user.id.key[1]:inverse(deal.aid))
out.c162 = deal:case{{deal.amt:gt(162), tq.tuple(deal.amt, "x162")}, default = deal.tag}
out.c163 = (deal.amt * 163) / 7
out.c164 = tq.tuple{a = deal.amt + 164, b = deal.tag, r = ref}
out.c165 = tq.tuple(deal.isu, tq.tuple(deal.day, 165), user.id.key[1]:inverse(deal.aid))
out.c166 = deal:case{{deal.amt:gt(166), tq.tuple(deal.amt, "x166")}, default = deal.tag}
out.c167 = (deal.amt * 167) / 7
out.c168 = tq.tuple{a = deal.amt + 168, b = deal.tag, r = ref}
out.c169 = tq.tuple(deal.isu, tq.tuple(deal.day, 169), user.id.key[1]:inverse(deal.aid))
out.c170 = deal:case{{deal.amt:gt(170), tq.tuple(deal.amt, "x170")}, default = deal.tag}
out.c171 = (deal.amt * 171) / 7
out.c172 = tq.tuple{a = deal.amt + 172, b = deal.tag, r = ref}
out.c173 = tq.tuple(deal.isu, tq.tuple(deal.day, 173), user.id.key[1]:inverse(deal.aid))
out.c174 = deal:case{{deal.amt:gt(174), tq.tuple(deal.amt, "x174")}, default = deal.tag}
out.c175 = (deal.amt * 175) / 7
out.c176 = tq.tuple{a = deal.amt + 176, b = deal.tag, r = ref}
out.c177 = tq.tuple(deal.isu, tq.tuple(deal.day, 177), user.id.key[1]:inverse(deal.aid))
out.c178 = deal:case{{deal.amt:gt(178), tq.tuple(deal.amt, "x178")}, default = deal.tag}
out.c179 = (deal.amt * 179) / 7
out.c180 = tq.tuple{a = deal.amt + 180, b = deal.tag, r = ref}
out.c181 = tq.tuple(deal.isu, tq.tuple(deal.day, 181), user.id.key[1]:inverse(deal.aid))
out.c182 = deal:case{{deal.amt:gt(182), tq.tuple(deal.amt, "x182")}, default = deal.tag}
out.c183 = (deal.amt * 183) / 7
out.c184 = tq.tuple{a = deal.amt + 184, b = deal.tag, r = ref}
out.c185 = tq.tuple(deal.isu, tq.tuple(deal.day, 185), user.id.key[1]:inverse(deal.aid))
out.c186 = deal:case{{deal.amt:gt(186), tq.tuple(deal.amt, "x186")}, default = deal.tag}
out.c187 = (deal.amt * 187) / 7
out.c188 = tq.tuple{a = deal.amt + 188, b = deal.tag, r = ref}
out.c189 = tq.tuple(deal.isu, tq.tuple(deal.day, 189), user.id.key[1]:inverse(deal.aid))
out.c190 = deal:case{{deal.amt:gt(190), tq.tuple(deal.amt, "x190")}, default = deal.tag}
out.c191 = (deal.amt * 191) / 7
out.c192 = tq.tuple{a = deal.amt + 192, b = deal.tag, r = ref}
out.c193 = tq.tuple(deal.isu, tq.tuple(deal.day, 193), user.id.key[1]:inverse(deal.aid))
out.c194 = deal:case{{deal.amt:gt(194), tq.tuple(deal.amt, "x194")}, default = deal.tag}
out.c195 = (deal.amt * 195) / 7
out.c196 = tq.tuple{a = deal.amt + 196, b = deal.tag, r = ref}
out.c197 = tq.tuple(deal.isu, tq.tuple(deal.day, 197), user.id.key[1]:inverse(deal.aid))
out.c198 = deal:case{{deal.amt:gt(198), tq.tuple(deal.amt, "x198")}, default = deal.tag}
out.c199 = (deal.amt * 199) / 7
out.c200 = tq.tuple{a = deal.amt + 200, b = deal.tag, r = ref}
out.c201 = tq.tuple(deal.isu, tq.tuple(deal.day, 201), user.id.key[1]:inverse(deal.aid))
out.c202 = deal:case{{deal.amt:gt(202), tq.tuple(deal.amt, "x202")}, default = deal.tag}
out.c203 = (deal.amt * 203) / 7
out.c204 = tq.tuple{a = deal.amt + 204, b = deal.tag, r = ref}
out.c205 = tq.tuple(deal.isu, tq.tuple(deal.day, 205), user.id.key[1]:inverse(deal.aid))
out.c206 = deal:case{{deal.amt:gt(206), tq.tuple(deal.amt, "x206")}, default = deal.tag}
out.c207 = (deal.amt * 207) / 7
out.c208 = tq.tuple{a = deal.amt + 208, b = deal.tag, r = ref}
out.c209 = tq.tuple(deal.isu, tq.tuple(deal.day, 209), user.id.key[1]:inverse(deal.aid))
out.c210 = deal:case{{deal.amt:gt(210), tq.tuple(deal.amt, "x210")}, default = deal.tag}
out.c211 = (deal.amt * 211) / 7
out.c212 = tq.tuple{a = deal.amt + 212, b = deal.tag, r = ref}
out.c213 = tq.tuple(deal.isu, tq.tuple(deal.day, 213), user.id.key[1]:inverse(deal.aid))
out.c214 = deal:case{{deal.amt:gt(214), tq.tuple(deal.amt, "x214")}, default = deal.tag}
out.c215 = (deal.amt * 215) / 7
out.c216 = tq.tuple{a = deal.amt + 216, b = deal.tag, r = ref}
out.c217 = tq.tuple(deal.isu, tq.tuple(deal.day, 217), user.id.key[1]:inverse(deal.aid))
out.c218 = deal:case{{deal.amt:gt(218), tq.tuple(deal.amt, "x218")}, default = deal.tag}
out.c219 = (deal.amt * 219) / 7
out.c220 = tq.tuple{a = deal.amt + 220, b = deal.tag, r = ref}
out.c221 = tq.tuple(deal.isu, tq.tuple(deal.day, 221), user.id.key[1]:inverse(deal.aid))
out.c222 = deal:case{{deal.amt:gt(222), tq.tuple(deal.amt, "x222")}, default = deal.tag}
out.c223 = (deal.amt * 223) / 7
out.c224 = tq.tuple{a = deal.amt + 224, b = deal.tag, r = ref}
out.c225 = tq.tuple(deal.isu, tq.tuple(deal.day, 225), user.id.key[1]:inverse(deal.aid))
out.c226 = deal:case{{deal.amt:gt(226), tq.tuple(deal.amt, "x226")}, default = deal.tag}
out.c227 = (deal.amt * 227) / 7
out.c228 = tq.tuple{a = deal.amt + 228, b = deal.tag, r = ref}
out.c229 = tq.tuple(deal.isu, tq.tuple(deal.day, 229), user.id.key[1]:inverse(deal.aid))
out.c230 = deal:case{{deal.amt:gt(230), tq.tuple(deal.amt, "x230")}, default = deal.tag}
out.c231 = (deal.amt * 231) / 7
out.c232 = tq.tuple{a = deal.amt + 232, b = deal.tag, r = ref}
out.c233 = tq.tuple(deal.isu, tq.tuple(deal.day, 233), user.id.key[1]:inverse(deal.aid))
out.c234 = deal:case{{deal.amt:gt(234), tq.tuple(deal.amt, "x234")}, default = deal.tag}
out.c235 = (deal.amt * 235) / 7
out.c236 = tq.tuple{a = deal.amt + 236, b = deal.tag, r = ref}
out.c237 = tq.tuple(deal.isu, tq.tuple(deal.day, 237), user.id.key[1]:inverse(deal.aid))
out.c238 = deal:case{{deal.amt:gt(238), tq.tuple(deal.amt, "x238")}, default = deal.tag}
out.c239 = (deal.amt * 239) / 7
out.c240 = tq.tuple{a = deal.amt + 240, b = deal.tag, r = ref}
out.c241 = tq.tuple(deal.isu, tq.tuple(deal.day, 241), user.id.key[1]:inverse(deal.aid))
out.c242 = deal:case{{deal.amt:gt(242), tq.tuple(deal.amt, "x242")}, default = deal.tag}
out.c243 = (deal.amt * 243) / 7
out.c244 = tq.tuple{a = deal.amt + 244, b = deal.tag, r = ref}
out.c245 = tq.tuple(deal.isu, tq.tuple(deal.day, 245), user.id.key[1]:inverse(deal.aid))
out.c246 = deal:case{{deal.amt:gt(246), tq.tuple(deal.amt, "x246")}, default = deal.tag}
out.c247 = (deal.amt * 247) / 7
out.c248 = tq.tuple{a = deal.amt + 248, b = deal.tag, r = ref}
out.c249 = tq.tuple(deal.isu, tq.tuple(deal.day, 249), user.id.key[1]:inverse(deal.aid))
out.c250 = deal:case{{deal.amt:gt(250), tq.tuple(deal.amt, "x250")}, default = deal.tag}
out.c251 = (deal.amt * 251) / 7
out.c252 = tq.tuple{a = deal.amt + 252, b = deal.tag, r = ref}
out.c253 = tq.tuple(deal.isu, tq.tuple(deal.day, 253), user.id.key[1]:inverse(deal.aid))
out.c254 = deal:case{{deal.amt:gt(254), tq.tuple(deal.amt, "x254")}, default = deal.tag}
out.c255 = (deal.amt * 255) / 7
out.c256 = tq.tuple{a = deal.amt + 256, b = deal.tag, r = ref}
out.c257 = tq.tuple(deal.isu, tq.tuple(deal.day, 257), user.id.key[1]:inverse(deal.aid))
out.c258 = deal:case{{deal.amt:gt(258), tq.tuple(deal.amt, "x258")}, default = deal.tag}
out.c259 = (deal.amt * 259) / 7
out.c260 = tq.tuple{a = deal.amt + 260, b = deal.tag, r = ref}
out.c261 = tq.tuple(deal.isu, tq.tuple(deal.day, 261), user.id.key[1]:inverse(deal.aid))
out.c262 = deal:case{{deal.amt:gt(262), tq.tuple(deal.amt, "x262")}, default = deal.tag}
out.c263 = (deal.amt * 263) / 7
out.c264 = tq.tuple{a = deal.amt + 264, b = deal.tag, r = ref}
out.c265 = tq.tuple(deal.isu, tq.tuple(deal.day, 265), user.id.key[1]:inverse(deal.aid))
out.c266 = deal:case{{deal.amt:gt(266), tq.tuple(deal.amt, "x266")}, default = deal.tag}
out.c267 = (deal.amt * 267) / 7
out.c268 = tq.tuple{a = deal.amt + 268, b = deal.tag, r = ref}
out.c269 = tq.tuple(deal.isu, tq.tuple(deal.day, 269), user.id.key[1]:inverse(deal.aid))
out.c270 = deal:case{{deal.amt:gt(270), tq.tuple(deal.amt, "x270")}, default = deal.tag}
out.c271 = (deal.amt * 271) / 7
out.c272 = tq.tuple{a = deal.amt + 272, b = deal.tag, r = ref}
out.c273 = tq.tuple(deal.isu, tq.tuple(deal.day, 273), user.id.key[1]:inverse(deal.aid))
out.c274 = deal:case{{deal.amt:gt(274), tq.tuple(deal.amt, "x274")}, default = deal.tag}
out.c275 = (deal.amt * 275) / 7
out.c276 = tq.tuple{a = deal.amt + 276, b = deal.tag, r = ref}
out.c277 = tq.tuple(deal.isu, tq.tuple(deal.day, 277), user.id.key[1]:inverse(deal.aid))
out.c278 = deal:case{{deal.amt:gt(278), tq.tuple(deal.amt, "x278")}, default = deal.tag}
out.c279 = (deal.amt * 279) / 7
out.c280 = tq.tuple{a = deal.amt + 280, b = deal.tag, r = ref}
out.c281 = tq.tuple(deal.isu, tq.tuple(deal.day, 281), user.id.key[1]:inverse(deal.aid))
out.c282 = deal:case{{deal.amt:gt(282), tq.tuple(deal.amt, "x282")}, default = deal.tag}
out.c283 = (deal.amt * 283) / 7
out.c284 = tq.tuple{a = deal.amt + 284, b = deal.tag, r = ref}
out.c285 = tq.tuple(deal.isu, tq.tuple(deal.day, 285), user.id.key[1]:inverse(deal.aid))
out.c286 = deal:case{{deal.amt:gt(286), tq.tuple(deal.amt, "x286")}, default = deal.tag}
out.c287 = (deal.amt * 287) / 7
out.c288 = tq.tuple{a = deal.amt + 288, b = deal.tag, r = ref}
out.c289 = tq.tuple(deal.isu, tq.tuple(deal.day, 289), user.id.key[1]:inverse(deal.aid))
out.c290 = deal:case{{deal.amt:gt(290), tq.tuple(deal.amt, "x290")}, default = deal.tag}
out.c291 = (deal.amt * 291) / 7
out.c292 = tq.tuple{a = deal.amt + 292, b = deal.tag, r = ref}
out.c293 = tq.tuple(deal.isu, tq.tuple(deal.day, 293), user.id.key[1]:inverse(deal.aid))
out.c294 = deal:case{{deal.amt:gt(294), tq.tuple(deal.amt, "x294")}, default = deal.tag}
out.c295 = (deal.amt * 295) / 7
out.c296 = tq.tuple{a = deal.amt + 296, b = deal.tag, r = ref}
out.c297 = tq.tuple(deal.isu, tq.tuple(deal.day, 297), user.id.key[1]:inverse(deal.aid))
out.c298 = deal:case{{deal.amt:gt(298), tq.tuple(deal.amt, "x298")}, default = deal.tag}
out.c299 = (deal.amt * 299) / 7
out.c300 = tq.tuple{a = deal.amt + 300, b = deal.tag, r = ref}
out.c301 = tq.tuple(deal.isu, tq.tuple(deal.day, 301), user.id.key[1]:inverse(deal.aid))
out.c302 = deal:case{{deal.amt:gt(302), tq.tuple(deal.amt, "x302")}, default = deal.tag}
out.c303 = (deal.amt * 303) / 7
out.c304 = tq.tuple{a = deal.amt + 304, b = deal.tag, r = ref}
out.c305 = tq.tuple(deal.isu, tq.tuple(deal.day, 305), user.id.key[1]:inverse(deal.aid))
out.c306 = deal:case{{deal.amt:gt(306), tq.tuple(deal.amt, "x306")}, default = deal.tag}
out.c307 = (deal.amt * 307) / 7
out.c308 = tq.tuple{a = deal.amt + 308, b = deal.tag, r = ref}
out.c309 = tq.tuple(deal.isu, tq.tuple(deal.day, 309), user.id.key[1]:inverse(deal.aid))
out.c310 = deal:case{{deal.amt:gt(310), tq.tuple(deal.amt, "x310")}, default = deal.tag}
out.c311 = (deal.amt * 311) / 7
out.c312 = tq.tuple{a = deal.amt + 312, b = deal.tag, r = ref}
out.c313 = tq.tuple(deal.isu, tq.tuple(deal.day, 313), user.id.key[1]:inverse(deal.aid))
out.c314 = deal:case{{deal.amt:gt(314), tq.tuple(deal.amt, "x314")}, default = deal.tag}
out.c315 = (deal.amt * 315) / 7
out.c316 = tq.tuple{a = deal.amt + 316, b = deal.tag, r = ref}
out.c317 = tq.tuple(deal.isu, tq.tuple(deal.day, 317), user.id.key[1]:inverse(deal.aid))
out.c318 = deal:case{{deal.amt:gt(318), tq.tuple(deal.amt, "x318")}, default = deal.tag}
out.c319 = (deal.amt * 319) / 7
out.c320 = tq.tuple{a = deal.amt + 320, b = deal.tag, r = ref}
out.c321 = tq.tuple(deal.isu, tq.tuple(deal.day, 321), user.id.key[1]:inverse(deal.aid))
out.c322 = deal:case{{deal.amt:gt(322), tq.tuple(deal.amt, "x322")}, default = deal.tag}
out.c323 = (deal.amt * 323) / 7
out.c324 = tq.tuple{a = deal.amt + 324, b = deal.tag, r = ref}
out.c325 = tq.tuple(deal.isu, tq.tuple(deal.day, 325), user.id.key[1]:inverse(deal.aid))
out.c326 = deal:case{{deal.amt:gt(326), tq.tuple(deal.amt, "x326")}, default = deal.tag}
out.c327 = (deal.amt * 327) / 7
out.c328 = tq.tuple{a = deal.amt + 328, b = deal.tag, r = ref}
out.c329 = tq.tuple(deal.isu, tq.tuple(deal.day, 329), user.id.key[1]:inverse(deal.aid))
out.c330 = deal:case{{deal.amt:gt(330), tq.tuple(deal.amt, "x330")}, default = deal.tag}
out.c331 = (deal.amt * 331) / 7
out.c332 = tq.tuple{a = deal.amt + 332, b = deal.tag, r = ref}
out.c333 = tq.tuple(deal.isu, tq.tuple(deal.day, 333), user.id.key[1]:inverse(deal.aid))
out.c334 = deal:case{{deal.amt:gt(334), tq.tuple(deal.amt, "x334")}, default = deal.tag}
out.c335 = (deal.amt * 335) / 7
out.c336 = tq.tuple{a = deal.amt + 336, b = deal.tag, r = ref}
out.c337 = tq.tuple(deal.isu, tq.tuple(deal.day, 337), user.id.key[1]:inverse(deal.aid))
out.c338 = deal:case{{deal.amt:gt(338), tq.tuple(deal.amt, "x338")}, default = deal.tag}
out.c339 = (deal.amt * 339) / 7
out.c340 = tq.tuple{a = deal.amt + 340, b = deal.tag, r = ref}
out.c341 = tq.tuple(deal.isu, tq.tuple(deal.day, 341), user.id.key[1]:inverse(deal.aid))
out.c342 = deal:case{{deal.amt:gt(342), tq.tuple(deal.amt, "x342")}, default = deal.tag}
out.c343 = (deal.amt * 343) / 7
out.c344 = tq.tuple{a = deal.amt + 344, b = deal.tag, r = ref}
out.c345 = tq.tuple(deal.isu, tq.tuple(deal.day, 345), user.id.key[1]:inverse(deal.aid))
out.c346 = deal:case{{deal.amt:gt(346), tq.tuple(deal.amt, "x346")}, default = deal.tag}
out.c347 = (deal.amt * 347) / 7
out.c348 = tq.tuple{a = deal.amt + 348, b = deal.tag, r = ref}
out.c349 = tq.tuple(deal.isu, tq.tuple(deal.day, 349), user.id.key[1]:inverse(deal.aid))
out.c350 = deal:case{{deal.amt:gt(350), tq.tuple(deal.amt, "x350")}, default = deal.tag}
out.c351 = (deal.amt * 351) / 7
out.c352 = tq.tuple{a = deal.amt + 352, b = deal.tag, r = ref}
out.c353 = tq.tuple(deal.isu, tq.tuple(deal.day, 353), user.id.key[1]:inverse(deal.aid))
out.c354 = deal:case{{deal.amt:gt(354), tq.tuple(deal.amt, "x354")}, default = deal.tag}
out.c355 = (deal.amt * 355) / 7
out.c356 = tq.tuple{a = deal.amt + 356, b = deal.tag, r = ref}
out.c357 = tq.tuple(deal.isu, tq.tuple(deal.day, 357), user.id.key[1]:inverse(deal.aid))
out.c358 = deal:case{{deal.amt:gt(358), tq.tuple(deal.amt, "x358")}, default = deal.tag}
out.c359 = (deal.amt * 359) / 7
out.c360 = tq.tuple{a = deal.amt + 360, b = deal.tag, r = ref}
out.c361 = tq.tuple(deal.isu, tq.tuple(deal.day, 361), user.id.key[1]:inverse(deal.aid))
out.c362 = deal:case{{deal.amt:gt(362), tq.tuple(deal.amt, "x362")}, default = deal.tag}
out.c363 = (deal.amt * 363) / 7
out.c364 = tq.tuple{a = deal.amt + 364, b = deal.tag, r = ref}
out.c365 = tq.tuple(deal.isu, tq.tuple(deal.day, 365), user.id.key[1]:inverse(deal.aid))
out.c366 = deal:case{{deal.amt:gt(366), tq.tuple(deal.amt, "x366")}, default = deal.tag}
out.c367 = (deal.amt * 367) / 7
out.c368 = tq.tuple{a = deal.amt + 368, b = deal.tag, r = ref}
out.c369 = tq.tuple(deal.isu, tq.tuple(deal.day, 369), user.id.key[1]:inverse(deal.aid))
out.c370 = deal:case{{deal.amt:gt(370), tq.tuple(deal.amt, "x370")}, default = deal.tag}
out.c371 = (deal.amt * 371) / 7
out.c372 = tq.tuple{a = deal.amt + 372, b = deal.tag, r = ref}
out.c373 = tq.tuple(deal.isu, tq.tuple(deal.day, 373), user.id.key[1]:inverse(deal.aid))
out.c374 = deal:case{{deal.amt:gt(374), tq.tuple(deal.amt, "x374")}, default = deal.tag}
out.c375 = (deal.amt * 375) / 7
out.c376 = tq.tuple{a = deal.amt + 376, b = deal.tag, r = ref}
out.c377 = tq.tuple(deal.isu, tq.tuple(deal.day, 377), user.id.key[1]:inverse(deal.aid))
out.c378 = deal:case{{deal.amt:gt(378), tq.tuple(deal.amt, "x378")}, default = deal.tag}
out.c379 = (deal.amt * 379) / 7
out.c380 = tq.tuple{a = deal.amt + 380, b = deal.tag, r = ref}
out.c381 = tq.tuple(deal.isu, tq.tuple(deal.day, 381), user.id.key[1]:inverse(deal.aid))
out.c382 = deal:case{{deal.amt:gt(382), tq.tuple(deal.amt, "x382")}, default = deal.tag}
out.c383 = (deal.amt * 383) / 7
out.c384 = tq.tuple{a = deal.amt + 384, b = deal.tag, r = ref}
out.c385 = tq.tuple(deal.isu, tq.tuple(deal.day, 385), user.id.key[1]:inverse(deal.aid))
out.c386 = deal:case{{deal.amt:gt(386), tq.tuple(deal.amt, "x386")}, default = deal.tag}
out.c387 = (deal.amt * 387) / 7
out.c388 = tq.tuple{a = deal.amt + 388, b = deal.tag, r = ref}
out.c389 = tq.tuple(deal.isu, tq.tuple(deal.day, 389), user.id.key[1]:inverse(deal.aid))
out.c390 = deal:case{{deal.amt:gt(390), tq.tuple(deal.amt, "x390")}, default = deal.tag}
out.c391 = (deal.amt * 391) / 7
out.c392 = tq.tuple{a = deal.amt + 392, b = deal.tag, r = ref}
out.c393 = tq.tuple(deal.isu, tq.tuple(deal.day, 393), user.id.key[1]:inverse(deal.aid))
out.c394 = deal:case{{deal.amt:gt(394), tq.tuple(deal.amt, "x394")}, default = deal.tag}
out.c395 = (deal.amt * 395) / 7
out.c396 = tq.tuple{a = deal.amt + 396, b = deal.tag, r = ref}
out.c397 = tq.tuple(deal.isu, tq.tuple(deal.day, 397), user.id.key[1]:inverse(deal.aid))
out.c398 = deal:case{{deal.amt:gt(398), tq.tuple(deal.amt, "x398")}, default = deal.tag}
out.c399 = (deal.amt * 399) / 7
return out
