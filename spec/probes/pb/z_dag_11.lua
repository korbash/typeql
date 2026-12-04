
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q2:coalesce(q2, D0)
n[2] = p.x:gt(3)
n[3] = p.c:choose(p.e, n[2])
n[4] = n[2]:choose(n[3], p.b)
n[5] = p.x:gt(-1)
n[6] = P:case{{p.e, q2}, {n[2], q}}
n[7] = p.y:coalesce(p.y, 0)
n[8] = (p.x + p.x)
n[9] = P:case{{n[4], p.y}, default = p.x}
n[10] = n[3]:coalesce(n[2])
n[11] = p.b:and_(n[5])
n[12] = n[5]:choose(n[7], n[9])
n[13] = n[8]:eq(n[12])
n[14] = q2:to_month()
n[15] = n[7]:coalesce(p.y, 0)
n[16] = n[2]:coalesce(n[13])
n[17] = (n[12] * 3)
n[18] = n[4]:and_(n[5])
n[19] = (n[8] + n[12])
n[20] = n[6]:to_month()
n[21] = q2:coalesce(n[20], D0)
n[22] = n[17]:gt(-1)
n[23] = n[6]:coalesce(n[1], D0)
n[24] = P:case{{n[22], n[23]}, {n[16], n[23]}}
n[25] = n[22]:eq(n[10])
n[26] = n[13]:choose(n[25], n[16])
n[27] = n[19]:gt(2)
n[28] = P:case{{n[26], n[23]}, {n[26], n[1]}}
n[29] = n[27]:and_(n[25])
n[30] = n[29]:or_(n[27])
n[31] = n[24]:eq(J3)
n[32] = n[27]:choose(n[8], n[19])
n[33] = (n[32] - n[32])
n[34] = (n[19] * 3)
n[35] = n[30]:choose(n[24], n[20])
n[36] = n[31]:and_(n[27])
n[37] = P:case{{n[4], n[14]}, {n[36], n[35]}}
n[38] = P:case{{n[36], n[17]}, default = n[15]}
n[39] = n[36]:and_(n[36])
n[40] = n[37]:to_month()
n[41] = n[35]:eq(J2)
n[42] = n[17]:gt(1)
n[43] = (n[38] - p.x)
n[44] = n[35]:eq(J2)
n[45] = n[28]:to_month()
n[46] = n[35]:to_month()
n[47] = n[29]:eq(n[41])
n[48] = n[47]:or_(n[47])
n[49] = (n[32] - 1)
n[50] = n[48]:and_(n[48])
n[51] = n[41]:coalesce(p.b)
n[52] = P:case{{n[44], n[50]}, {n[47], n[47]}}
n[53] = n[10]:not_()
n[54] = n[27]:and_(n[30])
n[55] = n[47]:and_(n[54])
n[56] = n[46]:coalesce(n[40], D0)
n[57] = (n[43] - n[49])
n[58] = P:case{{n[25], n[51]}, {n[55], n[50]}}
n[59] = P:case{{n[53], n[56]}, {n[58], n[40]}}
n[60] = n[58]:and_(n[51])
n[61] = P:case{{n[60], n[43]}, default = n[34]}
n[62] = n[46]:to_month()
n[63] = P:case{{n[55], n[56]}, {n[53], n[40]}}
n[64] = n[6]:eq(J3)
local o = m.view(P:filter(n[26]))
o.o1 = n[64]
o.o2 = n[61]
o.o3 = n[63]
o.o4 = n[60]
return o
