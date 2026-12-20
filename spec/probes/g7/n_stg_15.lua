
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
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
n[1] = P:case{{p.e, q2}}:max{by = p.g}:at(p.g)
n[2] = p.b:choose(q2, n[1])
n[3] = p.c:coalesce(p.e)
n[4] = n[2]:to_month()
n[5] = P:case{{n[3], n[1]}}:max{by = p.g}:at(p.g)
n[6] = P:case{{n[3], n[4]}}:max{by = p.g}:at(p.g)
n[7] = P:case{{p.b, n[6]}}:max{by = p.g}:at(p.g)
n[8] = p.x:lag{order_by = p.id.key[1]}
n[9] = p.c:and_(n[3])
n[10] = p.y:gt(1)
n[11] = p.c:choose(n[7], n[4])
n[12] = n[10]:choose(p.c, p.c)
n[13] = n[9]:eq(p.e)
n[14] = n[9]:or_(p.c)
n[15] = P:case{{p.c, n[9]}, {n[12], n[3]}, default = n[14]}
n[16] = P:case{{n[3], n[11]}}:max{by = p.g}:at(p.g)
n[17] = P:case{{n[15], n[7]}, {n[10], n[16]}}
n[18] = n[17]:coalesce(n[17], D0)
n[19] = n[11]:eq(J3)
n[20] = n[13]:choose(n[13], n[15])
n[21] = n[20]:choose(n[19], n[14])
n[22] = n[17]:eq(J2)
n[23] = n[19]:choose(n[22], n[19])
n[24] = n[15]:and_(p.e)
n[25] = p.c:choose(n[18], n[16])
n[26] = n[24]:choose(n[24], n[9])
n[27] = p.x:eq(p.y)
n[28] = n[27]:or_(n[26])
n[29] = n[11]:coalesce(n[1], D0)
n[30] = p.x:lag{partition_by = p.g, order_by = p.id.key[1]}
local o = m.view(P:filter(n[24]))
o.o1 = n[28]
o.o2 = n[30]
o.o3 = n[29]
o.o4 = n[20]
return o
