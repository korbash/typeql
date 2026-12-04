
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.c:or_(p.e)
n[2] = (p.x - p.y)
n[3] = (p.x + 2)
n[4] = n[3]:sum{by = p.g}:at(p.g)
n[5] = n[1]:coalesce(p.b)
n[6] = q:eq(J1)
n[7] = P:case{{p.b, p.b}, {p.b, n[6]}}
n[8] = p.e:coalesce(n[5])
n[9] = P:case{{p.b, n[1]}, {p.e, n[6]}}
n[10] = n[6]:or_(n[9])
n[11] = n[4]:gt(0)
n[12] = p.y:sum{by = p.g}:at(p.g)
n[13] = n[12]:gt(3)
n[14] = n[2]:eq(n[12])
n[15] = n[3]:sum{by = p.g}:at(p.g)
n[16] = n[14]:eq(n[9])
n[17] = n[10]:choose(n[16], n[7])
n[18] = n[13]:eq(n[17])
n[19] = n[12]:eq(n[12])
n[20] = n[5]:or_(n[19])
n[21] = n[19]:choose(n[9], n[20])
n[22] = P:case{{n[21], q}, {n[20], q}}
n[23] = q:coalesce(n[22], D0)
n[24] = n[16]:choose(n[4], n[15])
n[25] = n[21]:or_(n[20])
n[26] = n[15]:eq(n[15])
n[27] = P:case{{n[14], n[21]}, {n[25], n[20]}}
n[28] = n[24]:coalesce(n[12], 0)
n[29] = q2:to_month()
n[30] = (n[12] * 3)
n[31] = n[10]:choose(n[24], n[30])
n[32] = n[29]:to_month()
n[33] = n[18]:or_(n[27])
n[34] = (n[15] + n[12])
n[35] = n[34]:eq(n[24])
n[36] = P:case{{p.b, p.c}, {n[35], n[21]}, default = n[35]}
n[37] = n[26]:choose(n[25], n[36])
out.o1 = n[37]
out.o2 = n[34]
out.o3 = n[32]
out.o4 = n[20]
return out
