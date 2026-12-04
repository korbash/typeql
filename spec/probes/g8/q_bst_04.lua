
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.e:not_()
n[2] = q2:to_month()
n[3] = p.c:and_(p.c)
n[4] = P:case{{n[1], n[3]}, {n[1], n[3]}}
n[5] = P:case{{n[4], n[3]}, {p.c, n[3]}, default = p.e}
n[6] = n[5]:choose(p.y, p.x)
n[7] = p.b:or_(n[5])
n[8] = n[4]:choose(q, q)
n[9] = p.x:coalesce(p.x, 0)
n[10] = P:case{{n[1], n[4]}, {n[7], p.c}, default = n[7]}
n[11] = P:case{{n[4], q}, {n[10], n[2]}}
n[12] = n[1]:and_(n[5])
n[13] = n[12]:and_(p.c)
n[14] = n[5]:not_()
n[15] = n[14]:eq(n[10])
n[16] = n[14]:choose(n[6], n[6])
n[17] = n[9]:sum{by = p.g}:at(p.g)
n[18] = p.x:gt(-1)
n[19] = n[8]:coalesce(q, D0)
n[20] = n[13]:and_(n[14])
n[21] = n[17]:gt(-1)
n[22] = n[18]:not_()
n[23] = n[2]:to_month()
n[24] = (p.y * 3)
n[25] = n[18]:not_()
n[26] = P:case{{n[20], n[23]}, {n[22], n[11]}}
n[27] = p.c:coalesce(n[25])
n[28] = n[27]:or_(n[27])
n[29] = n[20]:coalesce(n[28])
n[30] = n[19]:to_month()
n[31] = P:case{{n[29], n[23]}, {n[21], n[30]}}
n[32] = n[27]:choose(n[27], n[21])
n[33] = n[24]:sum{by = p.g}:at(p.g)
n[34] = n[25]:choose(n[31], n[31])
n[35] = n[32]:eq(n[20])
n[36] = n[27]:eq(n[35])
n[37] = P:case{{n[20], n[34]}}:max{by = p.g}:at(p.g)
n[38] = n[30]:eq(J3)
n[39] = n[24]:sum{by = p.g}:at(p.g)
n[40] = n[28]:choose(n[30], n[30])
n[41] = n[29]:not_()
n[42] = n[35]:choose(n[31], n[26])
n[43] = (n[33] - n[17])
n[44] = n[34]:to_month()
out.o1 = n[41]
out.o2 = n[43]
out.o3 = n[44]
out.o4 = n[10]
return out
