
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:choose(q2, q2)
n[2] = q2:coalesce(n[1], D0)
n[3] = (p.y + 3)
n[4] = n[2]:to_month()
n[5] = (n[3] * 2)
n[6] = P:case{{p.b, p.c}, {p.c, p.e}}
n[7] = n[6]:and_(p.c)
n[8] = P:case{{n[7], n[5]}, default = p.x}
n[9] = p.e:choose(n[4], q)
n[10] = n[9]:to_month()
n[11] = n[7]:or_(n[6])
n[12] = n[11]:choose(n[3], n[8])
n[13] = n[11]:or_(p.c)
n[14] = (n[12] * 3)
n[15] = (n[14] + n[14])
n[16] = p.e:choose(n[5], p.y)
n[17] = p.c:coalesce(n[6])
n[18] = n[6]:choose(n[1], n[9])
n[19] = n[16]:eq(n[12])
n[20] = n[10]:to_month()
n[21] = P:case{{n[19], n[20]}, {p.b, n[20]}}
n[22] = n[17]:or_(n[19])
n[23] = n[21]:coalesce(n[21], D0)
n[24] = n[14]:coalesce(n[14], 0)
n[25] = n[19]:choose(n[12], n[5])
n[26] = n[12]:coalesce(n[25], 0)
n[27] = n[16]:coalesce(n[26], 0)
n[28] = P:case{{p.b, n[10]}, {p.c, n[9]}}
n[29] = n[20]:to_month()
n[30] = P:case{{n[22], n[25]}, default = n[5]}
n[31] = (n[16] * 3)
n[32] = n[7]:choose(n[31], n[31])
n[33] = n[29]:eq(J1)
n[34] = P:case{{n[33], n[15]}, default = n[32]}
n[35] = n[33]:eq(n[22])
n[36] = n[13]:choose(n[26], n[34])
n[37] = n[17]:and_(n[33])
n[38] = n[3]:gt(3)
n[39] = P:case{{n[6], n[21]}, {n[13], n[29]}}
n[40] = n[38]:choose(n[20], n[23])
n[41] = n[22]:choose(n[40], n[39])
n[42] = n[38]:or_(p.e)
n[43] = P:case{{n[33], n[40]}, {n[38], n[28]}}
n[44] = n[43]:eq(J1)
n[45] = n[18]:coalesce(n[41], D0)
n[46] = P:case{{n[44], n[42]}, {n[38], n[44]}}
n[47] = n[32]:eq(n[15])
n[48] = (n[34] * 2)
out.o1 = n[47]
out.o2 = n[48]
out.o3 = n[45]
out.o4 = n[19]
return out
