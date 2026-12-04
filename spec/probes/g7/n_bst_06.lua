
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:coalesce(p.e)
n[2] = p.e:choose(n[1], p.b)
n[3] = P:case{{n[2], p.y}, default = p.y}
n[4] = p.c:choose(q, q2)
n[5] = P:case{{n[2], n[2]}, {p.b, n[2]}, default = n[2]}
n[6] = P:case{{n[2], n[2]}, {p.c, n[2]}}
n[7] = n[5]:choose(p.y, p.x)
n[8] = q:to_month()
n[9] = n[7]:gt(2)
n[10] = p.e:and_(n[6])
n[11] = (p.x - p.x)
n[12] = n[9]:not_()
n[13] = P:case{{n[9], q}}:max{by = p.g}:at(p.g)
n[14] = P:case{{n[6], n[13]}}:max{by = p.g}:at(p.g)
n[15] = (n[3] - 1)
n[16] = n[5]:not_()
n[17] = p.x:gt(0)
n[18] = n[9]:choose(n[3], n[15])
n[19] = n[17]:eq(n[17])
n[20] = n[18]:gt(2)
n[21] = n[14]:to_month()
n[22] = P:case{{n[20], n[4]}, {n[20], n[8]}}
n[23] = n[19]:not_()
n[24] = n[22]:to_month()
n[25] = n[22]:eq(J3)
n[26] = n[17]:choose(n[11], n[18])
n[27] = n[23]:coalesce(n[12])
n[28] = P:case{{n[23], n[22]}, {n[17], n[13]}}
n[29] = p.y:sum{by = p.g}:at(p.g)
n[30] = (n[29] * 3)
n[31] = n[7]:sum{by = p.g}:at(p.g)
n[32] = (n[31] - n[30])
n[33] = n[27]:and_(n[17])
n[34] = P:case{{n[19], n[13]}, {n[10], n[24]}}
n[35] = n[30]:gt(0)
n[36] = n[32]:eq(n[26])
out.o1 = n[36]
out.o2 = n[32]
out.o3 = n[34]
out.o4 = n[20]
return out
