
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.x:coalesce(p.x, 0)
n[2] = p.e:or_(p.c)
n[3] = q:to_month()
n[4] = q2:coalesce(q2, D0)
n[5] = P:case{{p.c, n[3]}, {n[2], n[4]}}
n[6] = n[2]:or_(n[2])
n[7] = p.e:and_(p.e)
n[8] = n[7]:choose(n[5], n[4])
n[9] = n[6]:and_(p.e)
n[10] = (p.x * 3)
n[11] = n[4]:eq(J1)
n[12] = p.e:choose(n[1], n[10])
n[13] = n[12]:coalesce(n[12], 0)
n[14] = n[2]:choose(p.y, n[12])
n[15] = n[5]:coalesce(n[3], D0)
n[16] = p.e:not_()
n[17] = P:case{{p.e, q2}, {n[11], n[15]}}
n[18] = n[1]:eq(n[14])
n[19] = n[14]:coalesce(n[14], 0)
n[20] = (n[19] * 3)
n[21] = n[14]:eq(n[14])
n[22] = n[11]:coalesce(n[2])
n[23] = n[3]:to_month()
n[24] = n[18]:choose(n[5], n[4])
n[25] = n[12]:gt(-1)
n[26] = n[16]:choose(n[24], q2)
n[27] = n[21]:choose(n[4], n[17])
n[28] = n[20]:gt(-2)
n[29] = n[28]:eq(n[18])
n[30] = p.e:choose(n[23], n[27])
n[31] = (n[13] + n[14])
n[32] = (n[31] - n[14])
n[33] = n[21]:choose(n[29], n[28])
n[34] = n[33]:coalesce(n[33])
n[35] = n[32]:coalesce(n[31], 0)
n[36] = n[33]:choose(n[34], n[22])
n[37] = (n[14] * 3)
n[38] = n[36]:not_()
n[39] = n[3]:eq(J2)
n[40] = n[18]:choose(n[32], n[20])
n[41] = n[39]:choose(n[30], q)
n[42] = n[32]:coalesce(n[37], 0)
n[43] = n[39]:choose(n[41], n[41])
n[44] = p.c:not_()
n[45] = q2:to_month()
n[46] = n[15]:eq(J1)
n[47] = (n[32] - n[31])
n[48] = n[24]:to_month()
out.o1 = n[46]
out.o2 = n[47]
out.o3 = n[48]
out.o4 = n[29]
return out
