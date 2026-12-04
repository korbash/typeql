
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.y:eq(p.y)
n[2] = p.x:eq(p.y)
n[3] = (p.x * 2)
n[4] = P:case{{p.e, q}, {n[1], q}}
n[5] = n[1]:and_(p.e)
n[6] = p.x:eq(p.y)
n[7] = P:case{{p.c, n[6]}, {p.c, n[2]}}
n[8] = P:case{{p.e, n[1]}, {n[7], n[7]}, default = n[7]}
n[9] = p.y:coalesce(n[3], 0)
n[10] = n[8]:or_(n[1])
n[11] = n[8]:and_(n[8])
n[12] = n[11]:or_(n[11])
n[13] = (n[3] * 2)
n[14] = n[9]:gt(2)
n[15] = p.e:choose(q, q2)
n[16] = P:case{{n[14], n[15]}, {n[8], n[15]}}
n[17] = n[16]:eq(J2)
n[18] = n[12]:choose(n[14], p.b)
n[19] = n[8]:coalesce(n[18])
n[20] = n[16]:to_month()
n[21] = (n[9] - 2)
n[22] = n[17]:choose(n[16], n[20])
n[23] = n[12]:choose(n[13], n[21])
n[24] = n[19]:eq(n[17])
n[25] = q2:to_month()
n[26] = (n[21] - 3)
n[27] = n[24]:and_(n[7])
n[28] = p.c:or_(n[27])
n[29] = P:case{{n[24], n[19]}, {n[27], p.c}, default = n[18]}
n[30] = n[23]:gt(-1)
n[31] = n[24]:choose(n[21], n[26])
n[32] = n[28]:eq(n[28])
n[33] = n[31]:gt(-2)
n[34] = n[29]:choose(n[31], n[31])
n[35] = (n[34] + 2)
n[36] = n[18]:and_(n[33])
n[37] = n[36]:coalesce(n[11])
n[38] = n[25]:to_month()
n[39] = n[30]:and_(n[1])
n[40] = (n[9] * 3)
n[41] = P:case{{n[39], n[25]}, {n[36], n[38]}}
n[42] = n[41]:coalesce(n[25], D0)
n[43] = n[37]:choose(n[25], n[41])
n[44] = n[16]:coalesce(n[43], D0)
n[45] = n[23]:coalesce(n[35], 0)
n[46] = P:case{{n[32], n[41]}, {n[37], n[44]}}
n[47] = n[38]:coalesce(q2, D0)
n[48] = n[23]:gt(0)
n[49] = n[30]:or_(n[32])
n[50] = P:case{{n[29], n[47]}, {n[48], n[25]}}
n[51] = n[31]:gt(4)
n[52] = n[40]:gt(4)
n[53] = n[45]:gt(2)
n[54] = n[16]:to_month()
n[55] = P:case{{n[53], n[47]}, {n[17], n[43]}}
n[56] = P:case{{n[51], n[11]}, {n[49], n[53]}}
out.o1 = n[56]
out.o2 = n[45]
out.o3 = n[55]
out.o4 = n[10]
return out
