
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.x:lag{order_by = p.id.key[1]}
n[2] = P:case{{p.e, q2}}:max{by = p.g}:at(p.g)
n[3] = n[2]:eq(J1)
n[4] = n[1]:coalesce(n[1], 0)
n[5] = P:case{{p.b, n[2]}, {n[3], q2}}
n[6] = n[2]:coalesce(n[2], D0)
n[7] = n[5]:to_month()
n[8] = P:case{{p.c, p.c}, {p.e, p.b}, default = n[3]}
n[9] = n[5]:to_month()
n[10] = n[8]:coalesce(p.c)
n[11] = n[4]:coalesce(p.x, 0)
n[12] = n[11]:coalesce(n[4], 0)
n[13] = p.e:coalesce(n[8])
n[14] = (n[1] - 3)
n[15] = (n[14] + 2)
n[16] = p.y:eq(n[14])
n[17] = n[16]:coalesce(p.b)
n[18] = P:case{{p.c, n[17]}, {n[17], n[17]}}
n[19] = p.e:coalesce(n[8])
n[20] = n[19]:or_(n[10])
n[21] = P:case{{n[10], n[19]}, {n[18], p.b}}
n[22] = n[16]:and_(n[19])
n[23] = n[22]:choose(n[7], n[9])
n[24] = n[12]:gt(0)
n[25] = n[15]:sum{by = p.g}:at(p.g)
n[26] = n[6]:to_month()
n[27] = (n[25] - n[25])
n[28] = n[26]:eq(J2)
n[29] = (n[25] + n[11])
n[30] = n[15]:eq(n[29])
n[31] = n[14]:lag{order_by = p.id.key[1]}
n[32] = P:case{{n[20], n[2]}, {n[18], n[9]}}
n[33] = n[31]:gt(3)
n[34] = n[18]:choose(n[31], n[25])
n[35] = n[33]:or_(n[33])
n[36] = (n[27] - 2)
out.o1 = n[35]
out.o2 = n[36]
out.o3 = n[32]
out.o4 = n[20]
return out
