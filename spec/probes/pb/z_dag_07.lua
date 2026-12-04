
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:choose(q2, q)
n[2] = p.b:choose(n[1], n[1])
n[3] = P:case{{p.e, p.e}, {p.e, p.b}, default = p.b}
n[4] = p.e:choose(p.y, p.y)
n[5] = P:case{{n[3], n[1]}, {p.e, n[1]}}
n[6] = P:case{{p.e, n[1]}, {p.c, q2}}
n[7] = P:case{{n[3], n[6]}, {n[3], n[1]}}
n[8] = p.c:choose(n[7], n[6])
n[9] = n[8]:eq(J1)
n[10] = P:case{{p.e, p.x}, default = p.x}
n[11] = n[9]:and_(p.e)
n[12] = (n[4] + n[10])
n[13] = n[12]:eq(p.x)
n[14] = n[13]:not_()
n[15] = (n[4] - 3)
n[16] = n[3]:not_()
n[17] = n[16]:coalesce(n[14])
n[18] = n[7]:eq(J3)
n[19] = p.y:gt(-1)
n[20] = n[19]:or_(n[13])
n[21] = (n[10] - 2)
n[22] = P:case{{n[13], n[1]}, {n[20], n[7]}}
n[23] = (p.x - 1)
n[24] = P:case{{n[20], n[17]}, {n[3], n[20]}}
n[25] = (n[23] * 2)
n[26] = n[8]:eq(J1)
n[27] = n[10]:gt(-2)
n[28] = P:case{{p.c, n[26]}, {n[26], n[27]}, default = n[26]}
n[29] = n[22]:coalesce(n[22], D0)
n[30] = (n[12] - n[23])
n[31] = n[28]:coalesce(n[28])
n[32] = n[29]:coalesce(n[29], D0)
n[33] = n[31]:choose(n[18], n[28])
n[34] = p.b:or_(n[16])
n[35] = q:to_month()
n[36] = n[7]:coalesce(n[22], D0)
n[37] = n[26]:coalesce(n[34])
n[38] = n[36]:coalesce(n[32], D0)
n[39] = P:case{{n[37], n[32]}, {n[33], n[38]}}
n[40] = n[36]:to_month()
n[41] = n[30]:gt(0)
n[42] = n[38]:to_month()
n[43] = n[1]:eq(J3)
n[44] = n[41]:choose(n[40], n[40])
n[45] = (n[30] + p.x)
n[46] = n[44]:coalesce(n[5], D0)
n[47] = (n[23] + p.x)
n[48] = (n[21] + 2)
n[49] = P:case{{n[43], n[4]}, default = n[23]}
n[50] = n[32]:eq(J2)
n[51] = p.c:not_()
n[52] = n[44]:eq(J2)
n[53] = n[25]:eq(n[49])
n[54] = P:case{{n[53], n[40]}, {n[50], n[44]}}
n[55] = n[52]:choose(n[48], n[45])
n[56] = n[51]:choose(n[55], n[49])
n[57] = n[53]:choose(n[41], n[52])
n[58] = n[44]:to_month()
n[59] = n[44]:eq(J2)
n[60] = (n[25] * 2)
n[61] = n[22]:eq(J1)
n[62] = P:case{{n[59], n[57]}, {n[61], n[51]}, default = n[59]}
n[63] = n[3]:or_(n[62])
n[64] = n[62]:choose(n[60], n[60])
local o = m.view(P:filter(n[63]))
o.o1 = n[63]
o.o2 = n[64]
o.o3 = n[58]
o.o4 = n[51]
return o
